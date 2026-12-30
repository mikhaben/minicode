use minicode_kernel::LogCause;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::rotation::Refusal;
use super::{CoreMsg, SessionCore};
use crate::command::ParsedCommand;
use crate::decide::CommandContext;
use crate::errors::SessionError;
use crate::park::after;
use crate::ports::ActiveCapacity;
use crate::store::SessionStore;
use minicode_harness::api::TurnOutcome;
use minicode_kernel::CommandId;
use minicode_platform::store::Store;
use minicode_protocol::accounts::AccountProvider;
use minicode_protocol::sessions::{
    Block, HostSession, SessionSendParams, SessionStatus, SessionUsageLimitUpdateParams,
};
use minicode_protocol::settings::{SettingChange, SettingKey};
use minicode_transcript::continuation::CONTINUE_PROMPT;
use tokio::sync::{mpsc, watch};

pub(crate) const RESUME_GRACE_MS: i64 = 60_000;

pub const RECHECK: Duration = Duration::from_secs(60);

const DEFAULT_PLACE: &str = "default";

pub(crate) fn resumes(value: &HostSession) -> bool {
    value.session.usage_limit.as_ref().is_some_and(|limit| {
        limit.resume_at_reset && limit.account_block.is_none() && !value.archived
    })
}

pub(crate) fn armed(value: &HostSession) -> Option<i64> {
    resumes(value)
        .then(|| value.session.usage_limit.as_ref()?.resets_at)
        .flatten()
}

pub(crate) fn expires(value: &HostSession) -> Option<i64> {
    let limit = value.session.usage_limit.as_ref()?;
    (!value.archived && !limit.resume_at_reset && limit.account_block.is_none())
        .then_some(limit.resets_at)
        .flatten()
        .filter(|resets_at| refused_turn_started(value).is_none_or(|at| *resets_at > at))
}

fn refused_turn_started(value: &HostSession) -> Option<i64> {
    value
        .session
        .blocks
        .iter()
        .rev()
        .find_map(|block| match &**block {
            Block::User(user) => user.turn.as_ref().filter(|turn| turn.quota.is_some()),
            _ => None,
        })
        .and_then(|turn| turn.started_at)
}

pub(crate) fn due(value: &HostSession, idle: bool, now: i64) -> bool {
    idle && armed(value).is_some_and(|resets_at| now >= resets_at.saturating_add(RESUME_GRACE_MS))
}

pub(crate) fn expiry_due(value: &HostSession, idle: bool, now: i64) -> bool {
    idle && expires(value).is_some_and(|resets_at| now >= resets_at.saturating_add(RESUME_GRACE_MS))
}

pub(crate) fn stale_limit_recovered(
    value: &HostSession,
    refused_credential: Option<&str>,
    limit_at: Option<i64>,
    capacity: &ActiveCapacity,
) -> bool {
    if value.archived || resumes(value) {
        return false;
    }
    let Some(limit) = value.session.usage_limit.as_ref() else {
        return false;
    };
    let switched = refused_credential.is_some_and(|credential| credential != capacity.identity);
    if limit.account_block.is_some() {
        return switched;
    }
    if switched {
        return true;
    }
    limit_at.is_some_and(|recorded| capacity.fetched_at > recorded)
}

pub(crate) fn limit_recorded_at(value: &HostSession, refusal: Option<&Refusal>) -> Option<i64> {
    if let Some(at) = refusal.and_then(|refusal| refusal.at) {
        return Some(at);
    }
    let turn_at = value.run_id.as_deref().and_then(|run_id| {
        value
            .session
            .blocks
            .iter()
            .rev()
            .find_map(|block| match &**block {
                Block::User(user)
                    if user.turn.as_ref().is_some_and(|turn| turn.run_id == run_id) =>
                {
                    user.turn
                        .as_ref()
                        .and_then(|turn| turn.ended_at.or(turn.started_at))
                }
                _ => None,
            })
    });
    turn_at.or(Some(value.updated_at))
}

