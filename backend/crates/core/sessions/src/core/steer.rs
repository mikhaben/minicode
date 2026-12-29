use minicode_kernel::LogCause;
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;

use super::SessionCore;
use super::configure::turn_harness;
use super::intents::{compacting_turn, raw_command};
use super::preparation::{SteerText, prepare_steer};
use super::queue::{self, held_by_another, not_queued};
use super::report_batches::cut_packet;
use crate::decide::{
    self, CommandContext, CoreState, Decision, SessionState, fields_changed, turn_attachments,
};
use crate::effects::Effect;
use crate::errors::SessionError;
use crate::run;
use crate::store::SessionStore;
use minicode_harness::api::{
    Admission, HarnessError, HarnessEvent, HarnessSignal, SteerInput, SteerOutcome,
};
use minicode_kernel::error::BackendError;
use minicode_protocol::sessions::{
    ActorKind, AgentMessage, Attachment, Block, HostSession, MessagePresentation, QueueStatus,
    QueuedMessage, Session, SessionQueueEntryParams, SessionStatus, SessionSteerParams, TurnState,
    UserBlock,
};
use minicode_transcript::apply::ChangedBlocks;
use minicode_transcript::message_queue::{
    SubmitMode, dequeue_queued_message, queued_message_for_submit,
};
use minicode_transcript::note_prompt::compose_note_message;
use minicode_transcript::turns::last_turn_block;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SteerRequest {
    pub input: SteerInput,
    pub message: QueuedMessage,
}

struct Pending {
    run_id: String,
    request: SteerRequest,
}

impl Pending {
    fn is_split_report(&self) -> bool {
        super::agents::split_report(
            &self.request.message.id,
            &self.request.message.agent_messages,
        )
    }
}

mod pause;

#[derive(Default)]
pub(crate) struct Steers {
    waiting: VecDeque<Pending>,
    preparing: Option<Pending>,
    in_flight: Option<Pending>,
    refused: Vec<Pending>,
}

impl Steers {
    pub(super) fn offering_report(&self) -> bool {
        self.waiting
            .iter()
            .chain(&self.preparing)
            .chain(&self.in_flight)
            .any(Pending::is_report)
    }

    pub(super) fn refused_report(&self) -> bool {
        self.refused.iter().any(Pending::is_report)
    }

    fn offering_split_report(&self) -> bool {
        self.waiting
            .iter()
            .chain(&self.preparing)
            .chain(&self.in_flight)
            .any(Pending::is_split_report)
    }

    pub(super) fn waiting_reports(&self) -> impl Iterator<Item = &[AgentMessage]> {
        self.waiting
            .iter()
            .filter(|pending| pending.is_report())
            .map(|pending| pending.request.message.agent_messages.as_slice())
    }

    fn refuse(&mut self, pending: Pending) {
        let report = pending.is_report();
        self.refused.push(pending);
        if report {
            let later = self.take_waiting_reports();
            self.refused.extend(later);
        }
    }

    fn take_waiting_reports(&mut self) -> Vec<Pending> {
        let (reports, others): (Vec<_>, Vec<_>) =
            self.waiting.drain(..).partition(Pending::is_report);
        self.waiting = others.into();
        reports
    }

    pub(crate) fn idle(&self) -> bool {
        self.waiting.is_empty()
            && self.preparing.is_none()
            && self.in_flight.is_none()
            && self.refused.is_empty()
    }
}

impl Pending {
    fn is_report(&self) -> bool {
        super::report_dispatch::has_report(&self.request.message.agent_messages)
    }
}

struct Message<'a> {
    text: &'a str,
    attachments: &'a [Attachment],
    presentation: Option<&'a MessagePresentation>,
    agent_messages: &'a [AgentMessage],
}

pub(crate) fn admit(
    state: &CoreState,
    next: &mut HostSession,
    params: &SessionSteerParams,
    ctx: &CommandContext,
) -> Result<(ChangedBlocks, Vec<Effect>), SessionError> {
    let message = Message {
        text: &params.text,
        attachments: &params.attachments,
        presentation: params.presentation.as_ref(),
        agent_messages: &ctx.messages,
    };
    steer(state, next, &message, ctx)
}

