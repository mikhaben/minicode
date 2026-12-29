mod checkouts;

use std::collections::BTreeMap;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::agent::{WatchRelation, WatchedRemote, WatchedSession};
use minicode_protocol::remote_agents::{RemoteAgentLink, RemoteChildState};
use minicode_protocol::sessions::{AgentMessage, RuntimeMode};
use minicode_protocol::{AppId, HarnessId};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

pub use checkouts::{CheckoutRecord, has_unreturned_checkout_for_sessions};

pub trait RemoteOutcomeWriter: Send + Sync {
    fn enqueue_remote_outcome(
        &self,
        tx: &Transaction<'_>,
        delivery_id: &str,
        parent_id: &str,
        child_id: &str,
        turn_id: &str,
        message: &AgentMessage,
    ) -> rusqlite::Result<bool>;
}

#[derive(Debug, Clone)]
pub struct LinkRecord {
    pub child_id: String,
    pub app: AppId,
    pub parent_session_id: String,
    pub origin_env: String,
    pub remote_env: String,
    pub machine_name: String,
    pub remote_session_id: Option<String>,
    pub project_id: String,
    pub checkout_root: String,
    pub repo_common_dir: String,
    pub workspace_key: String,
    pub repository_key: Option<String>,
    pub title: String,
    pub prompt: String,
    pub harness: HarnessId,
    pub model: String,
    pub model_settings: BTreeMap<String, String>,
    pub runtime_mode: RuntimeMode,
    pub start_commit: String,
    pub dirty_start: bool,
    pub bundle_path: Option<String>,
    pub bundle_bytes: Option<u64>,
    pub bundle_sha256: Option<String>,
    pub current_turn: Option<String>,
    pub last_observed_turn: Option<String>,
    pub last_returned_commit: Option<String>,
    pub return_branch: Option<String>,
    pub return_branch_tip: Option<String>,
    pub pending_branch_name: Option<String>,
    pub state: RemoteChildState,
    pub offline: bool,
    pub kept_on_remote: bool,
    pub machine_removed: bool,
    pub last_error: Option<String>,
    pub last_seen_at: Option<i64>,
    pub archive_force: bool,
    pub archive_caller_is_user: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

impl LinkRecord {
    pub fn to_wire(&self) -> RemoteAgentLink {
        RemoteAgentLink {
            child_id: self.child_id.clone(),
            app: self.app,
            parent_session_id: self.parent_session_id.clone(),
            origin_env: self.origin_env.clone(),
            remote_env: self.remote_env.clone(),
            machine_name: self.machine_name.clone(),
            remote_session_id: self.remote_session_id.clone(),
            title: self.title.clone(),
            harness: self.harness,
            model: self.model.clone(),
            start_commit: self.start_commit.clone(),
            dirty_start: self.dirty_start,
            last_observed_turn: self.last_observed_turn.clone(),
            last_returned_commit: self.last_returned_commit.clone(),
            return_branch: self.return_branch.clone(),
            state: self.state,
            offline: self.offline,
            kept_on_remote: self.kept_on_remote,
            last_error: self.last_error.clone(),
            last_seen_at: self.last_seen_at,
            created_at: self.created_at,
            updated_at: self.updated_at,
        }
    }