pub(super) async fn forward_recovery(
    mut changes: watch::Receiver<()>,
    core: mpsc::Sender<CoreMsg>,
) {
    loop {
        let received = tokio::select! {
            () = core.closed() => return,
            changed = changes.changed() => changed,
        };
        if received.is_err() || core.send(CoreMsg::UsageRecoveryCheck).await.is_err() {
            return;
        }
    }
}

pub(crate) async fn limits_at_boot(
    store: &Store,
) -> Result<(Vec<String>, Vec<String>), SessionError> {
    SessionStore::read(store, |conn| {
        let mut stmt = conn.prepare(
            "SELECT id, COALESCE(json_extract(body, '$.session.usageLimit.resumeAtReset'), 0), \
             json_type(body, '$.session.usageLimit.accountBlock'), \
             json_type(body, '$.session.usageLimit.resetsAt') \
             FROM sessions WHERE archived = 0 AND json_valid(body) \
             AND json_type(body, '$.session.usageLimit') = 'object' ORDER BY id",
        )?;
        let mut armed = Vec::new();
        let mut recoverable = Vec::new();
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let resume_at_reset: i64 = row.get(1)?;
            let account_block: Option<String> = row.get(2)?;
            let resets_at: Option<String> = row.get(3)?;
            if resume_at_reset == 1 && account_block.is_none() {
                armed.push(id);
            } else {
                if account_block.is_none()
                    && matches!(resets_at.as_deref(), Some("integer" | "real"))
                {
                    armed.push(id.clone());
                }
                recoverable.push(id);
            }
        }
        Ok((armed, recoverable))
    })
    .await
}

pub(crate) fn settled_error_kind(
    outcome: &TurnOutcome,
    value: &HostSession,
) -> Option<std::borrow::Cow<'static, str>> {
    let failed = outcome.error_kind()?;
    Some(
        if value.session.usage_limit.is_some() && !outcome.auth_required() {
            USAGE_LIMITED.into()
        } else {
            failed
        },
    )
}

pub(crate) const USAGE_LIMITED: &str = "harness.UsageLimited";

pub(crate) fn resume_command_id(session_id: &str, run_id: Option<&str>, resets_at: i64) -> String {
    let run_id = run_id.unwrap_or_default();
    hex::encode(Sha256::digest(format!(
        "usage-continue:{session_id}:{run_id}:{resets_at}"
    )))
}

pub(crate) fn reset_command_id(session_id: &str, run_id: Option<&str>, disarms: bool) -> String {
    let run_id = run_id.unwrap_or_default();
    let kind = if disarms {
        "usage-reset-disarm"
    } else {
        "usage-reset"
    };
    hex::encode(Sha256::digest(format!("{kind}:{session_id}:{run_id}")))
}

struct Wait {
    resets_at: i64,
    armed: bool,
    timer: Option<u64>,
    spent: bool,
}

#[derive(Default)]
pub(crate) struct UsageResumes {
    waits: HashMap<String, Wait>,
    looked_up: HashMap<String, Option<String>>,
    recoverable: HashSet<String>,
}

impl UsageResumes {
    pub(super) fn forget(&mut self, id: &str) {
        self.waits.remove(id);
        self.looked_up.remove(id);
        self.recoverable.remove(id);
    }
}

#[cfg(test)]
impl UsageResumes {
    pub(super) fn retention_counts(&self) -> (usize, usize, usize) {
        (
            self.waits.len(),
            self.looked_up.len(),
            self.recoverable.len(),
        )
    }
}

struct UsageSnapshot {
    archived: bool,
    idle: bool,
    carried: bool,
    resumes: bool,
    wait_reset: Option<(i64, bool)>,
    has_limit: bool,
    needs_lookup: bool,
    run_id: Option<String>,
    provider: Option<AccountProvider>,
}

impl SessionCore {
    fn usage_provider(&self, harness: &minicode_protocol::HarnessId) -> Option<AccountProvider> {
        self.state
            .harnesses
            .get(harness)
            .and_then(|harness| harness.account_provider)
            .and_then(|name| serde_json::from_value(serde_json::Value::from(name)).ok())
            .filter(|provider| *provider != AccountProvider::Unknown)
    }