pub(crate) fn queued(
    state: &CoreState,
    next: &mut HostSession,
    params: &SessionQueueEntryParams,
    ctx: &CommandContext,
) -> Result<(ChangedBlocks, Vec<Effect>), SessionError> {
    let session_id = next.session.id.clone();
    let queued = queued_message_for_submit(&next.session, &params.queue_id, SubmitMode::Steer)
        .cloned()
        .ok_or_else(|| not_queued(&params.queue_id))?;
    queue::own(&queued)?;
    if held_by_another(state, &session_id, &params.queue_id, ctx) {
        return Err(SessionError::QueueHeld);
    }
    let compacting = compacting_turn(next);
    if compacting
        || ((state.safe_inputs.contains(&next.session.harness)
            || state.retained_steers.contains(&next.session.harness))
            && !state.native_safe_disabled.contains(&next.session.id)
            && !queue::switching_turn(next))
    {
        if next.status != SessionStatus::Running {
            return Err(SessionError::NotRunning);
        }
        let first = usize::from(compacting && forcing_steer(state, next));
        if let Some(index) = next
            .session
            .queued_messages
            .iter()
            .position(|m| m.id == queued.id)
            .filter(|&index| index > first)
        {
            let selected = next.session.queued_messages.remove(index);
            next.session.queued_messages.insert(first, selected);
        }
        if next.session.editing_queued_message_id.as_deref() == Some(params.queue_id.as_str()) {
            next.session.editing_queued_message_id = None;
        }
        let mut effects = Vec::new();
        if state
            .holds
            .get(&session_id)
            .is_some_and(|hold| hold.queue_id == params.queue_id)
        {
            effects.push(Effect::Hold(None));
        }
        if !compacting {
            effects.push(Effect::SafeInput {
                queue_id: queued.id,
                block_id: ctx.command_id.0.clone(),
            });
        }
        return Ok((fields_changed(), effects));
    }
    dequeue_queued_message(&mut next.session, &params.queue_id);
    let presentation = MessagePresentation {
        note_card: queued.note_card.clone(),
        ci_context: queued.ci_context.clone(),
    };
    let message = Message {
        text: &queued.text,
        attachments: &queued.attachments,
        presentation: Some(&presentation),
        agent_messages: &queued.agent_messages,
    };
    let (mut changed, mut effects) = steer(state, next, &message, ctx)?;
    changed.fields = true;
    if state
        .holds
        .get(&session_id)
        .is_some_and(|hold| hold.queue_id == params.queue_id)
    {
        effects.push(Effect::Hold(None));
    }
    Ok((changed, effects))
}

pub(crate) fn forced(
    state: &CoreState,
    current: &SessionState,
    next: &mut HostSession,
    params: &SessionQueueEntryParams,
    ctx: &CommandContext,
) -> Result<(ChangedBlocks, Vec<Effect>), SessionError> {
    let session_id = next.session.id.clone();
    let index = next
        .session
        .queued_messages
        .iter()
        .position(|message| message.id == params.queue_id)
        .ok_or_else(|| not_queued(&params.queue_id))?;
    queue::own(&next.session.queued_messages[index])?;
    if held_by_another(state, &session_id, &params.queue_id, ctx) {
        return Err(SessionError::QueueHeld);
    }
    let run = current
        .value
        .run_id
        .as_deref()
        .filter(|run_id| decide::runs(current, run_id))
        .and(current.run.as_ref());
    if run.is_some_and(|run| run.forced) && (index == 0 || compacting_turn(next)) {
        return Ok((ChangedBlocks::default(), Vec::new()));
    }
    let selected = next.session.queued_messages.remove(index);
    next.session.queued_messages.insert(0, selected);
    if matches!(next.session.queue_status, None | Some(QueueStatus::Paused)) {
        next.session.queue_status = Some(QueueStatus::Active);
    }
    let mut effects = Vec::new();
    if next.session.editing_queued_message_id.as_deref() == Some(params.queue_id.as_str()) {
        next.session.editing_queued_message_id = None;
    }
    if state
        .holds
        .get(&session_id)
        .is_some_and(|hold| hold.queue_id == params.queue_id)
    {
        effects.push(Effect::Hold(None));
    }
    if run.is_some() {
        effects.extend([Effect::Interrupt, Effect::Forced]);
    } else {
        effects.push(Effect::Drain);
    }
    Ok((fields_changed(), effects))
}

