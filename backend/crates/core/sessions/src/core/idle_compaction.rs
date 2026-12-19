use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::sync::mpsc;

use super::configure::AppliedConfig;
use super::timers::is_leaf;
use super::{CoreMsg, SessionCore};
use crate::command::ParsedCommand;
use crate::decide::CommandContext;
use crate::errors::SessionError;
use crate::park::{ProcessState, after};
use crate::store::SessionStore;
use minicode_harness::api::{HarnessEvent, HarnessSignal, IdleCompactionOwner};
use minicode_kernel::CommandId;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::HarnessId;
use minicode_protocol::sessions::{
    Block, Compaction, CompactionOrigin, HostSession, RuntimeMode, Session, SessionCompactParams,
    SessionStatus, TurnState, UserBlock,
};
use minicode_protocol::settings::{SettingChange, SettingKey};

pub(crate) const IDLE_MS: i64 = 50 * 60 * 1000;
const RECHECK: Duration = super::usage_resume::RECHECK;
const PREFIX: &str = "idle-compact:";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Identity {
    harness: HarnessId,
    native: String,
    cwd: String,
    worktree: Option<String>,
    branch: Option<String>,
    transcript: Option<String>,
    agent_mode: Option<minicode_protocol::sessions::AgentModeSetting>,
    model: String,
    settings: BTreeMap<String, String>,
    mode: RuntimeMode,
    applied: AppliedConfig,
    stamp: String,
}