    fn usage_snapshot(&self, value: &HostSession, idle: bool, carried: bool) -> UsageSnapshot {
        let limited = value.session.usage_limit.as_ref();
        UsageSnapshot {
            archived: value.archived,
            idle,
            carried,
            resumes: resumes(value),
            wait_reset: armed(value)
                .map(|at| (at, true))
                .or_else(|| expires(value).map(|at| (at, false))),
            has_limit: limited.is_some(),
            needs_lookup: limited
                .is_some_and(|limit| limit.resets_at.is_none() && limit.account_block.is_none()),
            run_id: value.run_id.clone(),
            provider: self.usage_provider(&value.session.harness),
        }
    }

    pub(super) async fn auto_resume_at_reset_enabled(&self) -> bool {
        self.settings
            .values(vec![SettingKey::SessionsAutoResumeAtReset])
            .await
            .is_ok_and(|values| {
                values
                    .iter()
                    .any(|change| matches!(change, SettingChange::SessionsAutoResumeAtReset(true)))
            })
    }

    pub(super) fn seed_recoverable_limits(&mut self, ids: Vec<String>) {
        self.usage.recoverable.extend(ids);
    }

    pub(super) async fn arm_usage_resumes(&mut self, ids: Vec<String>) {
        for session_id in ids {
            if self.load(&session_id).await.is_ok() {
                self.track_usage_limit(&session_id);
            }
            self.release_if_idle(&session_id);
        }
    }

    pub(super) fn track_usage_limit(&mut self, session_id: &str) {
        let Some(snapshot) = self.state.sessions.get(session_id).map(|state| {
            let idle = state.run.is_none() && state.value.status != SessionStatus::Running;
            self.usage_snapshot(&state.value, idle, state.unknown_reset_auto_guard)
        }) else {
            return;
        };
        self.track_usage_limit_snapshot(session_id, snapshot);
    }

    pub(super) fn track_cold_usage_limit(&mut self, session_id: &str, value: &HostSession) {
        let idle = value.status != SessionStatus::Running;
        let snapshot = self.usage_snapshot(value, idle, false);
        self.track_usage_limit_snapshot(session_id, snapshot);
    }

    fn track_usage_limit_snapshot(&mut self, session_id: &str, snapshot: UsageSnapshot) {
        if !snapshot.archived && snapshot.has_limit && !snapshot.resumes {
            self.usage.recoverable.insert(session_id.to_owned());
        } else {
            self.usage.recoverable.remove(session_id);
        }
        if self.rotation_blocks_resume(session_id) {
            return;
        }
        if !snapshot.has_limit {
            self.usage.looked_up.remove(session_id);
        }
        if snapshot.idle && snapshot.needs_lookup {
            self.look_up_reset_with(
                session_id,
                snapshot.run_id,
                snapshot.provider,
                snapshot.carried,
            );
        }
        if self.rotation_blocks_resume(session_id) {
            return;
        }
        let Some((resets_at, is_armed)) = snapshot.wait_reset else {
            self.usage.waits.remove(session_id);
            return;
        };
        let current = self.usage.waits.get(session_id);
        let kept = current.is_some_and(|wait| {
            wait.resets_at == resets_at
                && wait.armed == is_armed
                && (wait.spent || wait.timer.is_some())
        });
        if kept || !snapshot.idle || self.state.closing || self.tree_paused(session_id) {
            if !kept {
                let wait = Wait {
                    resets_at,
                    armed: is_armed,
                    timer: None,
                    spent: false,
                };
                self.usage.waits.insert(session_id.to_owned(), wait);
            }
            return;
        }
        let deadline = resets_at.saturating_add(RESUME_GRACE_MS);
        let left = deadline.saturating_sub(self.clock.now_ms()).max(0);
        let delay = Duration::from_millis(left.unsigned_abs()).min(RECHECK);
        self.wait_usage_reset(session_id, resets_at, is_armed, delay);
    }