fn steer(
    state: &CoreState,
    next: &mut HostSession,
    message: &Message<'_>,
    ctx: &CommandContext,
) -> Result<(ChangedBlocks, Vec<Effect>), SessionError> {
    let command_id = ctx.steer_block_id.as_deref().unwrap_or(&ctx.command_id.0);
    let presentation = message.presentation;
    let compacting = compacting_turn(next);
    let waits = queue::switching_turn(next) || compacting;
    if ctx.queued_message_id.is_none()
        && queue::passive_reports(message.agent_messages)
        && queue::passive_waits(state, next)
    {
        return Err(SessionError::Unsupported {
            reason: "steer_unsupported",
            message: "the running turn can't take a passive report as it comes; it waits".into(),
        });
    }
    if (state.safe_inputs.contains(&next.session.harness)
        || state.retained_steers.contains(&next.session.harness))
        && !state.native_safe_disabled.contains(&next.session.id)
        && !waits
    {
        if next.status != SessionStatus::Running {
            return Err(SessionError::NotRunning);
        }
        let queued = QueuedMessage {
            id: command_id.to_owned(),
            text: message.text.to_owned(),
            attachments: message.attachments.to_vec(),
            note_card: presentation.and_then(|shown| shown.note_card.clone()),
            ci_context: presentation.and_then(|shown| shown.ci_context.clone()),
            follow_up: Some(minicode_protocol::settings::FollowUpBehavior::Steer),
            agent_messages: message.agent_messages.to_vec(),
            ..QueuedMessage::default()
        };
        let index = if message.agent_messages.is_empty() {
            0
        } else {
            next.session
                .queued_messages
                .iter()
                .take_while(|entry| entry.follow_up == queued.follow_up)
                .count()
        };
        next.session.queued_messages.insert(index, queued);
        next.session.queue_status = next.session.queue_status.or(Some(QueueStatus::Active));
        return Ok((
            fields_changed(),
            vec![Effect::SafeInput {
                queue_id: command_id.to_owned(),
                block_id: command_id.to_owned(),
            }],
        ));
    }
    if ctx.queued_message_id.is_none() && waits {
        let first = QueuedMessage {
            id: command_id.to_owned(),
            text: message.text.to_owned(),
            attachments: message.attachments.to_vec(),
            note_card: presentation.and_then(|shown| shown.note_card.clone()),
            ci_context: presentation.and_then(|shown| shown.ci_context.clone()),
            follow_up: None,
            agent_messages: message.agent_messages.to_vec(),
            ..QueuedMessage::default()
        };
        let preserve_head =
            compacting && forcing_steer(state, next) && !next.session.queued_messages.is_empty();
        if !preserve_head {
            return Ok(queue::put_first(next, first));
        }
        next.session.queued_messages.insert(1, first);
        return Ok((fields_changed(), Vec::new()));
    }
    if (!message.agent_messages.is_empty()
        || state.receipt_required.contains(&next.session.harness))
        && ctx.queued_message_id.is_none()
        && state.safe_inputs.contains(&next.session.harness)
        && state.native_safe_disabled.contains(&next.session.id)
    {
        if next.status != SessionStatus::Running {
            return Err(SessionError::NotRunning);
        }
        let later = QueuedMessage {
            id: command_id.to_owned(),
            text: message.text.to_owned(),
            attachments: message.attachments.to_vec(),
            note_card: presentation.and_then(|shown| shown.note_card.clone()),
            ci_context: presentation.and_then(|shown| shown.ci_context.clone()),
            follow_up: Some(minicode_protocol::settings::FollowUpBehavior::Queue),
            agent_messages: message.agent_messages.to_vec(),
            ..QueuedMessage::default()
        };
        next.session.queued_messages.push(later);
        next.session.queue_status = next.session.queue_status.or(Some(QueueStatus::Active));
        return Ok((fields_changed(), Vec::new()));
    }
    let session = &next.session;
    let harness = turn_harness(session).unwrap_or(session.harness);
    if !state
        .harnesses
        .get(&harness)
        .is_some_and(|harness| harness.capabilities.steer)
    {
        return Err(SessionError::Unsupported {
            reason: "steer_unsupported",
            message: format!("{} can't take a message mid-turn", harness.as_str()),
        });
    }
    if next.status != SessionStatus::Running {
        return Err(SessionError::NotRunning);
    }
    if session.blocks.iter().any(|block| block.id() == command_id) {
        return Err(SessionError::BlockIdInUse(command_id.to_owned()));
    }
    let attachments = turn_attachments(&state.uploads, message.attachments)?;
    let raw = raw_command(state, session, message.text);
    let note = presentation
        .and_then(|shown| shown.note_card.as_ref())
        .filter(|_| !raw);
    let prompt = if raw {
        message.text.to_owned()
    } else {
        compose_note_message(note, message.text)
    };
    let user = UserBlock {
        id: command_id.to_owned(),
        text: message.text.to_owned(),
        attachments: message.attachments.to_vec(),
        note_card: note.map(|note| note.card()),
        ci_context: presentation.and_then(|shown| shown.ci_context.clone()),
        agent_messages: message.agent_messages.to_vec(),
        ..UserBlock::default()
    };
    next.session.blocks.push(Arc::new(Block::User(user)));
    let changed = ChangedBlocks {
        ids: vec![command_id.to_owned()],
        ..fields_changed()
    };
    let input = SteerInput {
        text: prompt,
        attachments,
    };
    let message = QueuedMessage {
        id: command_id.to_owned(),
        text: message.text.to_owned(),
        attachments: message.attachments.to_vec(),
        note_card: presentation.and_then(|shown| shown.note_card.clone()),
        ci_context: presentation.and_then(|shown| shown.ci_context.clone()),
        follow_up: None,
        agent_messages: message.agent_messages.to_vec(),
        ..QueuedMessage::default()
    };
    let request = SteerRequest { input, message };
    Ok((changed, vec![Effect::Steer(Box::new(request))]))
}