impl Identity {
    fn of(
        session: &Session,
        applied: AppliedConfig,
        stamp: String,
        agent_mode: Option<minicode_protocol::sessions::AgentModeSetting>,
    ) -> Option<Self> {
        Some(Self {
            harness: session.harness,
            native: crate::decide::resumable(session)?.clone(),
            cwd: session.cwd.clone(),
            worktree: session.worktree_cwd.clone(),
            branch: session.branch.clone(),
            transcript: session.provider_transcript.clone(),
            agent_mode,
            model: session.model.clone(),
            settings: session.model_settings.clone(),
            mode: session.runtime_mode,
            applied,
            stamp,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Episode {
    anchor: String,
    activity_at: i64,
    identity: Identity,
    quiescent: bool,
    attempted: bool,
    command_id: String,
}

impl Episode {
    fn command_id(&self, id: &str) -> String {
        format!(
            "{PREFIX}{}",
            hex::encode(Sha256::digest(format!(
                "{id}:{}:{}",
                self.anchor, self.activity_at
            )))
        )
    }
}

#[derive(Default)]
pub(super) struct IdleCompactions {
    episodes: HashMap<String, Episode>,
    timers: HashMap<String, u64>,
    activity: HashSet<String>,
    native_inputs: HashMap<String, HashMap<String, u64>>,
    enabled: bool,
}

impl IdleCompactions {
    pub(super) fn forget(&mut self, id: &str) {
        self.episodes.remove(id);
        self.timers.remove(id);
        self.activity.remove(id);
        self.native_inputs.remove(id);
    }
}

#[cfg(test)]
impl IdleCompactions {
    pub(super) fn retention_counts(&self) -> (usize, usize, usize, usize) {
        (
            self.episodes.len(),
            self.timers.len(),
            self.activity.len(),
            self.native_inputs.len(),
        )
    }
}

pub(crate) struct IdleRow {
    id: String,
    value: HostSession,
    has_draft: bool,
    needs_input: bool,
    attempted: bool,
}

enum DueCheck {
    Safe,
    Unsafe,
    IdentityChanged,
    Gone,
}

const IDLE_ROW: &str = "SELECT id, body, is_draft, needs_input, \
     coalesce(json_extract(body, '$.idleCompaction.attempted'), 0) FROM sessions";

fn idle_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<(String, String, bool, bool, bool)> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
    ))
}

fn decoded_row(columns: (String, String, bool, bool, bool)) -> Option<IdleRow> {
    let (id, body, has_draft, needs_input, attempted) = columns;
    let value = crate::store::decode_session(&id, &body).ok()?;
    Some(IdleRow {
        id,
        value,
        has_draft,
        needs_input,
        attempted,
    })
}

fn idle_candidates(conn: &Connection) -> Result<Vec<IdleRow>, SessionError> {
    let mut stmt = conn.prepare(&format!(
        "{IDLE_ROW} WHERE archived = 0 AND has_user_message = 1 AND status = 'idle' \
         AND json_valid(body) ORDER BY id"
    ))?;
    let rows = stmt.query_map([], idle_row)?;
    let mut candidates = Vec::new();
    for row in rows {
        candidates.extend(decoded_row(row?));
    }
    Ok(candidates)
}

pub(crate) fn idle_row_of(conn: &Connection, id: &str) -> Result<Option<IdleRow>, SessionError> {
    let columns = conn
        .prepare(&format!("{IDLE_ROW} WHERE id = ?1 AND json_valid(body)"))?
        .query_row([id], idle_row)
        .optional()?;
    Ok(columns.and_then(decoded_row))
}

pub(crate) fn maintenance(value: &HostSession) -> bool {
    value.run_id.as_deref().is_some_and(|run| {
        value.session.blocks.iter().any(|block| {
            matches!(&**block,
            Block::User(user) if user.id.starts_with(PREFIX)
                && user.turn.as_ref().is_some_and(|turn| turn.run_id == run))
        })
    })
}

fn anchor(value: &HostSession) -> Option<&UserBlock> {
    value
        .session
        .blocks
        .iter()
        .rev()
        .find_map(|block| match &**block {
            Block::User(user) if !user.draft && user.turn.is_some() => Some(user),
            _ => None,
        })
        .filter(|user| user.text != super::intents::COMPACT_COMMAND && !user.id.starts_with(PREFIX))
}

fn substantive_anchor(value: &HostSession) -> Option<&UserBlock> {
    value
        .session
        .blocks
        .iter()
        .rev()
        .find_map(|block| match &**block {
            Block::User(user)
                if !user.draft
                    && user.turn.is_some()
                    && user.text != super::intents::COMPACT_COMMAND
                    && !user.id.starts_with(PREFIX) =>
            {
                Some(user)
            }
            _ => None,
        })
}

fn settled_at(user: &UserBlock) -> Option<i64> {
    let turn = user.turn.as_ref()?;
    if !matches!(
        turn.state,
        TurnState::Settled | TurnState::Failed | TurnState::Stopped
    ) {
        return None;
    }
    Some(
        user.started_at?
            .saturating_add(i64::try_from(user.duration_ms?).ok()?),
    )
}

pub(crate) fn read_episode(conn: &Connection, id: &str) -> Result<Option<Episode>, SessionError> {
    let json: Option<String> = conn.query_row(
        "SELECT json_extract(body, '$.idleCompaction') FROM sessions WHERE id = ?1 AND json_valid(body)",
        [id], |row| row.get(0),
    ).optional()?.flatten();
    json.map(|json| {
        serde_json::from_str(&json).map_err(|source| SessionError::Encode {
            what: "idle compaction episode".into(),
            source,
        })
    })
    .transpose()
}

fn save_episode(tx: &Transaction<'_>, id: &str, episode: &Episode) -> Result<(), SessionError> {
    let json = serde_json::to_string(episode).map_err(|source| SessionError::Encode {
        what: "idle compaction episode".into(),
        source,
    })?;
    tx.execute(
        "UPDATE sessions SET body = json_set(body, '$.idleCompaction', json(?2)) WHERE id = ?1",
        rusqlite::params![id, json],
    )?;
    Ok(())
}

pub(super) fn claim(
    tx: &Transaction<'_>,
    id: &str,
    command: &str,
    now: i64,
) -> Result<(), SessionError> {
    let mut episode = read_episode(tx, id)?.ok_or_else(refused)?;
    if episode.attempted
        || episode.command_id != command
        || now.saturating_sub(episode.activity_at) < IDLE_MS
    {
        return Err(refused());
    }
    episode.attempted = true;
    save_episode(tx, id, &episode)
}

pub(crate) fn command_is_maintenance(command: &str) -> bool {
    command.starts_with(PREFIX)
}

pub(crate) fn project_origin(block: &mut Block) -> bool {
    match block {
        Block::User(user) if user.compaction.is_none() && command_is_maintenance(&user.id) => {
            user.compaction = Some(Compaction {
                origin: CompactionOrigin::Automatic,
            });
            true
        }
        _ => false,
    }
}

fn refused() -> SessionError {
    BackendError::new(ErrorCode::Busy, "idle compaction is not safe")
        .with_reason("idle_compaction_ineligible")
        .into()
}

impl SessionCore {
    pub(super) fn idle_input_sent(&mut self, session_id: &str, id: &str, process: u64) {
        self.idle
            .native_inputs
            .entry(session_id.to_owned())
            .or_default()
            .insert(id.to_owned(), process);
    }