    fn wait_usage_reset(&mut self, session_id: &str, resets_at: i64, armed: bool, delay: Duration) {
        let timer = self.next_id();
        let wait = Wait {
            resets_at,
            armed,
            timer: Some(timer),
            spent: false,
        };
        self.usage.waits.insert(session_id.to_owned(), wait);
        let due = CoreMsg::UsageResumeDue {
            session_id: session_id.to_owned(),
            timer,
        };
        after(delay, self.outbox.clone(), due);
    }

    pub(super) async fn usage_resume_due(&mut self, session_id: &str, timer: u64) {
        let Some(wait) = self.usage.waits.get_mut(session_id) else {
            return;
        };
        if wait.timer != Some(timer) {
            return;
        }
        wait.timer = None;
        if self.state.closing || self.tree_paused(session_id) {
            return;
        }
        if self.load(session_id).await.is_err() {
            self.usage.waits.remove(session_id);
            return;
        }
        if self.rotation_blocks_resume(session_id) {
            return;
        }
        let Some(state) = self.state.sessions.get(session_id) else {
            return;
        };
        let idle = state.run.is_none() && state.value.status != SessionStatus::Running;
        let now = self.clock.now_ms();
        if expiry_due(&state.value, idle, now) {
            let resets_at = expires(&state.value);
            if self.clear_expired_usage_limit(session_id).await {
                if let Some(wait) = self.usage.waits.get_mut(session_id) {
                    wait.spent = true;
                }
                super::boxed(|| self.drain(session_id)).await;
                self.rotation_changes.send_replace(());
            } else if let Some(resets_at) = resets_at
                && self
                    .state
                    .sessions
                    .get(session_id)
                    .and_then(|state| expires(&state.value))
                    == Some(resets_at)
            {
                self.wait_usage_reset(session_id, resets_at, false, RECHECK);
            }
            return;
        }
        if !due(&state.value, idle, now) {
            return;
        }
        let Some(resets_at) = armed(&state.value) else {
            return;
        };
        let command_id = resume_command_id(session_id, state.value.run_id.as_deref(), resets_at);
        if let Some(wait) = self.usage.waits.get_mut(session_id) {
            wait.spent = true;
        }
        let params = SessionSendParams {
            session_id: session_id.to_owned(),
            text: CONTINUE_PROMPT.to_owned(),
            ..SessionSendParams::default()
        };
        let ctx = CommandContext::system(CommandId(command_id), state.value.app);
        let sent = super::boxed(|| self.command(ParsedCommand::Send(Box::new(params)), ctx)).await;
        match sent {
            Ok(_) => {}
            Err(error) if super::queue::update_reserved(&error) => {
                self.wait_usage_reset(session_id, resets_at, true, RECHECK);
            }
            Err(error) => tracing::warn!(
                error_kind = %error.cause(),
                event = "sessions.usage_resume",
                subsystem = "sessions",
                outcome = "error",
                session = %session_id,
                "cannot continue a session at its usage limit's reset: {error}"
            ),
        }
    }

    fn look_up_reset_with(
        &mut self,
        session_id: &str,
        run_id: Option<String>,
        provider: Option<AccountProvider>,
        carried: bool,
    ) {
        if self.rotation_blocks_resume(session_id) {
            return;
        }
        if self.usage.looked_up.get(session_id) == Some(&run_id) {
            return;
        }
        let lookup = self.usage_resets.as_ref().map(Arc::clone).zip(provider);
        if lookup.is_none() && !carried {
            return;
        }
        self.usage
            .looked_up
            .insert(session_id.to_owned(), run_id.clone());
        let (outbox, session_id) = (self.outbox.clone(), session_id.to_owned());
        tokio::spawn(async move {
            let resets_at = match lookup {
                Some((usage, provider)) => {
                    usage
                        .exhausted_reset(provider, DEFAULT_PLACE.to_owned())
                        .await
                }
                None => None,
            };
            let found = CoreMsg::UsageResetFound {
                session_id,
                run_id,
                resets_at,
            };
            let _ = outbox.send(found).await;
        });
    }