pub(super) fn forcing_steer(state: &CoreState, next: &HostSession) -> bool {
    next.status == SessionStatus::Running
        && state
            .sessions
            .get(&next.session.id)
            .and_then(|current| current.run.as_ref())
            .is_some_and(|run| run.forced && Some(run.id.as_str()) == next.run_id.as_deref())
}

pub(crate) fn requeue(session: &mut Session, messages: Vec<QueuedMessage>) -> ChangedBlocks {
    let ids: HashSet<&str> = messages.iter().map(|message| message.id.as_str()).collect();
    session.blocks.retain(|block| !ids.contains(block.id()));
    let mut queue = messages;
    queue.append(&mut session.queued_messages);
    session.queued_messages = queue;
    session.queue_status = session.queue_status.or(Some(QueueStatus::Active));
    fields_changed()
}

pub(crate) fn requeued(state: &CoreState, session_id: &str, message: QueuedMessage) -> Decision {
    let Some(current) = state.sessions.get(session_id) else {
        return Decision::default();
    };
    let mut next = current.clone();
    let anchor = message.id.clone();
    let changed = requeue(&mut next.value.session, vec![message]);
    next.pending.merge(changed);
    Decision {
        next: Some(next),
        effects: vec![Effect::PersistRequeued { anchor }, Effect::Publish],
    }
}

impl SessionCore {
    pub(super) fn offering_split_report(&self, id: &str) -> bool {
        self.runtime
            .get(id)
            .is_some_and(|r| r.steers.offering_split_report())
            || self.state.sessions.get(id).is_some_and(|s| {
                s.value.status == SessionStatus::Running
                    && s.value.session.queued_messages.iter().any(|q| {
                        q.follow_up == Some(minicode_protocol::settings::FollowUpBehavior::Steer)
                            && super::agents::split_report(&q.id, &q.agent_messages)
                    })
            })
    }