    pub(super) fn idle_input_resolved(&mut self, session_id: &str, id: &str, process: u64) {
        if let Some(inputs) = self.idle.native_inputs.get_mut(session_id)
            && inputs.get(id) == Some(&process)
        {
            inputs.remove(id);
        }
    }

    pub(super) fn idle_inputs_submitted(&mut self, session_id: &str, process: u64) {
        let retained = self.state.sessions.get(session_id).is_some_and(|state| {
            self.state
                .retained_steers
                .contains(&state.value.session.harness)
        });
        if retained && let Some(inputs) = self.idle.native_inputs.get_mut(session_id) {
            inputs.retain(|_, owner| *owner == process);
        }
    }

    pub(super) fn idle_stamp(&self, id: &str) -> Option<String> {
        self.idle
            .episodes
            .get(id)
            .map(|episode| episode.identity.stamp.clone())
    }

    fn maintenance_running(&self, id: &str) -> bool {
        self.state
            .sessions
            .get(id)
            .is_some_and(|state| state.run.is_some() && maintenance(&state.value))
    }

    pub(super) fn release_idle_compaction(&mut self, id: &str) {
        if !self.idle.timers.contains_key(id) && !self.maintenance_running(id) {
            self.idle.episodes.remove(id);
            self.idle.activity.remove(id);
        }
        if self
            .idle
            .native_inputs
            .get(id)
            .is_some_and(HashMap::is_empty)
        {
            self.idle.native_inputs.remove(id);
        }
    }

    async fn invalidate_idle_episode(&mut self, id: &str) -> Result<(), SessionError> {
        let previous = match self.idle.episodes.get(id) {
            Some(episode) => Some(episode.clone()),
            None => {
                let key = id.to_owned();
                SessionStore::read(&self.store, move |conn| read_episode(conn, &key)).await?
            }
        };
        if let Some(mut episode) = previous {
            episode.attempted = true;
            let (key, saved) = (id.to_owned(), episode.clone());
            SessionStore::write(&self.store, move |tx| save_episode(tx, &key, &saved)).await?;
            if self.maintenance_running(id) {
                self.idle.episodes.insert(id.to_owned(), episode);
            } else {
                self.idle.episodes.remove(id);
            }
        }
        self.idle.timers.remove(id);
        Ok(())
    }

    pub(super) fn idle_attempted(&mut self, id: &str) {
        if let Some(episode) = self.idle.episodes.get_mut(id) {
            episode.attempted = true;
        }
    }

    pub(super) async fn arm_idle_compactions(&mut self) -> Result<(), SessionError> {
        self.idle.enabled = self.idle_enabled().await?;
        if !self.idle.enabled {
            self.idle.timers.clear();
            let keep: HashSet<String> = self
                .idle
                .episodes
                .keys()
                .filter(|id| self.maintenance_running(id))
                .cloned()
                .collect();
            self.idle.episodes.retain(|id, _| keep.contains(id));
            return Ok(());
        }
        for row in SessionStore::read(&self.store, idle_candidates).await? {
            if row.attempted
                || self.idle.timers.contains_key(&row.id)
                || !self.idle_row_safe(&row).await?
            {
                continue;
            }
            if self.load(&row.id).await.is_ok() {
                self.track_idle_compaction(&row.id).await?;
            }
            self.release_if_idle(&row.id);
        }
        Ok(())
    }