    pub(super) async fn usage_reset_found(
        &mut self,
        session_id: &str,
        run_id: Option<String>,
        resets_at: Option<i64>,
    ) {
        if self.load(session_id).await.is_err() {
            return;
        }
        let (unknown, carried) =
            self.state
                .sessions
                .get(session_id)
                .map_or((false, false), |state| {
                    let unknown = state.value.run_id == run_id
                        && !state.value.archived
                        && state
                            .value
                            .session
                            .usage_limit
                            .as_ref()
                            .is_some_and(|limit| {
                                limit.resets_at.is_none() && limit.account_block.is_none()
                            });
                    (unknown, state.unknown_reset_auto_guard)
                });
        if !unknown {
            return;
        }
        let ahead = resets_at.is_some_and(|resets_at| resets_at > self.clock.now_ms());
        let resume_at_reset = (carried && !ahead).then_some(false);
        if resets_at.is_none() && resume_at_reset.is_none() {
            return;
        }
        let params = SessionUsageLimitUpdateParams {
            app: None,
            session_id: session_id.to_owned(),
            dismiss: false,
            resume_at_reset,
            resets_at,
        };
        let Ok(owner) = self.app_of(session_id).await else {
            return;
        };
        let ctx = CommandContext::system(
            CommandId(reset_command_id(
                session_id,
                run_id.as_deref(),
                resume_at_reset == Some(false),
            )),
            owner,
        );
        let update = ParsedCommand::UsageLimitUpdate(params);
        if let Err(error) = super::boxed(|| self.command(update, ctx)).await {
            tracing::warn!(
                error_kind = %error.cause(),
                event = "sessions.usage_reset",
                subsystem = "sessions",
                outcome = "error",
                session = %session_id,
                "cannot save the reset time looked up for a usage limit: {error}"
            );
        }
    }

    pub(super) async fn reconcile_usage_limits(&mut self) {
        if self.state.closing || self.usage_resets.is_none() || self.usage.recoverable.is_empty() {
            return;
        }
        let mut ids: Vec<String> = self.usage.recoverable.iter().cloned().collect();
        ids.sort();
        for session_id in ids {
            match self.load(&session_id).await {
                Ok(()) => {}
                Err(SessionError::SessionNotFound(_)) => {
                    self.usage.recoverable.remove(&session_id);
                    continue;
                }
                Err(_) => continue,
            }
            let still_candidate = self.state.sessions.get(&session_id).is_some_and(|state| {
                let value = &state.value;
                !value.archived && value.session.usage_limit.is_some() && !resumes(value)
            });
            if !still_candidate {
                self.usage.recoverable.remove(&session_id);
                self.release_if_idle(&session_id);
                continue;
            }
            if self.reconcile_session_usage_limit(&session_id).await {
                super::boxed(|| self.drain(&session_id)).await;
                self.rotation_changes.send_replace(());
            }
            self.release_if_idle(&session_id);
        }
    }