    pub(super) fn split_report_waits_in_queue(&self, id: &str) -> bool {
        self.runtime
            .get(id)
            .is_some_and(|r| r.steers.refused.iter().any(Pending::is_split_report))
            || self.state.sessions.get(id).is_some_and(|s| {
                s.value
                    .session
                    .queued_messages
                    .iter()
                    .any(|q| super::agents::split_report(&q.id, &q.agent_messages))
            })
    }

    pub(super) async fn steer(&mut self, session_id: &str, request: SteerRequest) {
        let Some(run_id) = self.running(session_id).map(|run| run.id.clone()) else {
            return;
        };
        let runtime = self.runtime.entry(session_id.to_owned()).or_default();
        runtime
            .steers
            .waiting
            .push_back(Pending { run_id, request });
        self.pump_steers(session_id).await;
    }

    pub(super) async fn pump_steers(&mut self, session_id: &str) {
        let reports_held = self.report_handoff_held(session_id);
        let accepted = self.running(session_id).is_some_and(|run| run.accepted);
        let open = self.open_process(session_id);
        let Some(runtime) = self.runtime.get_mut(session_id) else {
            return;
        };
        let steers = &mut runtime.steers;
        let (true, Some(_), None, None) = (accepted, open, &steers.preparing, &steers.in_flight)
        else {
            return;
        };
        if let Some(position) = steers
            .waiting
            .iter()
            .position(|pending| !reports_held || !pending.is_report())
            && let Some(pending) = steers.waiting.remove(position)
        {
            self.prepare_or_hand_steer(session_id, pending, None).await;
        }
    }

    async fn prepare_or_hand_steer(
        &mut self,
        session_id: &str,
        mut pending: Pending,
        mut prepared: Option<String>,
    ) {
        let message = &mut pending.request.message;
        if message
            .agent_messages
            .iter()
            .any(|m| m.delivery_id.is_some())
        {
            let messages = message.agent_messages.clone();
            let ledger = self.agents.clone();
            let watcher = session_id.to_owned();
            let refreshed = SessionStore::read(&self.store, move |conn| {
                super::report_dispatch::filter_deliverable_messages(
                    conn,
                    ledger.as_deref(),
                    &watcher,
                    messages,
                )
            })
            .await;
            match refreshed {
                Ok(messages)
                    if messages.is_empty()
                        && message.attachments.is_empty()
                        && message.note_card.is_none()
                        && message.ci_context.is_none()
                        && message.wake.is_none() =>
                {
                    let steer_id = pending.request.message.id.clone();
                    self.drop_revoked_steer(session_id, steer_id).await;
                    Box::pin(self.pump_steers(session_id)).await;
                    return;
                }
                Ok(messages) => {
                    let cut = cut_packet(&message.id, &message.text, &messages);
                    let text = if messages == message.agent_messages {
                        message.text.clone()
                    } else {
                        crate::agents::reports::delivery_text(&messages)
                    };
                    let text = self.batch_text(session_id, &messages, &text, 0, cut).await;
                    if text != message.text || messages != message.agent_messages {
                        message.text = text;
                        message.agent_messages = messages;
                        message.actor = crate::provenance::primary_message(&message.agent_messages)
                            .map(|entry| Box::new(crate::provenance::sender(entry)));
                        pending.request.input.text =
                            compose_note_message(message.note_card.as_ref(), &message.text);
                        prepared = None;
                    }
                }
                Err(error) => {
                    self.save_failed(session_id, &error);
                    self.runtime
                        .entry(session_id.to_owned())
                        .or_default()
                        .steers
                        .refuse(pending);
                    self.reports_dirty = true;
                    return;
                }
            }
        }
        if prepared.is_none()
            && let (Some(preparer), Some(ctx)) =
                (self.preparer.clone(), self.prompt_context(session_id))
        {
            let steer = SteerText {
                session_id: session_id.to_owned(),
                steer_id: pending.request.message.id.clone(),
                text: pending.request.input.text.clone(),
            };
            self.runtime
                .entry(session_id.to_owned())
                .or_default()
                .steers
                .preparing = Some(pending);
            prepare_steer(preparer, ctx, steer, self.outbox.clone());
            return;
        }
        let mut input = pending.request.input.clone();
        if let Some(text) = prepared {
            input.text = text;
        }
        self.hand_steer(session_id, pending, input).await;
    }