    fn idle_host_scheduled(&self, harness: HarnessId) -> bool {
        self.idle.enabled && self.idle_host_owned(harness)
    }

    fn idle_host_owned(&self, harness: HarnessId) -> bool {
        self.launcher
            .harness(harness)
            .is_some_and(|harness| harness.idle_compaction_owner() == IdleCompactionOwner::Host)
    }

    async fn idle_row_safe(&self, row: &IdleRow) -> Result<bool, SessionError> {
        let session = &row.value.session;
        Ok(self.idle_host_owned(session.harness)
            && !row.has_draft
            && !row.needs_input
            && self.no_live_fields(&row.id, &row.value, false)
            && !self.unwritten.is_unwritten(&row.id, session.harness)
            && self.idle_purpose_of(&row.id, session).await?)
    }

    pub(super) fn idle_activity(&mut self, id: &str, signal: &HarnessSignal) {
        let Some(state) = self.state.sessions.get(id) else {
            return;
        };
        if maintenance(&state.value) && state.run.is_some() {
            return;
        }
        let native = self
            .runtime
            .get(id)
            .is_some_and(|runtime| runtime.execution.native_activity(signal));
        let background = matches!(signal, HarnessSignal::Event(HarnessEvent::BackgroundUpdated { tasks, .. })
            if *tasks != state.value.session.background_tasks);
        if native
            || background
            || matches!(
                signal,
                HarnessSignal::TurnStarted { .. }
                    | HarnessSignal::BackgroundFinished { .. }
                    | HarnessSignal::Event(
                        HarnessEvent::ToolStarted { .. } | HarnessEvent::ToolUpdated { .. }
                    )
            )
            || (!maintenance(&state.value)
                && matches!(
                    signal,
                    HarnessSignal::Event(HarnessEvent::MessageDelta { .. })
                ))
        {
            self.idle.activity.insert(id.to_owned());
        }
    }

    pub(super) async fn track_idle_compaction(&mut self, id: &str) -> Result<(), SessionError> {
        let Some(state) = self.state.sessions.get(id) else {
            return Ok(());
        };
        let activity = self.idle.activity.contains(id);
        if maintenance(&state.value) && !activity {
            return Ok(());
        }
        let user = if maintenance(&state.value) {
            substantive_anchor(&state.value)
        } else {
            anchor(&state.value)
        };
        let Some(user) = user else {
            self.idle.timers.remove(id);
            return Ok(());
        };
        let Some(at) = settled_at(user) else {
            self.idle.timers.remove(id);
            return Ok(());
        };
        let anchor = user.id.clone();
        let agent_mode = state.value.agent_mode;
        let session = state.value.session.clone();
        let Some(stamp) = self.launcher.idle_compaction_stamp(&session) else {
            return self.invalidate_idle_episode(id).await;
        };
        let mut applied = self.launcher.applied_config(&session).await?;
        applied.grant = self.granted(id);
        applied.disable_builtin_subagents |= self.leaf(id);
        let Some(identity) = Identity::of(&session, applied, stamp, agent_mode) else {
            return Ok(());
        };
        let previous = match self.idle.episodes.get(id) {
            Some(episode) => Some(episode.clone()),
            None => {
                let key = id.to_owned();
                SessionStore::read(&self.store, move |conn| read_episode(conn, &key)).await?
            }
        };
        let mut episode = previous
            .clone()
            .filter(|episode| episode.anchor == anchor)
            .unwrap_or_else(|| Episode {
                anchor,
                activity_at: at,
                identity: identity.clone(),
                quiescent: false,
                attempted: false,
                command_id: String::new(),
            });
        if self.idle.activity.remove(id) {
            episode.activity_at = episode.activity_at.max(self.clock.now_ms());
            episode.attempted = false;
        }
        if episode.identity != identity {
            episode.attempted = true;
        }
        if let Some(runtime) = self.runtime.get(id) {
            episode.quiescent = runtime.execution.quiescent();
        }
        episode.command_id = episode.command_id(id);
        if previous.as_ref() != Some(&episode) {
            let (key, saved) = (id.to_owned(), episode.clone());
            SessionStore::write(&self.store, move |tx| save_episode(tx, &key, &saved)).await?;
        }
        let attempted = episode.attempted;
        self.idle.episodes.insert(id.to_owned(), episode);
        if !self.idle_purpose_safe(id).await? {
            self.idle.timers.remove(id);
            if !self.maintenance_running(id) {
                self.idle.episodes.remove(id);
            }
            return Ok(());
        }
        let harness = session.harness;
        if self.idle_host_scheduled(harness) {
            if !attempted && !self.idle.timers.contains_key(id) && !self.state.closing {
                self.wait_idle_compaction(id);
            }
        } else {
            self.idle.timers.remove(id);
        }
        if !self.idle.timers.contains_key(id) && !self.maintenance_running(id) {
            self.idle.episodes.remove(id);
        }
        Ok(())
    }