    pub fn is_working(&self) -> bool {
        matches!(
            self.state,
            RemoteChildState::Preparing
                | RemoteChildState::Running
                | RemoteChildState::WaitingForUser
                | RemoteChildState::Archiving
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutboxKind {
    Send,
    Stop,
}

impl OutboxKind {
    pub fn as_str(self) -> &'static str {
        match self {
            OutboxKind::Send => "send",
            OutboxKind::Stop => "stop",
        }
    }

    fn parse(raw: &str) -> OutboxKind {
        match raw {
            "stop" => OutboxKind::Stop,
            _ => OutboxKind::Send,
        }
    }
}

#[derive(Debug, Clone)]
pub struct OutboxItem {
    pub seq: i64,
    pub child_id: String,
    pub kind: OutboxKind,
    pub command_id: String,
    pub payload: Option<String>,
    pub steer: bool,
    pub target_turn: Option<String>,
    pub state: String,
    pub created_at: i64,
}

pub fn state_str(state: RemoteChildState) -> &'static str {
    match state {
        RemoteChildState::Preparing => "preparing",
        RemoteChildState::Running => "running",
        RemoteChildState::Idle => "idle",
        RemoteChildState::Offline => "offline",
        RemoteChildState::WaitingForUser => "waiting_for_user",
        RemoteChildState::Stopped => "stopped",
        RemoteChildState::Failed => "failed",
        RemoteChildState::Archiving => "archiving",
        RemoteChildState::Archived => "archived",
        RemoteChildState::Unknown => "unknown",
    }
}

pub fn parse_state(raw: &str) -> RemoteChildState {
    match raw {
        "preparing" => RemoteChildState::Preparing,
        "running" => RemoteChildState::Running,
        "idle" => RemoteChildState::Idle,
        "offline" => RemoteChildState::Offline,
        "waiting_for_user" => RemoteChildState::WaitingForUser,
        "stopped" => RemoteChildState::Stopped,
        "failed" => RemoteChildState::Failed,
        "archiving" => RemoteChildState::Archiving,
        "archived" => RemoteChildState::Archived,
        _ => RemoteChildState::Unknown,
    }
}

#[derive(Clone)]
pub struct RemoteAgentsStore {
    pub(super) store: Store,
}

impl RemoteAgentsStore {
    pub fn new(store: Store) -> RemoteAgentsStore {
        RemoteAgentsStore { store }
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub async fn insert_link(&self, link: LinkRecord) -> Result<(), BackendError> {
        let settings_json =
            serde_json::to_string(&link.model_settings).unwrap_or_else(|_| "{}".to_owned());
        let runtime_mode = serde_json::to_value(link.runtime_mode)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| "full-access".to_owned());
        self.store
            .write(move |tx| {
                tx.execute(
                    "INSERT INTO remote_agent_links (
                        child_id, app, parent_session_id, origin_env, remote_env, machine_name,
                        remote_session_id, project_id, checkout_root, repo_common_dir,
                        workspace_key, repository_key, title, prompt, harness, model,
                        model_settings_json, runtime_mode, start_commit, dirty_start,
                        bundle_path, bundle_bytes, bundle_sha256, current_turn,
                        last_observed_turn, last_returned_commit, return_branch,
                        return_branch_tip, pending_branch_name, state, offline,
                        kept_on_remote, machine_removed, last_error,
                        last_seen_at, archive_force, archive_caller_is_user, created_at, updated_at
                    ) VALUES (
                        ?1, ?2, ?3, ?4, ?5, ?6,
                        ?7, ?8, ?9, ?10,
                        ?11, ?12, ?13, ?14, ?15, ?16,
                        ?17, ?18, ?19, ?20,
                        ?21, ?22, ?23, ?24,
                        ?25, ?26, ?27,
                        ?28, ?29, ?30, ?31,
                        ?32, ?33, ?34,
                        ?35, ?36, ?37, ?38, ?39
                    )",
                    params![
                        link.child_id,
                        link.app.as_str(),
                        link.parent_session_id,
                        link.origin_env,
                        link.remote_env,
                        link.machine_name,
                        link.remote_session_id,
                        link.project_id,
                        link.checkout_root,
                        link.repo_common_dir,
                        link.workspace_key,
                        link.repository_key,
                        link.title,
                        link.prompt,
                        link.harness.as_str(),
                        link.model,
                        settings_json,
                        runtime_mode,
                        link.start_commit,
                        i64::from(link.dirty_start),
                        link.bundle_path,
                        link.bundle_bytes.map(|b| b as i64),
                        link.bundle_sha256,
                        link.current_turn,
                        link.last_observed_turn,
                        link.last_returned_commit,
                        link.return_branch,
                        link.return_branch_tip,
                        link.pending_branch_name,
                        state_str(link.state),
                        i64::from(link.offline),
                        i64::from(link.kept_on_remote),
                        i64::from(link.machine_removed),
                        link.last_error,
                        link.last_seen_at,
                        i64::from(link.archive_force),
                        i64::from(link.archive_caller_is_user),
                        link.created_at,
                        link.updated_at,
                    ],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn get_link(&self, child_id: &str) -> Result<Option<LinkRecord>, BackendError> {
        let id = child_id.to_owned();
        self.store
            .read(move |conn| {
                conn.prepare_cached(&format!("{LINK_SELECT} WHERE child_id = ?1"))?
                    .query_row([id], decode_link)
                    .optional()
            })
            .await
            .map_err(store_err)
    }

    pub async fn list_links(
        &self,
        app: AppId,
        parent_session_id: Option<&str>,
        include_archived: bool,
    ) -> Result<Vec<LinkRecord>, BackendError> {
        let parent = parent_session_id.map(str::to_owned);
        self.store
            .read(move |conn| {
                let mut rows = Vec::new();
                let sql = format!(
                    "{LINK_SELECT} WHERE app = ?1 \
                     AND (?2 IS NULL OR parent_session_id = ?2) \
                     AND (?3 = 1 OR state != 'archived' OR kept_on_remote = 1) \
                     ORDER BY updated_at DESC, child_id ASC"
                );
                let mut stmt = conn.prepare_cached(&sql)?;
                let mut iter =
                    stmt.query(params![app.as_str(), parent, i64::from(include_archived)])?;
                while let Some(row) = iter.next()? {
                    rows.push(decode_link(row)?);
                }
                Ok(rows)
            })
            .await
            .map_err(store_err)
    }

    pub async fn list_active_links(&self) -> Result<Vec<LinkRecord>, BackendError> {
        self.store
            .read(move |conn| {
                let mut rows = Vec::new();
                let sql =
                    format!("{LINK_SELECT} WHERE state != 'archived' ORDER BY created_at ASC");
                let mut stmt = conn.prepare_cached(&sql)?;
                let mut iter = stmt.query([])?;
                while let Some(row) = iter.next()? {
                    rows.push(decode_link(row)?);
                }
                Ok(rows)
            })
            .await
            .map_err(store_err)
    }

    pub async fn has_active_children_for_parent(
        &self,
        parent_id: &str,
    ) -> Result<bool, BackendError> {
        let pid = parent_id.to_owned();
        self.store
            .read(move |conn| {
                conn.prepare_cached(
                    "SELECT 1 FROM remote_agent_links
                     WHERE parent_session_id = ?1 AND state != 'archived' LIMIT 1",
                )?
                .exists([pid])
            })
            .await
            .map_err(store_err)
    }

    pub async fn set_bundle_info(
        &self,
        child_id: &str,
        path: Option<String>,
        bytes: Option<u64>,
        sha256: Option<String>,
        now: i64,
    ) -> Result<(), BackendError> {
        let id = child_id.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_links
                     SET bundle_path = ?2, bundle_bytes = ?3, bundle_sha256 = ?4, updated_at = ?5
                     WHERE child_id = ?1",
                    params![id, path, bytes.map(|b| b as i64), sha256, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn set_remote_started(
        &self,
        child_id: &str,
        remote_session_id: &str,
        now: i64,
    ) -> Result<(), BackendError> {
        let id = child_id.to_owned();
        let sid = remote_session_id.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_links
                     SET remote_session_id = ?2,
                         state = CASE WHEN state = 'preparing' THEN 'running' ELSE state END,
                         offline = 0,
                         last_seen_at = ?3,
                         updated_at = ?3
                     WHERE child_id = ?1 AND state != 'archived'",
                    params![id, sid, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn update_link_state(
        &self,
        child_id: &str,
        state: RemoteChildState,
        last_seen_at: Option<i64>,
        last_error: Option<String>,
        now: i64,
    ) -> Result<(), BackendError> {
        let id = child_id.to_owned();
        let state_val = state_str(state);
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_links
                     SET state = ?2,
                         last_seen_at = COALESCE(?3, last_seen_at),
                         last_error = COALESCE(?4, last_error),
                         updated_at = ?5
                     WHERE child_id = ?1
                       AND state != 'archived'
                       AND (state != 'archiving' OR ?2 = 'archived')",
                    params![id, state_val, last_seen_at, last_error, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn set_offline(
        &self,
        child_id: &str,
        offline: bool,
        now: i64,
    ) -> Result<(), BackendError> {
        let id = child_id.to_owned();
        let seen = (!offline).then_some(now);
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_links
                     SET offline = ?2,
                         last_seen_at = COALESCE(?3, last_seen_at),
                         updated_at = ?4
                     WHERE child_id = ?1 AND state != 'archived'",
                    params![id, i64::from(offline), seen, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn set_current_turn(
        &self,
        child_id: &str,
        current_turn: Option<&str>,
        now: i64,
    ) -> Result<(), BackendError> {
        let id = child_id.to_owned();
        let turn = current_turn.map(str::to_owned);
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_links
                     SET current_turn = ?2, updated_at = ?3
                     WHERE child_id = ?1 AND state != 'archived'",
                    params![id, turn, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn set_last_error(
        &self,
        child_id: &str,
        error: Option<String>,
        now: i64,
    ) -> Result<(), BackendError> {
        let id = child_id.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_links
                     SET last_error = ?2, updated_at = ?3
                     WHERE child_id = ?1",
                    params![id, error, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn mark_archived(
        &self,
        child_id: &str,
        kept_on_remote: bool,
        last_error: Option<String>,
        now: i64,
    ) -> Result<(), BackendError> {
        let id = child_id.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_links
                     SET state = 'archived',
                         current_turn = NULL,
                         kept_on_remote = ?2,
                         last_error = ?3,
                         last_seen_at = ?4,
                         updated_at = ?4
                     WHERE child_id = ?1",
                    params![id, i64::from(kept_on_remote), last_error, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn mark_machine_removed(
        &self,
        child_id: &str,
        reason: String,
        now: i64,
    ) -> Result<(), BackendError> {
        let id = child_id.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_links
                     SET state = CASE WHEN state IN ('archiving', 'archived') THEN state ELSE 'failed' END,
                         current_turn = NULL,
                         offline = 1,
                         machine_removed = 1,
                         last_error = ?2,
                         updated_at = ?3
                     WHERE child_id = ?1",
                    params![id, reason, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn request_forced_discard(
        &self,
        child_id: &str,
        now: i64,
    ) -> Result<(), BackendError> {
        let cid = child_id.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_outbox
                     SET state = 'cancelled', updated_at = ?2
                     WHERE child_id = ?1 AND kind = 'send' AND state = 'pending'",
                    params![cid, now],
                )?;
                tx.execute(
                    "UPDATE remote_agent_links
                     SET state = 'archiving',
                         archive_force = 1,
                         archive_caller_is_user = 1,
                         updated_at = ?2
                     WHERE child_id = ?1",
                    params![cid, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn set_pending_branch(
        &self,
        child_id: &str,
        branch: Option<String>,
        now: i64,
    ) -> Result<(), BackendError> {
        let id = child_id.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_links
                     SET pending_branch_name = ?2, updated_at = ?3
                     WHERE child_id = ?1",
                    params![id, branch, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn enqueue_child_message_with_writer(
        &self,
        writer: std::sync::Arc<dyn RemoteOutcomeWriter>,
        delivery_id: String,
        parent_id: String,
        child_id: String,
        anchor_id: String,
        message: AgentMessage,
    ) -> Result<bool, BackendError> {
        self.store
            .write(move |tx| {
                writer.enqueue_remote_outcome(
                    tx,
                    &delivery_id,
                    &parent_id,
                    &child_id,
                    &anchor_id,
                    &message,
                )
            })
            .await
            .map_err(store_err)
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "atomic turn-outcome commit updates link metadata and enqueues parent delivery"
    )]
    pub async fn record_turn_outcome_with_writer(
        &self,
        writer: std::sync::Arc<dyn RemoteOutcomeWriter>,
        child_id: String,
        parent_id: String,
        turn_id: String,
        next_state: RemoteChildState,
        returned_commit: Option<String>,
        return_branch: Option<String>,
        return_branch_tip: Option<String>,
        last_error: Option<String>,
        message: AgentMessage,
        now: i64,
    ) -> Result<bool, BackendError> {
        let delivery_id = format!("remote:{child_id}:{turn_id}");
        self.store
            .write(move |tx| {
                let inserted = writer.enqueue_remote_outcome(
                    tx,
                    &delivery_id,
                    &parent_id,
                    &child_id,
                    &turn_id,
                    &message,
                )?;
                tx.execute(
                    "UPDATE remote_agent_links
                     SET current_turn = NULL,
                         last_observed_turn = ?2,
                         last_returned_commit = COALESCE(?3, last_returned_commit),
                         return_branch = COALESCE(?4, return_branch),
                         return_branch_tip = COALESCE(?5, return_branch_tip),
                         pending_branch_name = NULL,
                         state = CASE WHEN state IN ('archiving', 'archived') THEN state ELSE ?6 END,
                         offline = 0,
                         last_error = ?7,
                         last_seen_at = ?8,
                         updated_at = ?8
                     WHERE child_id = ?1",
                    params![
                        child_id,
                        turn_id,
                        returned_commit,
                        return_branch,
                        return_branch_tip,
                        state_str(next_state),
                        last_error,
                        now,
                    ],
                )?;
                Ok(inserted)
            })
            .await
            .map_err(store_err)
    }

    pub async fn enqueue_send(
        &self,
        child_id: &str,
        command_id: &str,
        prompt: &str,
        steer: bool,
        now: i64,
    ) -> Result<(), BackendError> {
        let cid = child_id.to_owned();
        let cmd = command_id.to_owned();
        let text = prompt.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "INSERT OR IGNORE INTO remote_agent_outbox (
                        child_id, kind, command_id, payload, steer, target_turn, state, created_at, updated_at
                    ) VALUES (?1, 'send', ?2, ?3, ?4, NULL, 'pending', ?5, ?5)",
                    params![cid, cmd, text, i64::from(steer), now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn enqueue_stop(
        &self,
        child_id: &str,
        command_id: &str,
        target_turn: Option<String>,
        now: i64,
    ) -> Result<(), BackendError> {
        let cid = child_id.to_owned();
        let cmd = command_id.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_outbox
                     SET state = 'cancelled', updated_at = ?2
                     WHERE child_id = ?1 AND kind = 'send' AND state = 'pending'",
                    params![cid, now],
                )?;
                tx.execute(
                    "INSERT OR IGNORE INTO remote_agent_outbox (
                        child_id, kind, command_id, payload, steer, target_turn, state, created_at, updated_at
                    ) VALUES (?1, 'stop', ?2, NULL, 0, ?3, 'pending', ?4, ?4)",
                    params![cid, cmd, target_turn, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn pending_outbox(&self, child_id: &str) -> Result<Vec<OutboxItem>, BackendError> {
        let cid = child_id.to_owned();
        self.store
            .read(move |conn| {
                let mut stmt = conn.prepare_cached(
                    "SELECT seq, child_id, kind, command_id, payload, steer, target_turn, state, created_at
                     FROM remote_agent_outbox
                     WHERE child_id = ?1 AND state = 'pending'
                     ORDER BY seq ASC",
                )?;
                let mut out = Vec::new();
                let mut iter = stmt.query([cid])?;
                while let Some(row) = iter.next()? {
                    out.push(OutboxItem {
                        seq: row.get(0)?,
                        child_id: row.get(1)?,
                        kind: OutboxKind::parse(&row.get::<_, String>(2)?),
                        command_id: row.get(3)?,
                        payload: row.get(4)?,
                        steer: row.get::<_, i64>(5)? != 0,
                        target_turn: row.get(6)?,
                        state: row.get(7)?,
                        created_at: row.get(8)?,
                    });
                }
                Ok(out)
            })
            .await
            .map_err(store_err)
    }

    pub async fn mark_outbox_state(
        &self,
        seq: i64,
        state: &'static str,
        now: i64,
    ) -> Result<(), BackendError> {
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_outbox SET state = ?2, updated_at = ?3 WHERE seq = ?1",
                    params![seq, state, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn request_archive(
        &self,
        child_id: &str,
        force: bool,
        caller_is_user: bool,
        now: i64,
    ) -> Result<(), BackendError> {
        let cid = child_id.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_outbox
                     SET state = 'cancelled', updated_at = ?2
                     WHERE child_id = ?1 AND kind = 'send' AND state = 'pending'",
                    params![cid, now],
                )?;
                tx.execute(
                    "UPDATE remote_agent_links
                     SET state = CASE WHEN state = 'archived' THEN 'archived' ELSE 'archiving' END,
                         archive_force = MAX(archive_force, ?2),
                         archive_caller_is_user = MAX(archive_caller_is_user, ?3),
                         updated_at = ?4
                     WHERE child_id = ?1",
                    params![cid, i64::from(force), i64::from(caller_is_user), now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }
}

pub fn has_link_conn(
    conn: &Connection,
    watcher_id: &str,
    child_id: &str,
) -> rusqlite::Result<bool> {
    conn.prepare_cached(
        "SELECT 1 FROM remote_agent_links WHERE parent_session_id = ?1 AND child_id = ?2 LIMIT 1",
    )?
    .exists(params![watcher_id, child_id])
}

pub fn has_working_child_conn(conn: &Connection, parent_id: &str) -> rusqlite::Result<bool> {
    conn.prepare_cached(
        "SELECT 1 FROM remote_agent_links
         WHERE parent_session_id = ?1
           AND state IN ('preparing', 'running', 'waiting_for_user', 'archiving')
         LIMIT 1",
    )?
    .exists([parent_id])
}

pub fn live_child_count_conn(conn: &Connection, parent_id: &str) -> rusqlite::Result<usize> {
    let count: i64 = conn
        .prepare_cached(
            "SELECT COUNT(*) FROM remote_agent_links
             WHERE parent_session_id = ?1
               AND state IN ('preparing', 'running', 'waiting_for_user', 'archiving')",
        )?
        .query_row([parent_id], |row| row.get(0))?;
    Ok(usize::try_from(count).unwrap_or(0))
}

pub fn watching_for_conn(
    conn: &Connection,
    parent_id: &str,
) -> rusqlite::Result<Vec<WatchedSession>> {
    let mut stmt = conn.prepare_cached(
        "SELECT child_id, remote_env, machine_name, remote_session_id, title, harness, model,
                state, offline, last_seen_at
         FROM remote_agent_links
         WHERE parent_session_id = ?1 AND state != 'archived'
         ORDER BY created_at ASC, child_id ASC",
    )?;
    let mut out = Vec::new();
    let mut rows = stmt.query([parent_id])?;
    while let Some(row) = rows.next()? {
        let child_id: String = row.get(0)?;
        let harness_str: String = row.get(5)?;
        out.push(WatchedSession {
            session_id: child_id,
            relation: WatchRelation::Child,
            reports: true,
            row: None,
            tombstone: None,
            remote: Some(WatchedRemote {
                environment_id: row.get(1)?,
                machine_name: row.get(2)?,
                remote_session_id: row.get(3)?,
                title: row.get(4)?,
                harness: harness_str.parse().ok(),
                model: Some(row.get(6)?),
                state: row.get(7)?,
                offline: row.get::<_, i64>(8)? != 0,
                last_seen_at: row.get(9)?,
            }),
        });
    }
    Ok(out)
}

pub fn mark_children_archiving_for_parents(
    tx: &Transaction<'_>,
    parent_ids: &[String],
    now: i64,
) -> rusqlite::Result<usize> {
    let mut changed = 0_usize;
    for parent_id in parent_ids {
        tx.execute(
            "UPDATE remote_agent_outbox
             SET state = 'cancelled', updated_at = ?2
             WHERE kind = 'send' AND state = 'pending'
               AND child_id IN (SELECT child_id FROM remote_agent_links WHERE parent_session_id = ?1)",
            params![parent_id, now],
        )?;
        changed += tx.execute(
            "UPDATE remote_agent_links
             SET state = 'archiving', updated_at = ?2
             WHERE parent_session_id = ?1 AND state != 'archived' AND state != 'archiving'",
            params![parent_id, now],
        )?;
    }
    Ok(changed)
}

const LINK_SELECT: &str = "SELECT
    child_id, app, parent_session_id, origin_env, remote_env, machine_name,
    remote_session_id, project_id, checkout_root, repo_common_dir, workspace_key, repository_key,
    title, prompt, harness, model, model_settings_json, runtime_mode,
    start_commit, dirty_start, bundle_path, bundle_bytes, bundle_sha256,
    current_turn, last_observed_turn, last_returned_commit, return_branch, return_branch_tip,
    pending_branch_name, state, offline, kept_on_remote, machine_removed, last_error, last_seen_at,
    archive_force, archive_caller_is_user, created_at, updated_at
    FROM remote_agent_links";

fn decode_link(row: &Row<'_>) -> rusqlite::Result<LinkRecord> {
    let app_str: String = row.get(1)?;
    let harness_str: String = row.get(14)?;
    let settings_str: String = row.get(16)?;
    let mode_str: String = row.get(17)?;
    let state_raw: String = row.get(29)?;
    let app = if app_str == AppId::MINIBOT.as_str() {
        AppId::MINIBOT
    } else {
        AppId::MINICODE
    };
    let harness = harness_str.parse().unwrap_or(HarnessId::Claude);
    let model_settings = serde_json::from_str(&settings_str).unwrap_or_default();
    let runtime_mode = serde_json::from_value(serde_json::Value::String(mode_str))
        .unwrap_or(RuntimeMode::FullAccess);
    Ok(LinkRecord {
        child_id: row.get(0)?,
        app,
        parent_session_id: row.get(2)?,
        origin_env: row.get(3)?,
        remote_env: row.get(4)?,
        machine_name: row.get(5)?,
        remote_session_id: row.get(6)?,
        project_id: row.get(7)?,
        checkout_root: row.get(8)?,
        repo_common_dir: row.get(9)?,
        workspace_key: row.get(10)?,
        repository_key: row.get(11)?,
        title: row.get(12)?,
        prompt: row.get(13)?,
        harness,
        model: row.get(15)?,
        model_settings,
        runtime_mode,
        start_commit: row.get(18)?,
        dirty_start: row.get::<_, i64>(19)? != 0,
        bundle_path: row.get(20)?,
        bundle_bytes: row.get::<_, Option<i64>>(21)?.map(|b| b.max(0) as u64),
        bundle_sha256: row.get(22)?,
        current_turn: row.get(23)?,
        last_observed_turn: row.get(24)?,
        last_returned_commit: row.get(25)?,
        return_branch: row.get(26)?,
        return_branch_tip: row.get(27)?,
        pending_branch_name: row.get(28)?,
        state: parse_state(&state_raw),
        offline: row.get::<_, i64>(30)? != 0,
        kept_on_remote: row.get::<_, i64>(31)? != 0,
        machine_removed: row.get::<_, i64>(32)? != 0,
        last_error: row.get(33)?,
        last_seen_at: row.get(34)?,
        archive_force: row.get::<_, i64>(35)? != 0,
        archive_caller_is_user: row.get::<_, i64>(36)? != 0,
        created_at: row.get(37)?,
        updated_at: row.get(38)?,
    })
}

pub(super) fn store_err(error: StoreError) -> BackendError {
    BackendError::new(
        ErrorCode::Internal,
        format!("remote-agents store error: {error}"),
    )
}
