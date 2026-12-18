use minicode_kernel::LogCause;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use super::intents::raw_command;
use super::{CoreMsg, SessionCore};
use crate::park::Kickoff;
use crate::ports::{PromptContext, PromptPreparer};
use crate::run::Outbox;
use minicode_harness::api::TurnOutcome;
use minicode_kernel::SessionId;
use minicode_kernel::error::BackendError;
use minicode_protocol::sessions::{Block, Session};
use minicode_transcript::handoff::split_handoff;

#[derive(Default)]
pub(crate) struct Preparations {
    turns: HashMap<String, TurnPreparation>,
}

struct TurnPreparation {
    run_id: String,
    typed: Option<String>,
    handoff: bool,
    stage: Stage,
}

impl TurnPreparation {
    fn new(run_id: String, typed: Option<String>, handoff: bool) -> TurnPreparation {
        TurnPreparation {
            run_id,
            typed,
            handoff,
            stage: Stage::Waiting,
        }
    }
}

enum Stage {
    Waiting,
    Preparing(Box<Kickoff>),
    Prepared,
}

impl Preparations {
    pub(crate) fn started(&mut self, session_id: &str, run_id: &str, session: &Session) {
        let user = session
            .blocks
            .iter()
            .rev()
            .find_map(|block| match &**block {
                Block::User(user) => Some(user),
                _ => None,
            });
        let typed = user.map(|user| user.text.clone());
        let handoff = user.is_some_and(|user| user.handoff.is_some());
        let turn = TurnPreparation::new(run_id.to_owned(), typed, handoff);
        self.turns.insert(session_id.to_owned(), turn);
    }

    pub(crate) fn holds(&self, session_id: &str, run_id: &str) -> bool {
        self.turns
            .get(session_id)
            .is_some_and(|turn| turn.run_id == run_id && matches!(turn.stage, Stage::Preparing(_)))
    }

    pub(crate) fn release(&mut self, session_id: &str) {
        self.turns.remove(session_id);
    }
}

fn split_envelope<'p>(prompt: &'p str, typed: Option<&str>) -> (&'p str, &'p str) {
    match typed.filter(|typed| !typed.is_empty()) {
        Some(typed) if prompt.ends_with(typed) => prompt.split_at(prompt.len() - typed.len()),
        _ => ("", prompt),
    }
}

fn prompt_of(kickoff: &mut Kickoff) -> Option<&mut String> {
    match kickoff {
        Kickoff::Submit(input) | Kickoff::Rewind { input, .. } => Some(&mut input.text),
        Kickoff::Compact(_) => None,
    }
}

impl SessionCore {
    pub(super) fn prepare_before(
        &mut self,
        session_id: &str,
        mut kickoff: Kickoff,
    ) -> Option<Kickoff> {
        let Some(prompt) = prompt_of(&mut kickoff).cloned() else {
            return Some(kickoff);
        };
        let Some(run_id) = self.running(session_id).map(|run| run.id.clone()) else {
            return Some(kickoff);
        };
        let turn = self
            .preparations
            .turns
            .entry(session_id.to_owned())
            .or_insert_with(|| TurnPreparation::new(run_id.clone(), None, false));
        if turn.run_id != run_id {
            *turn = TurnPreparation::new(run_id.clone(), None, false);
        }
        match turn.stage {
            Stage::Prepared => return Some(kickoff),
            Stage::Preparing(_) => {
                turn.stage = Stage::Preparing(Box::new(kickoff));
                return None;
            }
            Stage::Waiting => {}
        }
        let typed = turn.typed.clone();
        let handoff = turn.handoff;
        let (Some(preparer), Some(ctx)) = (self.preparer.clone(), self.prompt_context(session_id))
        else {
            if let Some(turn) = self.preparations.turns.get_mut(session_id) {
                turn.stage = Stage::Prepared;
            }
            return Some(kickoff);
        };
        let (handed, rest) = handoff
            .then(|| split_handoff(&prompt))
            .flatten()
            .unwrap_or(("", &prompt));
        let (envelope, source) = split_envelope(rest, typed.as_deref());
        let native = typed.as_deref().is_some_and(|typed| {
            self.state
                .sessions
                .get(session_id)
                .is_some_and(|state| raw_command(&self.state, &state.value.session, typed))
        });
        let envelope = if native {
            String::new()
        } else {
            format!("{handed}{envelope}")
        };
        let source = source.to_owned();
        let (session, run, outbox) = (session_id.to_owned(), run_id, self.outbox.clone());
        tokio::spawn(async move {
            let id = SessionId(session.clone());
            let prepared = preparer
                .prepare(&id, &source, &ctx)
                .await
                .map(|text| envelope + &text);
            let report = CoreMsg::Prepared {
                session_id: session,
                run_id: run,
                prepared,
            };
            let _ = outbox.send(report).await;
        });
        if let Some(turn) = self.preparations.turns.get_mut(session_id) {
            turn.stage = Stage::Preparing(Box::new(kickoff));
        }
        None
    }

    pub(super) async fn prepared(
        &mut self,
        session_id: &str,
        run_id: &str,
        prepared: Result<String, BackendError>,
    ) {
        let Some(turn) = self
            .preparations
            .turns
            .get_mut(session_id)
            .filter(|turn| turn.run_id == run_id && matches!(turn.stage, Stage::Preparing(_)))
        else {
            return;
        };
        let Stage::Preparing(mut kickoff) = std::mem::replace(&mut turn.stage, Stage::Prepared)
        else {
            return;
        };
        let Some(cancelled) = self
            .running(session_id)
            .filter(|run| run.id == run_id)
            .map(|run| run.cancelled)
        else {
            return;
        };
        if self.state.closing || cancelled {
            self.settle(session_id, TurnOutcome::Cancelled).await;
            return;
        }
        match prepared {
            Ok(prepared) => {
                if let Some(text) = prompt_of(&mut kickoff) {
                    *text = prepared;
                }
                self.kick(session_id, *kickoff).await;
            }
            Err(error) => {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "sessions.prepare",
                    subsystem = "sessions",
                    outcome = "error",
                    session = %session_id,
                    "cannot prepare the turn for its harness: {error}"
                );
                let failed = TurnOutcome::Failed {
                    message: error.message,
                    auth_required: false,
                    unavailable: None,
                };
                self.settle(session_id, failed).await;
            }
        }
    }

    pub(super) fn prompt_context(&self, session_id: &str) -> Option<PromptContext> {
        let saved = &self.state.sessions.get(session_id)?.value;
        let session = &saved.session;
        Some(PromptContext {
            harness: session.harness,
            cwd: PathBuf::from(&session.cwd),
            session_id: Some(SessionId(session_id.to_owned())),
            project_id: Some(saved.project_id.clone()),
        })
    }
}

pub(super) struct SteerText {
    pub session_id: String,
    pub steer_id: String,
    pub text: String,
}

pub(super) fn prepare_steer(
    preparer: Arc<dyn PromptPreparer>,
    ctx: PromptContext,
    steer: SteerText,
    outbox: Outbox,
) {
    tokio::spawn(async move {
        let SteerText {
            session_id,
            steer_id,
            text,
        } = steer;
        let id = SessionId(session_id.clone());
        let prepared = preparer.prepare(&id, &text, &ctx).await;
        let report = CoreMsg::SteerPrepared {
            session_id,
            steer_id,
            prepared,
        };
        let _ = outbox.send(report).await;
    });
}