    fn wait_idle_compaction(&mut self, id: &str) {
        let Some(episode) = self.idle.episodes.get(id) else {
            return;
        };
        let left = episode
            .activity_at
            .saturating_add(IDLE_MS)
            .saturating_sub(self.clock.now_ms())
            .max(0);
        let delay = Duration::from_millis(left.unsigned_abs()).min(RECHECK);
        let delay = if delay.is_zero() { RECHECK } else { delay };
        let timer = self.next_id();
        self.idle.timers.insert(id.to_owned(), timer);
        after(
            delay,
            self.outbox.clone(),
            CoreMsg::IdleCompactionDue {
                session_id: id.to_owned(),
                timer,
            },
        );
    }

    pub(super) async fn idle_compaction_due(&mut self, id: &str, timer: u64) {
        if self.idle.timers.get(id) != Some(&timer) {
            return;
        }
        self.idle.timers.remove(id);
        let due = self.idle.episodes.get(id).is_some_and(|episode| {
            self.clock.now_ms().saturating_sub(episode.activity_at) >= IDLE_MS
        });
        if !due {
            self.wait_idle_compaction(id);
            return;
        }
        match self.idle_due_check(id).await {
            Ok(DueCheck::Safe) => {}
            Ok(DueCheck::Unsafe) => {
                self.wait_idle_compaction(id);
                return;
            }
            Ok(DueCheck::Gone) => {
                self.idle.episodes.remove(id);
                return;
            }
            Ok(DueCheck::IdentityChanged) => {
                tracing::info!(
                    event = "sessions.idle_compaction",
                    subsystem = "sessions",
                    outcome = "skipped",
                    reason = "identity_changed",
                    session_id = id,
                );
                if let Err(error) = self.invalidate_idle_episode(id).await {
                    tracing::info!(
                        event = "sessions.idle_compaction",
                        subsystem = "sessions",
                        outcome = "skipped",
                        session_id = id,
                        "{error}"
                    );
                }
                return;
            }
            Err(error) => {
                tracing::info!(
                    event = "sessions.idle_compaction",
                    subsystem = "sessions",
                    outcome = "skipped",
                    session_id = id,
                    "{error}"
                );
                self.wait_idle_compaction(id);
                return;
            }
        }
        if self.load(id).await.is_err() {
            self.idle.episodes.remove(id);
            return;
        }
        let result = self.try_idle_compaction(id).await;
        if let Err(error) = result {
            tracing::info!(
                event = "sessions.idle_compaction",
                subsystem = "sessions",
                outcome = "skipped",
                session_id = id,
                "{error}"
            );
        }
        if self.running(id).is_none()
            && self
                .idle
                .episodes
                .get(id)
                .is_some_and(|episode| !episode.attempted)
        {
            self.wait_idle_compaction(id);
        }
        if !self.idle.timers.contains_key(id) && !self.maintenance_running(id) {
            self.idle.episodes.remove(id);
        }
    }