    async fn drop_revoked_steer(&mut self, session_id: &str, steer_id: String) {
        let Some(state) = self.state.sessions.get(session_id) else {
            return;
        };
        let mut next = state.clone();
        next.value.session.blocks.retain(|block| {
            !matches!(
                &**block,
                Block::User(user)
                    if user.id == steer_id
                        && user.dispatched_at.is_none()
                        && user.accepted_at.is_none()
            )
        });
        let mut changed = next.pending.clone();
        changed.fields = true;
        let key = session_id.to_owned();
        let also: crate::effects::AlsoWrite = Box::new(move |tx| {
            SessionStore::delete_steer_envelope(tx, &key, &steer_id)?;
            Ok(Vec::new())
        });
        if let Err(error) = Box::pin(crate::effects::persist_with(
            &self.store,
            &mut next,
            &changed,
            self.clock.now_ms(),
            &self.agents,
            also,
        ))
        .await
        {
            self.save_failed(session_id, &error);
            return;
        }
        crate::effects::publish(&self.events, &next);
        self.state.sessions.insert(session_id.to_owned(), next);
        self.reports_dirty = true;
    }

    async fn hand_steer(&mut self, session_id: &str, pending: Pending, input: SteerInput) {
        if self
            .defer_report_input(session_id, &pending.request.message)
            .await
        {
            return;
        }
        if pending.is_report() && self.report_handoff_held(session_id) {
            self.runtime
                .entry(session_id.to_owned())
                .or_default()
                .steers
                .waiting
                .push_front(pending);
            return;
        }
        let now = self.clock.now_ms();
        let stamped = decide::stamp_steer(
            &mut self.state,
            session_id,
            &pending.request.message.id,
            |user| {
                user.text.clone_from(&pending.request.message.text);
                user.agent_messages
                    .clone_from(&pending.request.message.agent_messages);
                user.dispatched_at.get_or_insert(now);
            },
        );
        let saved = !stamped
            || super::boxed(|| self.apply(session_id, decide::saves_now()))
                .await
                .is_ok();
        let open = self.open_process(session_id).filter(|_| saved);
        let Some(runtime) = self.runtime.get_mut(session_id) else {
            return;
        };
        let Some((_, harness)) = open else {
            runtime.steers.refuse(pending);
            return;
        };
        let run_id = pending.run_id.clone();
        runtime.steers.in_flight = Some(pending);
        self.answers_due += 1;
        run::steer(
            harness,
            input,
            session_id.to_owned(),
            run_id,
            self.outbox.clone(),
        );
    }

    async fn stamp_steer(
        &mut self,
        session_id: &str,
        steer_id: &str,
        stamp: impl FnOnce(&mut UserBlock),
    ) {
        if decide::stamp_steer(&mut self.state, session_id, steer_id, stamp) {
            let _ = super::boxed(|| self.apply(session_id, decide::saves_now())).await;
        }
    }