    pub(super) async fn reconcile_session_usage_limit(&mut self, session_id: &str) -> bool {
        if self.state.closing || self.rotation_blocks_resume(session_id) {
            return false;
        }
        if !self.tree_paused(session_id)
            && self.state.sessions.get(session_id).is_some_and(|state| {
                let idle = state.run.is_none() && state.value.status != SessionStatus::Running;
                expiry_due(&state.value, idle, self.clock.now_ms())
            })
        {
            return self.clear_expired_usage_limit(session_id).await;
        }
        let Some(usage) = self.usage_resets.as_ref().map(Arc::clone) else {
            return false;
        };
        let Some((provider, place, model, run_id, limit_snapshot)) =
            self.state.sessions.get(session_id).and_then(|state| {
                let value = &state.value;
                let idle = state.run.is_none() && value.status != SessionStatus::Running;
                if !idle || value.archived || resumes(value) {
                    return None;
                }
                let limit = value.session.usage_limit.clone()?;
                let (provider, place) = self.limit_provider_place(value)?;
                Some((
                    provider,
                    place,
                    value.session.model.clone(),
                    value.run_id.clone(),
                    limit,
                ))
            })
        else {
            return false;
        };
        let refusal = self.limit_refusal(session_id).await.ok().flatten();
        let Some(capacity) = usage
            .active_capacity(provider, place.clone(), model.clone())
            .await
        else {
            return false;
        };
        if self.state.closing || self.rotation_blocks_resume(session_id) {
            return false;
        }
        let should_clear = self.state.sessions.get(session_id).is_some_and(|state| {
            let value = &state.value;
            let idle = state.run.is_none() && value.status != SessionStatus::Running;
            idle && value.run_id == run_id
                && value.session.model == model
                && value.session.usage_limit.as_ref() == Some(&limit_snapshot)
                && self.limit_provider_place(value) == Some((provider, place.clone()))
                && stale_limit_recovered(
                    value,
                    refusal
                        .as_ref()
                        .and_then(|refusal| refusal.credential.as_deref()),
                    limit_recorded_at(value, refusal.as_ref()),
                    &capacity,
                )
        });
        if !should_clear {
            return false;
        }
        let previous = self.state.sessions.get_mut(session_id).and_then(|state| {
            let previous = state.value.session.usage_limit.take();
            if previous.is_some() {
                state.pending.fields = true;
            }
            previous
        });
        if previous.is_none() {
            return false;
        }
        if let Err(error) = self.apply(session_id, crate::decide::saves_now()).await {
            if let Some(state) = self.state.sessions.get_mut(session_id) {
                state.value.session.usage_limit = previous;
            }
            tracing::warn!(
                error_kind = %error.cause(),
                event = "sessions.usage_recovery",
                subsystem = "sessions",
                outcome = "error",
                session = %session_id,
                "cannot clear recovered usage limit: {error}"
            );
            return false;
        }
        let _ = self.drop_refusal(session_id).await;
        let stale_process = self
            .runtime
            .get(session_id)
            .and_then(|runtime| runtime.process.as_ref())
            .and_then(|process| process.login.credential.as_deref())
            .is_some_and(|credential| credential != capacity.identity);
        if stale_process {
            self.park(session_id);
        }
        self.track_usage_limit(session_id);
        self.reports_dirty = true;
        true
    }

    async fn clear_expired_usage_limit(&mut self, session_id: &str) -> bool {
        let previous = self.state.sessions.get_mut(session_id).and_then(|state| {
            let previous = state.value.session.usage_limit.take();
            if previous.is_some() {
                state.pending.fields = true;
            }
            previous
        });
        if previous.is_none() {
            return false;
        }
        if let Err(error) = self.apply(session_id, crate::decide::saves_now()).await {
            if let Some(state) = self.state.sessions.get_mut(session_id) {
                state.value.session.usage_limit = previous;
            }
            tracing::warn!(
                error_kind = %error.cause(),
                event = "sessions.usage_recovery",
                subsystem = "sessions",
                outcome = "error",
                session = %session_id,
                "cannot clear expired usage limit: {error}"
            );
            return false;
        }
        let _ = self.drop_refusal(session_id).await;
        self.track_usage_limit(session_id);
        self.reports_dirty = true;
        true
    }