    async fn idle_due_check(&self, id: &str) -> Result<DueCheck, SessionError> {
        let key = id.to_owned();
        let agents = self.agents.clone();
        let read = SessionStore::read(&self.store, move |conn| {
            let row = idle_row_of(conn, &key)?;
            let settled = match &agents {
                Some(agents) => agents.subtree_settled(conn, &key)?,
                None => true,
            };
            Ok(row.map(|row| (row, settled)))
        })
        .await?;
        let Some((row, settled)) = read else {
            return Ok(DueCheck::Gone);
        };
        let Some(episode) = self.idle.episodes.get(id) else {
            return Ok(DueCheck::Gone);
        };
        if !self.idle_identity_of(&row.value, episode).await? {
            return Ok(DueCheck::IdentityChanged);
        }
        let safe = settled
            && !episode.attempted
            && episode.quiescent
            && self.idle_enabled().await?
            && self.idle_row_safe(&row).await?;
        Ok(if safe {
            DueCheck::Safe
        } else {
            DueCheck::Unsafe
        })
    }

    async fn try_idle_compaction(&mut self, id: &str) -> Result<(), SessionError> {
        self.flush(id).await?;
        self.idle_admission_safe(id).await?;
        let episode = self.idle.episodes.get(id).ok_or_else(refused)?;
        let command_id = CommandId(episode.command_id.clone());
        let command = ParsedCommand::Compact(SessionCompactParams {
            app: None,
            session_id: id.to_owned(),
        });
        let owner = self.app_of(id).await?;
        super::boxed(|| self.command(command, CommandContext::system(command_id, owner))).await?;
        if let Some(episode) = self.idle.episodes.get_mut(id) {
            episode.attempted = true;
        }
        Ok(())
    }

    fn idle_state_safe(&self, id: &str, dispatch: bool) -> bool {
        let Some(session) = self
            .state
            .sessions
            .get(id)
            .map(|state| &state.value.session)
        else {
            return false;
        };
        self.no_live_work(id, dispatch)
            && !self.unwritten.is_unwritten(id, session.harness)
            && self
                .launcher
                .harness(session.harness)
                .is_some_and(|harness| harness.idle_compaction_owner() == IdleCompactionOwner::Host)
    }

    pub(super) fn no_live_work(&self, id: &str, dispatch: bool) -> bool {
        let Some(state) = self.state.sessions.get(id) else {
            return false;
        };
        let session = &state.value.session;
        self.no_live_fields(id, &state.value, dispatch)
            && !session
                .blocks
                .iter()
                .any(|block| matches!(&**block, Block::User(user) if user.draft))
            && crate::agents::interactions::pending_interaction(session).is_none()
    }

    fn no_live_fields(&self, id: &str, value: &HostSession, dispatch: bool) -> bool {
        let session = &value.session;
        let running = self
            .state
            .sessions
            .get(id)
            .is_some_and(|state| state.run.is_some());
        let process_safe = self.runtime.get(id).is_none_or(|runtime| {
            (dispatch
                || (runtime.execution.quiescent()
                    && runtime.kickoff.is_none()
                    && runtime.lease.is_none()))
                && !runtime.settle_retry
                && runtime.steers.idle()
                && runtime.process.as_ref().is_none_or(|process| {
                    process.foreign.is_none() && !matches!(process.state, ProcessState::Parking)
                })
        });
        !self.state.closing
            && !self.lifecycle.retiring.contains(id)
            && !value.archived
            && (dispatch || (!running && value.status == SessionStatus::Idle && !session.busy))
            && session.background_tasks.is_empty()
            && session.queued_messages.is_empty()
            && self
                .idle
                .native_inputs
                .get(id)
                .is_none_or(HashMap::is_empty)
            && session.pending_question.is_none()
            && session.usage_limit.is_none()
            && session.provider_retry.is_none()
            && !session.worktree_removed
            && session.handoff.is_none()
            && session.editing_queued_message_id.is_none()
            && session.sending.is_empty()
            && !self.rotation_admission_held(value)
            && !self.rotations.saved.contains_key(id)
            && self.background_news.get(id).is_none_or(Vec::is_empty)
            && process_safe
    }