    pub(super) async fn steer_prepared(
        &mut self,
        session_id: &str,
        steer_id: &str,
        prepared: Result<String, BackendError>,
    ) {
        let Some(pending) = self.runtime.get_mut(session_id).and_then(|runtime| {
            runtime
                .steers
                .preparing
                .take_if(|pending| pending.request.message.id == steer_id)
        }) else {
            return;
        };
        let run_id = pending.run_id.clone();
        let closing = self.state.closing;
        let held = self
            .running(session_id)
            .filter(|run| run.id == run_id)
            .map(|run| run.cancelled || closing);
        let open = self.open_process(session_id);
        match (held, prepared, open) {
            (None, _, _) => {
                if self.load(session_id).await.is_err() {
                    return;
                }
                let decision = requeued(&self.state, session_id, pending.request.message);
                if self.apply(session_id, decision).await.is_ok() {
                    self.drain(session_id).await;
                }
                return;
            }
            (Some(false), Ok(text), Some(_)) => {
                self.prepare_or_hand_steer(session_id, pending, Some(text))
                    .await;
            }
            (Some(held), prepared, _) => {
                if !held && let Err(error) = prepared {
                    tracing::warn!(
                        error_kind = %error.cause(),
                        event = "sessions.steer",
                        subsystem = "sessions",
                        outcome = "error",
                        session = %session_id,
                        "cannot prepare a steer, so it goes as the next turn: {error}"
                    );
                    let error = HarnessSignal::Event(HarnessEvent::Error {
                        message: error.message,
                        continues: true,
                        auth_required: false,
                        unavailable: None,
                    });
                    let now = self.clock.now_ms();
                    let decision =
                        decide::on_signal(&mut self.state, session_id, &run_id, &error, now);
                    let _ = self.apply(session_id, decision).await;
                }
                if let Some(runtime) = self.runtime.get_mut(session_id) {
                    runtime.steers.refuse(pending);
                }
            }
        }
        self.pump_steers(session_id).await;
    }

    pub(super) fn requeue_undelivered(&mut self, session_id: &str) {
        let Some(runtime) = self.runtime.get_mut(session_id) else {
            return;
        };
        let steers = &mut runtime.steers;
        let messages: Vec<QueuedMessage> = steers
            .refused
            .drain(..)
            .chain(steers.preparing.take())
            .chain(steers.waiting.drain(..))
            .map(|pending| pending.request.message)
            .collect();
        if messages.is_empty() {
            return;
        }
        if let Some(state) = self.state.sessions.get_mut(session_id) {
            let changed = requeue(&mut state.value.session, messages);
            state.pending.merge(changed);
        }
    }

    pub(super) async fn steered(
        &mut self,
        session_id: &str,
        run_id: &str,
        outcome: Result<SteerOutcome, HarnessError>,
    ) {
        let pending = self
            .runtime
            .get_mut(session_id)
            .and_then(|runtime| runtime.steers.in_flight.take());
        let owned = pending.is_some();
        let report = pending.as_ref().is_some_and(Pending::is_report);
        self.reports_dirty |= report;
        let steer_id = pending
            .as_ref()
            .map(|pending| pending.request.message.id.clone());
        let unknown = match outcome {
            Ok(Admission::Accepted) => {
                if let Some(pending) = &pending
                    && self.load(session_id).await.is_ok()
                {
                    let now = self.clock.now_ms();
                    let steer_id = pending.request.message.id.clone();
                    decide::stamp_steer(&mut self.state, session_id, &steer_id, |user| {
                        user.accepted_at.get_or_insert(now);
                    });
                    let delivered = decide::delivered(steer_id);
                    let _ = super::boxed(|| self.apply(session_id, delivered)).await;
                }
                None
            }
            Ok(Admission::Rejected { reason, .. }) => {
                if let Some(pending) = pending
                    && !self.return_held_steer(session_id, &pending).await
                {
                    let steer_id = pending.request.message.id.clone();
                    self.stamp_steer(session_id, &steer_id, |user| user.dispatched_at = None)
                        .await;
                    self.refused_steer(session_id, pending, &reason).await;
                }
                None
            }
            Ok(Admission::Unknown { reason }) => Some(reason),
            Err(error) => Some(error.to_string()),
        };
        if unknown.is_some()
            && let Some(steer_id) = steer_id
        {
            let key = session_id.to_owned();
            let settled = Arc::clone(&self.settled);
            let now = self.clock.now_ms();
            match SessionStore::write(&self.store, move |tx| {
                SessionStore::delete_steer_envelope(tx, &key, &steer_id)?;
                let mut after = Vec::new();
                for projection in settled.iter() {
                    after.extend(projection.steer_lost(tx, &key, &steer_id, now)?);
                }
                Ok(after)
            })
            .await
            {
                Ok(after) => after.into_iter().for_each(|run| run()),
                Err(error) => tracing::error!(
                    error_kind = %error.cause(),
                    event = "sessions.steer",
                    subsystem = "sessions",
                    outcome = "error",
                    session = %session_id,
                    "cannot discard an uncertain steer's envelope; its dispatch stamp prevents replay: {error}"
                ),
            }
        }
        if let Some(reason) = unknown
            && owned
            && self.load(session_id).await.is_ok()
        {
            let now = self.clock.now_ms();
            let decision =
                decide::steer_uncertain(&mut self.state, session_id, run_id, &reason, now);
            let _ = self.apply(session_id, decision).await;
        }
        self.pump_steers(session_id).await;
        if report && self.drains_after_answer(session_id) {
            super::boxed(|| self.drain(session_id)).await;
        }
    }

