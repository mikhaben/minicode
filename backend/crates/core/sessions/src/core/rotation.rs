use std::collections::{HashMap, HashSet};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use tokio::time::Instant;

use super::usage_resume::RESUME_GRACE_MS;
use super::{CoreMsg, SessionCore, SessionCoreHandle};
use crate::command::ParsedCommand;
use crate::decide::CommandContext;
use crate::errors::SessionError;
use crate::store::SessionStore;
use minicode_harness::admission::{RotationOutcome, RotationPreparation, RotationRequest};
use minicode_harness::api::{HarnessEvent, HarnessSignal, ResumeAccount};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{CommandId, LogCause, testing};
use minicode_protocol::accounts::{AccountProvider, RotationBlocker};
use minicode_protocol::sessions::{Block, FallbackReason, Session, SessionSendParams};
use minicode_protocol::settings::{SettingChange, SettingKey};
use minicode_transcript::continuation::CONTINUE_PROMPT;
use minicode_transcript::turns::recorded_turn_block;

mod refusals;
mod switching;

const RESUME_SPACING: Duration = Duration::from_secs(10);

const SUPERSEDED: &str = "superseded";

const CONTINUE_FAILED: &str = "Switched account, but couldn't continue this turn";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Stage {
    Waiting,
    Switching,
    PendingResume,
    Dispatched,
    Blocked,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Continuation {
    pub request: RotationRequest,
    pub run_id: Option<String>,
    pub native_id: Option<String>,
    pub harness: minicode_protocol::HarnessId,
    pub cwd: String,
    pub stage: Stage,
    pub interrupted: bool,
    #[serde(default)]
    pub run_stopped: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub google_target: Option<ResumeAccount>,
    pub error: Option<String>,
}

impl Continuation {
    fn holds(&self) -> bool {
        matches!(
            self.stage,
            Stage::Waiting | Stage::Switching | Stage::PendingResume
        )
    }
}

#[derive(Default)]
pub(crate) struct Execution {
    calls: HashSet<String>,
    jobs: Vec<String>,
    unknown: bool,
    known: bool,
}

impl Execution {
    pub(crate) fn observe(&mut self, signal: &HarnessSignal) {
        match signal {
            HarnessSignal::ExecutionState { running, known, .. } => {
                self.jobs.clone_from(running);
                self.known = *known;
                self.unknown = !known;
            }
            HarnessSignal::Event(HarnessEvent::ToolStarted {
                call_id, status, ..
            }) => {
                if !terminal(status.as_deref()) {
                    self.calls.insert(call_id.clone());
                }
            }
            HarnessSignal::Event(HarnessEvent::ToolUpdated {
                call_id, status, ..
            }) => {
                if terminal(status.as_deref()) {
                    self.calls.remove(call_id);
                } else if matches!(
                    status.as_deref(),
                    Some("pending" | "running" | "in_progress")
                ) {
                    self.calls.insert(call_id.clone());
                }
            }
            HarnessSignal::Exited { .. } => self.lost(),
            _ => {}
        }
    }
    pub(crate) fn lost(&mut self) {
        self.known = false;
        self.unknown = true;
    }

    pub(crate) fn repeats(&self, signal: &HarnessSignal) -> bool {
        matches!(signal, HarnessSignal::ExecutionState { running, known, .. }
            if *running == self.jobs && *known == self.known)
    }

    pub(crate) fn native_activity(&self, signal: &HarnessSignal) -> bool {
        matches!(signal, HarnessSignal::ExecutionState { running, .. }
            if *running != self.jobs && (!running.is_empty() || !self.jobs.is_empty()))
    }

    pub(crate) fn quiescent(&self) -> bool {
        self.known && !self.blocked()
    }

    fn blocked(&self) -> bool {
        self.unknown || !self.calls.is_empty() || !self.jobs.is_empty()
    }
}

fn terminal(status: Option<&str>) -> bool {
    matches!(
        status,
        Some("completed" | "failed" | "cancelled" | "canceled" | "done" | "error")
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Refusal {
    pub run_id: Option<String>,
    pub credential: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub superseded: bool,
}

fn spent(value: &minicode_protocol::sessions::HostSession, now: i64) -> bool {
    value
        .session
        .usage_limit
        .as_ref()
        .and_then(|limit| limit.resets_at)
        .is_none_or(|resets_at| now < resets_at.saturating_add(RESUME_GRACE_MS))
}

#[derive(Default)]
pub(crate) struct Rotations {
    pub saved: HashMap<String, Continuation>,
    next_admission: Option<Instant>,
    admission_waiters: HashSet<String>,
    admissions: HashMap<String, RotationRequest>,
    refused: HashMap<String, Refusal>,
    refusals_loaded: bool,
    explained: HashSet<String>,
    explained_loaded: bool,
    deferred: HashSet<String>,
}

impl Rotations {
    #[cfg(test)]
    pub(super) fn retention_counts(&self) -> (usize, usize, usize) {
        (self.saved.len(), self.refused.len(), self.explained.len())
    }

    pub(super) fn google_target(&self, session: &Session, run_id: &str) -> Option<ResumeAccount> {
        let saved = self.saved.get(&session.id)?;
        let target = saved.google_target.as_ref()?;
        let turn = recorded_turn_block(&session.blocks, run_id)?;
        (saved.stage == Stage::Dispatched
            && session.blocks[turn].id() == command_id(saved, &session.id))
        .then(|| target.clone())
    }

    pub(super) fn forget_member(&mut self, id: &str) {
        self.saved.remove(id);
        self.admission_waiters.remove(id);
        self.refused.remove(id);
        self.explained.remove(id);
        self.deferred.remove(id);
    }

    fn refused(&self, value: &minicode_protocol::sessions::HostSession) -> bool {
        value.session.usage_limit.is_some()
            && !value.archived
            && self
                .refused
                .get(value.session.id.as_str())
                .is_some_and(|refusal| !refusal.superseded && refusal.run_id == value.run_id)
    }
}

pub(crate) enum RotationMsg {
    Pending {
        reply: oneshot::Sender<Result<Vec<RotationRequest>, SessionError>>,
    },
    Prepare {
        request: RotationRequest,
        reply: oneshot::Sender<Result<RotationPreparation, SessionError>>,
    },
    Finish {
        request: RotationRequest,
        outcome: RotationOutcome,
        reply: oneshot::Sender<Result<RotationPreparation, SessionError>>,
    },
    Refusals {
        provider: AccountProvider,
        place_id: String,
        credential: String,
        reply: oneshot::Sender<Result<Vec<String>, SessionError>>,
    },
    Models {
        provider: AccountProvider,
        place_id: String,
        refused_only: bool,
        reply: oneshot::Sender<Result<Vec<String>, SessionError>>,
    },
    Explain {
        provider: AccountProvider,
        reasons: Vec<(String, String)>,
        reply: oneshot::Sender<Result<(), SessionError>>,
    },
    Off {
        provider: AccountProvider,
        reply: oneshot::Sender<Result<(), SessionError>>,
    },
}

impl SessionCoreHandle {
    pub fn rotation_changes(&self) -> tokio::sync::watch::Receiver<()> {
        self.rotation_changes.subscribe()
    }

    pub async fn rotation_pending(&self) -> Result<Vec<RotationRequest>, BackendError> {
        let (reply, answer) = oneshot::channel();
        self.inbox
            .send(CoreMsg::Rotation(RotationMsg::Pending { reply }))
            .await
            .map_err(|_| SessionError::Stopping)?;
        Ok(answer.await.map_err(|_| SessionError::Stopping)??)
    }
    pub async fn prepare_rotation(
        &self,
        request: RotationRequest,
    ) -> Result<RotationPreparation, BackendError> {
        let (reply, answer) = oneshot::channel();
        self.inbox
            .send(CoreMsg::Rotation(RotationMsg::Prepare { request, reply }))
            .await
            .map_err(|_| SessionError::Stopping)?;
        Ok(answer.await.map_err(|_| SessionError::Stopping)??)
    }
    pub async fn finish_rotation(
        &self,
        request: RotationRequest,
        outcome: RotationOutcome,
    ) -> Result<RotationPreparation, BackendError> {
        let (reply, answer) = oneshot::channel();
        self.inbox
            .send(CoreMsg::Rotation(RotationMsg::Finish {
                request,
                outcome,
                reply,
            }))
            .await
            .map_err(|_| SessionError::Stopping)?;
        Ok(answer.await.map_err(|_| SessionError::Stopping)??)
    }
    pub async fn rotation_refusals(
        &self,
        provider: AccountProvider,
        place_id: String,
        credential: String,
    ) -> Result<Vec<String>, BackendError> {
        let (reply, answer) = oneshot::channel();
        self.inbox
            .send(CoreMsg::Rotation(RotationMsg::Refusals {
                provider,
                place_id,
                credential,
                reply,
            }))
            .await
            .map_err(|_| SessionError::Stopping)?;
        Ok(answer.await.map_err(|_| SessionError::Stopping)??)
    }
    pub async fn rotation_models(
        &self,
        provider: AccountProvider,
        place_id: String,
        refused_only: bool,
    ) -> Result<Vec<String>, BackendError> {
        let (reply, answer) = oneshot::channel();
        self.inbox
            .send(CoreMsg::Rotation(RotationMsg::Models {
                provider,
                place_id,
                refused_only,
                reply,
            }))
            .await
            .map_err(|_| SessionError::Stopping)?;
        Ok(answer.await.map_err(|_| SessionError::Stopping)??)
    }
    pub async fn explain_rotation(
        &self,
        provider: AccountProvider,
        reasons: Vec<(String, String)>,
    ) -> Result<(), BackendError> {
        let (reply, answer) = oneshot::channel();
        self.inbox
            .send(CoreMsg::Rotation(RotationMsg::Explain {
                provider,
                reasons,
                reply,
            }))
            .await
            .map_err(|_| SessionError::Stopping)?;
        Ok(answer.await.map_err(|_| SessionError::Stopping)??)
    }
    pub async fn rotation_off(&self, provider: AccountProvider) -> Result<(), BackendError> {
        let (reply, answer) = oneshot::channel();
        self.inbox
            .send(CoreMsg::Rotation(RotationMsg::Off { provider, reply }))
            .await
            .map_err(|_| SessionError::Stopping)?;
        Ok(answer.await.map_err(|_| SessionError::Stopping)??)
    }
}

impl SessionCore {
    pub(super) async fn rotation_message(&mut self, message: RotationMsg) {
        match message {
            RotationMsg::Pending { reply } => {
                let result = self.pending_rotations().await;
                let _ = reply.send(result);
            }
            RotationMsg::Prepare { request, reply } => {
                let result = self.prepare_rotation(request).await;
                let _ = reply.send(result);
            }
            RotationMsg::Finish {
                request,
                outcome,
                reply,
            } => {
                let result = self.finish_rotation(request, outcome).await;
                let _ = reply.send(result);
            }
            RotationMsg::Refusals {
                provider,
                place_id,
                credential,
                reply,
            } => {
                let result = self
                    .rotation_refusals(provider, &place_id, &credential)
                    .await;
                let _ = reply.send(result);
            }
            RotationMsg::Models {
                provider,
                place_id,
                refused_only,
                reply,
            } => {
                let result = self
                    .rotation_models(provider, &place_id, refused_only)
                    .await;
                let _ = reply.send(result);
            }
            RotationMsg::Explain {
                provider,
                reasons,
                reply,
            } => {
                let result = self.explain_rotation(provider, &reasons).await;
                let _ = reply.send(result);
            }
            RotationMsg::Off { provider, reply } => {
                let result = self.rotation_off(provider).await;
                let _ = reply.send(result);
            }
        }
        self.release_rotation_admissions().await;
    }

    pub(super) async fn pending_rotations(&mut self) -> Result<Vec<RotationRequest>, SessionError> {
        let saved = SessionStore::read(&self.store, |conn| {
            let mut stmt = conn.prepare("SELECT id FROM sessions WHERE json_valid(body) AND json_type(body, '$.rotationContinuation') = 'object' ORDER BY id")?;
            let ids = stmt.query_map([], |row| row.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
            ids.into_iter().map(|id| Ok((id.clone(), read_continuation(conn, &id)?))).collect::<Result<Vec<_>, SessionError>>()
        }).await?;
        let mut requests = Vec::new();
        for (id, saved) in saved {
            if let Some(saved) = saved {
                if !requests
                    .iter()
                    .any(|r: &RotationRequest| r.operation_id == saved.request.operation_id)
                {
                    requests.push(saved.request.clone());
                }
                if saved.holds() {
                    self.rotations
                        .admissions
                        .insert(saved.request.operation_id.clone(), saved.request.clone());
                }
                self.rotations.saved.insert(id, saved);
            }
        }
        Ok(requests)
    }

    fn rotation_place_of(
        &self,
        value: &minicode_protocol::sessions::HostSession,
        provider: AccountProvider,
    ) -> Option<String> {
        self.launcher
            .harness(value.session.harness)
            .and_then(|harness| harness.rotation_place(&value.session.model, provider))
            .map(str::to_owned)
    }

    pub(super) async fn rotation_takes_refusal(&mut self, id: &str) -> bool {
        let Some(value) = self.state.sessions.get(id).map(|state| &state.value) else {
            return false;
        };
        let counts = self.rotations.refused(value)
            && self.rotations.refused[id].credential.is_some()
            && spent(value, self.clock.now_ms());
        let providers: Vec<_> = [
            AccountProvider::Claude,
            AccountProvider::Codex,
            AccountProvider::Opencode,
            AccountProvider::Antigravity,
        ]
        .into_iter()
        .filter(|provider| self.rotation_place_of(value, *provider).is_some())
        .collect();
        if !counts || providers.is_empty() {
            return false;
        }
        let rotating = match self.settings.values(vec![SettingKey::AccountsAutoRotate]).await {
            Ok(values) => values.into_iter().find_map(|change| match change {
                SettingChange::AccountsAutoRotate(rotate) => Some(rotate),
                _ => None,
            }),
            Err(error) => {
                tracing::warn!(
                    event = "sessions.fallback_settings",
                    error_kind = %error.cause(),
                    session_id = id,
                    "cannot read accounts.autoRotate, so the turn falls back as with rotation off: {error}"
                );
                None
            }
        }
        .is_some_and(|rotate| providers.iter().any(|provider| rotate.enabled(*provider)));
        if rotating {
            self.rotations.deferred.insert(id.to_owned());
        }
        rotating
    }

    async fn rotation_falls_back(&mut self, id: &str) -> Result<bool, SessionError> {
        let Some(current) = self.state.sessions.get(id).cloned() else {
            return Ok(false);
        };
        let Some(run_id) = current.value.run_id.clone() else {
            return Ok(false);
        };
        if current.run.is_some() || self.rotation_holds(id) {
            return Ok(false);
        }
        self.state.fallbacks = self.session_fallbacks(id).await;
        let mut next = current.clone();
        let reason = if current
            .value
            .session
            .usage_limit
            .as_ref()
            .is_some_and(|limit| limit.account_block.is_some())
        {
            FallbackReason::Billing
        } else {
            FallbackReason::UsageLimit
        };
        let fell_back =
            crate::fallback::fall_back(&self.state, &current, &mut next, &run_id, reason);
        self.state.fallbacks = Vec::new();
        let Some(changed) = fell_back else {
            return Ok(false);
        };
        if let Some(fallback) = crate::fallback::recorded(&next.value.session, &run_id) {
            tracing::info!(
                event = "sessions.fallback",
                session_id = id,
                reason = ?fallback.reason,
                from_harness = fallback.from.harness.as_str(),
                to_harness = fallback.to.harness.as_str(),
            );
        }
        next.pending.merge(changed);
        self.drop_refusal(id).await?;
        let decision = crate::decide::Decision {
            next: Some(next),
            effects: vec![
                crate::effects::Effect::Persist {
                    event: crate::store::SaveEvent::Changed,
                },
                crate::effects::Effect::Publish,
                crate::effects::Effect::Drain,
            ],
        };
        self.apply(id, decision).await?;
        Ok(true)
    }

    pub(super) fn rotation_holds(&self, id: &str) -> bool {
        self.rotations
            .saved
            .get(id)
            .is_some_and(Continuation::holds)
    }

    pub(super) fn rotation_admission_held(
        &self,
        value: &minicode_protocol::sessions::HostSession,
    ) -> bool {
        let id = value.session.id.as_str();
        if self
            .rotations
            .saved
            .get(id)
            .is_some_and(|saved| saved.holds() && saved.stage != Stage::Waiting)
        {
            return true;
        }
        if self.rotations.saved.get(id).is_some_and(|saved| {
            saved.stage == Stage::Dispatched
                && self
                    .rotations
                    .admissions
                    .get(&saved.request.operation_id)
                    .is_some_and(|request| {
                        request.provider == saved.request.provider
                            && request.place_id == saved.request.place_id
                            && self
                                .launcher
                                .harness(value.session.harness)
                                .and_then(|harness| {
                                    harness.rotation_place(&value.session.model, request.provider)
                                })
                                == Some(request.place_id.as_str())
                    })
        }) {
            return false;
        }
        let mut ancestor = value.session.parent_session_id.as_deref();
        let mut seen = HashSet::new();
        while let Some(parent) = ancestor {
            if !seen.insert(parent) {
                break;
            }
            if self
                .rotations
                .saved
                .get(parent)
                .is_some_and(|saved| matches!(saved.stage, Stage::Waiting | Stage::Dispatched))
                && self
                    .state
                    .sessions
                    .get(parent)
                    .is_some_and(|state| state.run.is_some())
            {
                return false;
            }
            ancestor = self
                .state
                .sessions
                .get(parent)
                .and_then(|state| state.value.session.parent_session_id.as_deref());
        }
        if self.rotation_holds(id) {
            return true;
        }
        self.rotations
            .admissions
            .values()
            .chain(
                self.rotations
                    .saved
                    .values()
                    .filter(|saved| saved.holds())
                    .map(|saved| &saved.request),
            )
            .any(|request| {
                self.launcher
                    .harness(value.session.harness)
                    .and_then(|harness| {
                        harness.rotation_place(&value.session.model, request.provider)
                    })
                    == Some(request.place_id.as_str())
            })
    }

    pub(super) fn rotation_waits_for_admission(&mut self, id: &str) -> bool {
        let held = self
            .state
            .sessions
            .get(id)
            .is_some_and(|state| self.rotation_admission_held(&state.value));
        if held {
            self.rotations.admission_waiters.insert(id.to_owned());
        }
        held
    }

    pub(super) async fn release_rotation_admissions(&mut self) {
        let waiting: Vec<_> = self.rotations.admission_waiters.iter().cloned().collect();
        for id in waiting {
            if !self.rotation_waits_for_admission(&id) {
                self.rotations.admission_waiters.remove(&id);
                self.track_usage_limit(&id);
                super::boxed(|| self.drain(&id)).await;
            }
        }
    }

    pub(super) fn rotation_blocks_resume(&mut self, id: &str) -> bool {
        self.rotation_waits_for_admission(id)
            || self.rotations.saved.get(id).is_some_and(|saved| {
                matches!(saved.stage, Stage::Blocked | Stage::Dispatched)
                    && self
                        .state
                        .sessions
                        .get(id)
                        .is_some_and(|state| state.value.run_id == saved.run_id)
            })
    }

    pub(super) async fn save_continuation(
        &mut self,
        id: &str,
        value: Option<Continuation>,
    ) -> Result<(), SessionError> {
        self.flush(id).await?;
        let (key, saved) = (id.to_owned(), value.clone());
        SessionStore::write(&self.store, move |tx| {
            let json = saved.as_ref().map(serde_json::to_string).transpose().map_err(|source| SessionError::Encode { what: "rotation continuation".into(), source })?;
            tx.execute("UPDATE sessions SET body = CASE WHEN ?2 IS NULL THEN json_remove(body, '$.rotationContinuation') ELSE json_set(body, '$.rotationContinuation', json(?2)) END WHERE id = ?1", rusqlite::params![key, json])?;
            Ok(())
        }).await?;
        match value {
            Some(value) => {
                self.rotations.saved.insert(id.to_owned(), value);
            }
            None => {
                self.rotations.saved.remove(id);
            }
        }
        Ok(())
    }

    pub(super) async fn supersede_rotation(&mut self, id: &str) -> Result<(), SessionError> {
        if !self.rotations.saved.contains_key(id) {
            let key = id.to_owned();
            if let Some(saved) =
                SessionStore::read(&self.store, move |conn| read_continuation(conn, &key)).await?
            {
                self.rotations.saved.insert(id.to_owned(), saved);
            }
        }
        if let Some(mut saved) = self.rotations.saved.get(id).cloned() {
            saved.stage = Stage::Blocked;
            saved.error = Some(SUPERSEDED.into());
            self.save_continuation(id, Some(saved)).await?;
        }
        self.drop_refusal(id).await?;
        self.set_rotation_error(id, None).await
    }
}

fn command_id(saved: &Continuation, id: &str) -> String {
    use sha2::{Digest, Sha256};
    format!(
        "rotation-continue:{}",
        hex::encode(Sha256::digest(format!(
            "{}:{id}:{}",
            saved.request.operation_id,
            saved.run_id.as_deref().unwrap_or_default()
        )))
    )
}

pub(crate) fn read_refusal(conn: &Connection, id: &str) -> Result<Option<Refusal>, SessionError> {
    let json: Option<String> = conn.query_row("SELECT json_extract(body, '$.rotationRefusal') FROM sessions WHERE id = ?1 AND json_valid(body)", [id], |row| row.get(0)).optional()?.flatten();
    json.map(|json| {
        serde_json::from_str(&json).map_err(|source| SessionError::Encode {
            what: "saved rotation refusal".into(),
            source,
        })
    })
    .transpose()
}

pub(crate) fn read_continuation(
    conn: &Connection,
    id: &str,
) -> Result<Option<Continuation>, SessionError> {
    let json: Option<String> = conn.query_row("SELECT json_extract(body, '$.rotationContinuation') FROM sessions WHERE id = ?1 AND json_valid(body)", [id], |row| row.get(0)).optional()?.flatten();
    json.map(|json| {
        serde_json::from_str(&json).map_err(|source| SessionError::Encode {
            what: "saved rotation continuation".into(),
            source,
        })
    })
    .transpose()
}

fn refused(reason: &'static str) -> SessionError {
    BackendError::new(
        ErrorCode::Busy,
        "account rotation is waiting or was superseded",
    )
    .with_reason(reason)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_harness::api::HarnessEvent;

    #[test]
    fn google_rotation_authorizes_only_the_recorded_continuation_turn() {
        use minicode_protocol::sessions::UserBlock;
        use minicode_transcript::turns::running_turn;
        use std::sync::Arc;

        let target = ResumeAccount {
            id: "B".into(),
            generation: "first".into(),
        };
        let mut session = crate::core::fixtures::value("s1", Vec::new()).session;
        session.harness = minicode_protocol::HarnessId::new("antigravity");
        let saved = Continuation {
            request: RotationRequest {
                operation_id: "rotation1".into(),
                provider: AccountProvider::Antigravity,
                place_id: "default".into(),
                from_account_id: "A".into(),
                to_account_id: target.id.clone(),
                session_ids: vec![session.id.clone()],
            },
            run_id: Some("paused-run".into()),
            native_id: Some("conversation-on-A".into()),
            harness: session.harness,
            cwd: session.cwd.clone(),
            stage: Stage::Dispatched,
            interrupted: true,
            run_stopped: true,
            google_target: Some(target.clone()),
            error: None,
        };
        let command = command_id(&saved, &session.id);
        session.blocks.push(Arc::new(Block::User(UserBlock {
            id: command.clone(),
            turn: Some(running_turn("resumed-run")),
            ..UserBlock::default()
        })));
        let mut rotations = Rotations::default();
        rotations.saved.insert(session.id.clone(), saved);
        assert_eq!(rotations.google_target(&session, "paused-run"), None);
        assert_eq!(
            rotations.google_target(&session, "resumed-run"),
            Some(target)
        );
        assert_eq!(rotations.google_target(&session, &command), None);
    }

    #[test]
    fn a_refusal_counts_only_while_its_turn_stays_paused() {
        let mut value = crate::core::fixtures::value("s1", Vec::new());
        value.run_id = Some("r1".into());
        value.session.usage_limit = Some(minicode_protocol::sessions::UsageLimit::default());
        let mut rotations = Rotations::default();
        assert!(!rotations.refused(&value), "nothing was refused");
        rotations.refused.insert(
            "s1".into(),
            Refusal {
                run_id: Some("r1".into()),
                credential: Some("A".into()),
                at: None,
                superseded: false,
            },
        );
        assert!(rotations.refused(&value));
        let mut later = value.clone();
        later.run_id = Some("r2".into());
        assert!(
            !rotations.refused(&later),
            "a later turn isn't the refused one"
        );
        let mut dismissed = value.clone();
        dismissed.session.usage_limit = None;
        assert!(!rotations.refused(&dismissed));
        let mut archived = value.clone();
        archived.archived = true;
        assert!(!rotations.refused(&archived));
        rotations.forget_member("s1");
        assert!(!rotations.refused(&value));
    }

    fn tool(id: &str) -> HarnessSignal {
        HarnessSignal::Event(HarnessEvent::ToolStarted {
            call_id: id.into(),
            title: "test tool".into(),
            kind: None,
            status: Some("in_progress".into()),
            background: false,
            preview: None,
            paths: Vec::new(),
            agent_model: None,
        })
    }
    #[test]
    fn idle_compaction_requires_known_execution() {
        let mut execution = Execution::default();
        assert!(!execution.quiescent());
        execution.observe(&HarnessSignal::ExecutionState {
            running: Vec::new(),
            agents: Vec::new(),
            known: true,
        });
        assert!(execution.quiescent());
        execution.observe(&HarnessSignal::ExecutionState {
            running: Vec::new(),
            agents: Vec::new(),
            known: false,
        });
        assert!(!execution.quiescent());
    }

    #[test]
    fn display_background_emptiness_never_ends_execution() {
        let mut execution = Execution::default();
        execution.observe(&tool("call"));
        execution.observe(&HarnessSignal::ExecutionState {
            running: vec!["child".into()],
            agents: Vec::new(),
            known: true,
        });
        execution.observe(&HarnessSignal::Event(HarnessEvent::BackgroundUpdated {
            tasks: Vec::new(),
            agents: 0,
        }));
        assert!(execution.blocked());
        execution.observe(&HarnessSignal::Event(HarnessEvent::ToolUpdated {
            call_id: "call".into(),
            title: None,
            kind: None,
            status: Some("completed".into()),
            detail: None,
            preview: None,
            paths: Vec::new(),
            agent_model: None,
        }));
        assert!(execution.blocked(), "child still runs");
        execution.observe(&HarnessSignal::ExecutionState {
            running: Vec::new(),
            agents: Vec::new(),
            known: false,
        });
        assert!(execution.blocked(), "unknown state is not an empty ledger");
        execution.observe(&HarnessSignal::ExecutionState {
            running: Vec::new(),
            agents: Vec::new(),
            known: true,
        });
        assert!(!execution.blocked());
        execution.observe(&HarnessSignal::Exited {
            code: Some(1),
            signal: None,
        });
        assert!(execution.blocked(), "unexpected exit remains unknown");
    }
    #[test]
    fn update_first_calls_need_explicit_active_status_and_terminal_completion() {
        let update = |status: Option<&str>| {
            HarnessSignal::Event(HarnessEvent::ToolUpdated {
                call_id: "call".into(),
                title: None,
                kind: None,
                status: status.map(str::to_owned),
                detail: None,
                preview: None,
                paths: Vec::new(),
                agent_model: None,
            })
        };
        for status in ["pending", "running", "in_progress"] {
            for terminal in [
                "completed",
                "failed",
                "cancelled",
                "canceled",
                "done",
                "error",
            ] {
                let mut execution = Execution::default();
                execution.observe(&update(None));
                assert!(!execution.blocked(), "metadata alone is not execution");
                execution.observe(&update(Some(status)));
                execution.observe(&update(None));
                assert!(execution.blocked(), "metadata cannot finish {status}");
                execution.observe(&update(Some(terminal)));
                execution.observe(&update(None));
                assert!(!execution.blocked(), "{terminal} must finish {status}");
            }
        }
    }
}