    async fn idle_enabled(&self) -> Result<bool, SessionError> {
        Ok(self
            .settings
            .values(vec![SettingKey::SessionsIdleCompaction])
            .await?
            .iter()
            .any(|change| matches!(change, SettingChange::SessionsIdleCompaction(true))))
    }

    pub(super) async fn idle_admission_safe(&self, id: &str) -> Result<(), SessionError> {
        let episode = self.idle.episodes.get(id).ok_or_else(refused)?;
        if episode.attempted
            || !episode.quiescent
            || self.clock.now_ms().saturating_sub(episode.activity_at) < IDLE_MS
            || !self.idle_state_safe(id, false)
            || !self.idle_enabled().await?
            || !self.idle_purpose_safe(id).await?
        {
            return Err(refused());
        }
        self.idle_identity_safe(id, episode).await
    }

    async fn idle_purpose_safe(&self, id: &str) -> Result<bool, SessionError> {
        let Some(state) = self.state.sessions.get(id) else {
            return Ok(false);
        };
        self.idle_purpose_of(id, &state.value.session).await
    }

    async fn idle_purpose_of(&self, id: &str, session: &Session) -> Result<bool, SessionError> {
        if !Path::new(&session.cwd).is_dir() {
            return Ok(false);
        }
        let Some(agents) = self
            .agents
            .clone()
            .filter(|_| session.parent_session_id.is_some())
        else {
            return Ok(true);
        };
        let key = id.to_owned();
        SessionStore::read(&self.store, move |conn| {
            Ok(!agents.reported_latest(conn, &key)?)
        })
        .await
    }

    async fn idle_identity_safe(&self, id: &str, episode: &Episode) -> Result<(), SessionError> {
        let value = &self.state.sessions.get(id).ok_or_else(refused)?.value;
        if !self.idle_identity_of(value, episode).await? {
            return Err(refused());
        }
        Ok(())
    }

    async fn idle_identity_of(
        &self,
        value: &HostSession,
        episode: &Episode,
    ) -> Result<bool, SessionError> {
        let session = &value.session;
        let mut applied = self.launcher.applied_config(session).await?;
        applied.grant = self.grants_agents(value);
        applied.disable_builtin_subagents |= is_leaf(value);
        let Some(stamp) = self.launcher.idle_compaction_stamp(session) else {
            return Ok(false);
        };
        Ok(
            Identity::of(session, applied, stamp, value.agent_mode).as_ref()
                == Some(&episode.identity),
        )
    }

    pub(super) async fn idle_dispatch_safe(&self, id: &str) -> Result<(), SessionError> {
        if !self.idle_state_safe(id, true)
            || !self.idle_enabled().await?
            || !self.idle_purpose_safe(id).await?
        {
            return Err(refused());
        }
        let episode = self.idle.episodes.get(id).ok_or_else(refused)?;
        self.idle_identity_safe(id, episode).await?;
        let (key, agents) = (id.to_owned(), self.agents.clone());
        SessionStore::read(&self.store, move |conn| {
            if let Some(agents) = agents
                && !agents.subtree_settled(conn, &key)?
            {
                return Err(refused());
            }
            Ok(())
        })
        .await
    }
}

pub(super) async fn forward_setting(
    mut changes: broadcast::Receiver<SettingKey>,
    core: mpsc::Sender<CoreMsg>,
) {
    loop {
        let changed = tokio::select! {
            () = core.closed() => return,
            received = changes.recv() => match received {
                Ok(key) => key == SettingKey::SessionsIdleCompaction,
                Err(RecvError::Lagged(_)) => true,
                Err(RecvError::Closed) => return,
            },
        };
        if changed && core.send(CoreMsg::IdleCompactionSetting).await.is_err() {
            return;
        }
    }
}