    pub(super) fn report_answer_due(&self, session_id: &str) -> bool {
        self.running(session_id).is_none()
            && self
                .runtime
                .get(session_id)
                .and_then(|runtime| runtime.steers.in_flight.as_ref())
                .is_some_and(Pending::is_report)
            && self.state.sessions.get(session_id).is_some_and(|state| {
                state
                    .value
                    .session
                    .queued_messages
                    .first()
                    .is_some_and(|head| super::report_dispatch::has_report(&head.agent_messages))
            })
    }

    fn drains_after_answer(&self, session_id: &str) -> bool {
        self.running(session_id).is_none()
            && self
                .state
                .sessions
                .get(session_id)
                .is_some_and(|state| last_stop(&state.value.session) != Some(ActorKind::Agent))
    }

    async fn refused_steer(&mut self, session_id: &str, pending: Pending, reason: &str) {
        tracing::info!(
            event = "sessions.steer",
            subsystem = "sessions",
            outcome = "refused",
            session = %session_id,
            "the harness refused a steer, which goes as the next turn: {reason}"
        );
        if self
            .running(session_id)
            .is_some_and(|run| run.id == pending.run_id)
        {
            if let Some(runtime) = self.runtime.get_mut(session_id) {
                runtime.steers.refuse(pending);
            }
            return;
        }
        if self.load(session_id).await.is_err() {
            return;
        }
        if pending.is_report() {
            self.refused_late(session_id, pending).await;
            return;
        }
        let decision = requeued(&self.state, session_id, pending.request.message);
        if self.apply(session_id, decision).await.is_ok() {
            self.drain(session_id).await;
        }
    }

    async fn refused_late(&mut self, session_id: &str, report: Pending) {
        let later: Vec<QueuedMessage> = self
            .runtime
            .get_mut(session_id)
            .map(|runtime| runtime.steers.take_waiting_reports())
            .unwrap_or_default()
            .into_iter()
            .map(|pending| pending.request.message)
            .collect();
        let steers_again = !later.is_empty();
        let idle = self.running(session_id).is_none();
        let held = self.reports_held(session_id);
        let Some(state) = self.state.sessions.get_mut(session_id) else {
            return;
        };
        let session = &mut state.value.session;
        let stopped = idle
            && session.queued_messages.is_empty()
            && (held || last_stop(session) == Some(ActorKind::User));
        if steers_again {
            let changed = requeue(session, later);
            state.pending.merge(changed);
        }
        let mut decision = requeued(&self.state, session_id, report.request.message);
        if stopped && let Some(next) = &mut decision.next {
            queue::pause(&mut next.value.session);
        }
        if self.apply(session_id, decision).await.is_err() {
            return;
        }
        if steers_again {
            self.steer_queued_reports(session_id).await;
        }
        if !idle {
            self.drain(session_id).await;
        }
    }
}

fn last_stop(session: &Session) -> Option<ActorKind> {
    let Block::User(UserBlock {
        turn: Some(turn), ..
    }) = &*session.blocks[last_turn_block(&session.blocks)?]
    else {
        return None;
    };
    (turn.state == TurnState::Stopped).then(|| match turn.stopped_by.as_deref() {
        Some(actor) if actor.kind == ActorKind::Agent => ActorKind::Agent,
        _ => ActorKind::User,
    })
}

#[cfg(test)]
mod tests;