    fn limit_provider_place(&self, value: &HostSession) -> Option<(AccountProvider, String)> {
        let harness = self.launcher.harness(value.session.harness)?;
        for provider in [
            AccountProvider::Claude,
            AccountProvider::Codex,
            AccountProvider::Opencode,
            AccountProvider::Antigravity,
        ] {
            if let Some(place) = harness.rotation_place(&value.session.model, provider) {
                return Some((provider, place.to_owned()));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_protocol::sessions::UsageLimit;

    fn session(limited: bool) -> HostSession {
        let mut value = crate::core::fixtures::value("s1", Vec::new());
        value.session.usage_limit = limited.then(UsageLimit::default);
        value
    }

    #[test]
    fn a_failed_turn_with_a_usage_limit_settles_as_usage_limited() {
        let failed = TurnOutcome::Failed {
            message: "You've hit your usage limit.".into(),
            auth_required: false,
            unavailable: None,
        };
        assert_eq!(
            settled_error_kind(&failed, &session(true)).as_deref(),
            Some(USAGE_LIMITED)
        );
        assert_eq!(
            settled_error_kind(&failed, &session(false)).as_deref(),
            Some("harness.Failed")
        );
        assert_eq!(
            settled_error_kind(&TurnOutcome::Completed, &session(true)),
            None
        );
        assert_eq!(
            settled_error_kind(&TurnOutcome::Cancelled, &session(true)),
            None
        );
    }

    #[test]
    fn a_blocked_account_never_arms_a_resume_even_with_a_reset_time() {
        let mut value = session(true);
        let limit = UsageLimit {
            resets_at: Some(5_000),
            resume_at_reset: true,
            ..UsageLimit::default()
        };
        value.session.usage_limit = Some(limit.clone());
        assert_eq!(armed(&value), Some(5_000));
        value.session.usage_limit = Some(UsageLimit {
            account_block: Some(minicode_protocol::accounts::UsageFailureReason::CreditsExhausted),
            ..limit
        });
        assert_eq!(armed(&value), None);
        assert!(!due(&value, true, 1_000_000));
    }

    #[test]
    fn unarmed_expiry_requires_known_reset_no_block_and_unarchived_idle() {
        let mut value = session(true);
        value.session.usage_limit = Some(UsageLimit {
            resets_at: Some(5_000),
            resume_at_reset: false,
            ..UsageLimit::default()
        });
        assert_eq!(expires(&value), Some(5_000));
        assert!(!expiry_due(&value, true, 5_000 + RESUME_GRACE_MS - 1));
        assert!(expiry_due(&value, true, 5_000 + RESUME_GRACE_MS));
        assert!(!expiry_due(&value, false, 5_000 + RESUME_GRACE_MS));

        value.archived = true;
        assert_eq!(expires(&value), None);
        value.archived = false;

        value.session.usage_limit.as_mut().unwrap().resume_at_reset = true;
        assert_eq!(expires(&value), None);
        value.session.usage_limit.as_mut().unwrap().resume_at_reset = false;

        value.session.usage_limit.as_mut().unwrap().account_block =
            Some(minicode_protocol::accounts::UsageFailureReason::CreditsExhausted);
        assert_eq!(expires(&value), None);
        value.session.usage_limit.as_mut().unwrap().account_block = None;

        value.session.usage_limit.as_mut().unwrap().resets_at = None;
        assert_eq!(expires(&value), None);
    }

    #[test]
    fn an_unarmed_limit_refused_after_its_reset_never_expires() {
        use minicode_protocol::sessions::{LatestTurn, TurnQuota, TurnQuotaReason, UserBlock};

        let refused = |started_at, ended_at, resets_at| {
            let mut value = session(true);
            value.session.usage_limit = Some(UsageLimit {
                resets_at: Some(resets_at),
                ..UsageLimit::default()
            });
            value.session.blocks.push(Arc::new(Block::User(UserBlock {
                turn: Some(LatestTurn {
                    started_at: Some(started_at),
                    ended_at: Some(ended_at),
                    quota: Some(TurnQuota {
                        reason: TurnQuotaReason::UsageLimit,
                        account_id: None,
                        window: None,
                        resets_at: Some(resets_at),
                        resume_at_reset: Some(false),
                        account_block: None,
                    }),
                    ..LatestTurn::default()
                }),
                ..UserBlock::default()
            })));
            value
        };
        assert_eq!(expires(&refused(6_000, 6_500, 5_000)), None);
        assert_eq!(expires(&refused(4_000, 4_500, 5_000)), Some(5_000));
        assert_eq!(expires(&refused(4_000, 9_000, 5_000)), Some(5_000));

        let mut woken = refused(4_000, 4_500, 5_000);
        woken.session.blocks.push(Arc::new(Block::User(UserBlock {
            turn: Some(LatestTurn {
                started_at: Some(9_000),
                ..LatestTurn::default()
            }),
            ..UserBlock::default()
        })));
        assert_eq!(expires(&woken), Some(5_000));
    }

    #[test]
    fn a_sign_in_failure_after_a_usage_limit_logs_its_own_cause() {
        let sign_in = TurnOutcome::Failed {
            message: "Please sign in again.".into(),
            auth_required: true,
            unavailable: None,
        };
        assert_eq!(
            settled_error_kind(&sign_in, &session(true)).as_deref(),
            Some("harness.Failed")
        );
    }

    #[test]
    fn stale_limit_recovered_respects_account_switch_freshness_blocks_and_schedule() {
        let mut value = session(true);
        let limit_at = Some(10_000);
        let same_pre = ActiveCapacity {
            identity: "acct-a".into(),
            fetched_at: 10_000,
        };
        let same_post = ActiveCapacity {
            identity: "acct-a".into(),
            fetched_at: 10_001,
        };
        let other_pre = ActiveCapacity {
            identity: "acct-b".into(),
            fetched_at: 9_000,
        };

        assert!(!stale_limit_recovered(
            &value,
            Some("acct-a"),
            limit_at,
            &same_pre
        ));
        assert!(stale_limit_recovered(
            &value,
            Some("acct-a"),
            limit_at,
            &same_post
        ));
        assert!(stale_limit_recovered(
            &value,
            Some("acct-a"),
            limit_at,
            &other_pre
        ));
        assert!(stale_limit_recovered(&value, None, limit_at, &same_post));
        assert!(!stale_limit_recovered(&value, None, limit_at, &same_pre));

        value.session.usage_limit = Some(UsageLimit {
            resets_at: Some(50_000),
            resume_at_reset: true,
            ..UsageLimit::default()
        });
        assert!(!stale_limit_recovered(
            &value,
            Some("acct-a"),
            limit_at,
            &other_pre
        ));

        value.session.usage_limit = Some(UsageLimit {
            account_block: Some(minicode_protocol::accounts::UsageFailureReason::CreditsExhausted),
            ..UsageLimit::default()
        });
        assert!(!stale_limit_recovered(
            &value,
            Some("acct-a"),
            limit_at,
            &same_post
        ));
        assert!(!stale_limit_recovered(&value, None, limit_at, &same_post));
        assert!(stale_limit_recovered(
            &value,
            Some("acct-a"),
            limit_at,
            &other_pre
        ));

        let mut archived = session(true);
        archived.archived = true;
        assert!(!stale_limit_recovered(
            &archived,
            Some("acct-a"),
            limit_at,
            &other_pre
        ));
        assert!(!stale_limit_recovered(
            &session(false),
            Some("acct-a"),
            limit_at,
            &other_pre
        ));
    }

    #[test]
    fn limit_recorded_at_prefers_refusal_then_turn_then_updated_at() {
        use minicode_protocol::sessions::{LatestTurn, TurnState, UserBlock};

        let mut value = session(true);
        value.run_id = Some("r1".into());
        value.updated_at = 3_000;
        assert_eq!(limit_recorded_at(&value, None), Some(3_000));

        value.session.blocks.push(Arc::new(Block::User(UserBlock {
            id: "u1".into(),
            turn: Some(LatestTurn {
                run_id: "r1".into(),
                state: TurnState::Settled,
                started_at: Some(4_000),
                ended_at: Some(4_500),
                ..LatestTurn::default()
            }),
            ..UserBlock::default()
        })));
        assert_eq!(limit_recorded_at(&value, None), Some(4_500));

        let refusal = Refusal {
            run_id: Some("r1".into()),
            credential: Some("acct-a".into()),
            at: Some(5_000),
            superseded: false,
        };
        assert_eq!(limit_recorded_at(&value, Some(&refusal)), Some(5_000));
    }
}
