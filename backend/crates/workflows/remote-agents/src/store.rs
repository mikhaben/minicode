use std::collections::BTreeMap;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::agent::{WatchRelation, WatchedRemote, WatchedSession};
use minicode_protocol::remote_agents::{RemoteAgentLink, RemoteChildState};
use minicode_protocol::sessions::{AgentMessage, RuntimeMode};
use minicode_protocol::{AppId, HarnessId};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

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
    pub last_observed_turn: Option<String>,
    pub last_returned_commit: Option<String>,
    pub return_branch: Option<String>,
    pub return_branch_tip: Option<String>,
    pub pending_branch_name: Option<String>,
    pub state: RemoteChildState,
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
                | RemoteChildState::Offline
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

#[derive(Debug, Clone)]
pub struct CheckoutRecord {
    pub workspace_key: String,
    pub slot: u32,
    pub worktree_path: String,
    pub branch_name: String,
    pub child_id: Option<String>,
    pub app: Option<AppId>,
    pub session_id: Option<String>,
    pub start_commit: Option<String>,
    pub last_turn_id: Option<String>,
    pub last_snapshot_commit: Option<String>,
    pub last_returned_commit: Option<String>,
    pub archived: bool,
    pub released: bool,
    pub updated_at: i64,
}

impl CheckoutRecord {
    pub fn has_unreturned_work(&self) -> bool {
        if self.released || self.child_id.is_none() {
            return false;
        }
        match (&self.last_snapshot_commit, &self.last_returned_commit) {
            (Some(snap), Some(returned)) => snap != returned,
            (Some(_), None) => true,
            (None, _) => !self.archived,
        }
    }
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
    store: Store,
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
                        remote_session_id, project_id, checkout_root, workspace_key, repository_key,
                        title, prompt, harness, model, model_settings_json, runtime_mode,
                        start_commit, dirty_start, bundle_path, bundle_bytes, bundle_sha256,
                        last_observed_turn, last_returned_commit, return_branch, return_branch_tip,
                        pending_branch_name, state, last_error, last_seen_at, archive_force,
                        archive_caller_is_user, created_at, updated_at
                    ) VALUES (
                        ?1, ?2, ?3, ?4, ?5, ?6,
                        ?7, ?8, ?9, ?10, ?11,
                        ?12, ?13, ?14, ?15, ?16, ?17,
                        ?18, ?19, ?20, ?21, ?22,
                        ?23, ?24, ?25, ?26,
                        ?27, ?28, ?29, ?30, ?31,
                        ?32, ?33, ?34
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
                        link.last_observed_turn,
                        link.last_returned_commit,
                        link.return_branch,
                        link.return_branch_tip,
                        link.pending_branch_name,
                        state_str(link.state),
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
                     AND (?3 = 1 OR state != 'archived') \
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
                         last_seen_at = ?3,
                         updated_at = ?3
                     WHERE child_id = ?1",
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
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_links
                     SET state = ?2,
                         last_seen_at = COALESCE(?3, last_seen_at),
                         last_error = COALESCE(?4, last_error),
                         updated_at = ?5
                     WHERE child_id = ?1",
                    params![id, state_str(state), last_seen_at, last_error, now],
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
                     SET last_observed_turn = ?2,
                         last_returned_commit = COALESCE(?3, last_returned_commit),
                         return_branch = COALESCE(?4, return_branch),
                         return_branch_tip = COALESCE(?5, return_branch_tip),
                         pending_branch_name = NULL,
                         state = CASE WHEN state = 'archiving' THEN 'archiving' ELSE ?6 END,
                         last_seen_at = ?7,
                         updated_at = ?7
                     WHERE child_id = ?1",
                    params![
                        child_id,
                        turn_id,
                        returned_commit,
                        return_branch,
                        return_branch_tip,
                        state_str(next_state),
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

    pub async fn list_checkouts(
        &self,
        workspace_key: &str,
    ) -> Result<Vec<CheckoutRecord>, BackendError> {
        let key = workspace_key.to_owned();
        self.store
            .read(move |conn| {
                let mut stmt = conn.prepare_cached(&format!(
                    "{CHECKOUT_SELECT} WHERE workspace_key = ?1 ORDER BY slot ASC"
                ))?;
                let mut rows = Vec::new();
                let mut iter = stmt.query([key])?;
                while let Some(row) = iter.next()? {
                    rows.push(decode_checkout(row)?);
                }
                Ok(rows)
            })
            .await
            .map_err(store_err)
    }

    pub async fn list_all_checkouts(&self) -> Result<Vec<CheckoutRecord>, BackendError> {
        self.store
            .read(move |conn| {
                let mut stmt = conn.prepare_cached(&format!(
                    "{CHECKOUT_SELECT} ORDER BY workspace_key ASC, slot ASC"
                ))?;
                let mut rows = Vec::new();
                let mut iter = stmt.query([])?;
                while let Some(row) = iter.next()? {
                    rows.push(decode_checkout(row)?);
                }
                Ok(rows)
            })
            .await
            .map_err(store_err)
    }

    pub async fn checkout_by_child(
        &self,
        child_id: &str,
    ) -> Result<Option<CheckoutRecord>, BackendError> {
        let cid = child_id.to_owned();
        self.store
            .read(move |conn| {
                conn.prepare_cached(&format!("{CHECKOUT_SELECT} WHERE child_id = ?1"))?
                    .query_row([cid], decode_checkout)
                    .optional()
            })
            .await
            .map_err(store_err)
    }

    pub async fn upsert_checkout(&self, rec: CheckoutRecord) -> Result<(), BackendError> {
        self.store
            .write(move |tx| {
                tx.execute(
                    "INSERT INTO remote_agent_checkouts (
                        workspace_key, slot, worktree_path, branch_name, child_id, app, session_id,
                        start_commit, last_turn_id, last_snapshot_commit, last_returned_commit,
                        archived, released, updated_at
                    ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
                    ON CONFLICT(workspace_key, slot) DO UPDATE SET
                        worktree_path = excluded.worktree_path,
                        branch_name = excluded.branch_name,
                        child_id = excluded.child_id,
                        app = excluded.app,
                        session_id = excluded.session_id,
                        start_commit = excluded.start_commit,
                        last_turn_id = excluded.last_turn_id,
                        last_snapshot_commit = excluded.last_snapshot_commit,
                        last_returned_commit = excluded.last_returned_commit,
                        archived = excluded.archived,
                        released = excluded.released,
                        updated_at = excluded.updated_at",
                    params![
                        rec.workspace_key,
                        rec.slot,
                        rec.worktree_path,
                        rec.branch_name,
                        rec.child_id,
                        rec.app.map(|a| a.as_str()),
                        rec.session_id,
                        rec.start_commit,
                        rec.last_turn_id,
                        rec.last_snapshot_commit,
                        rec.last_returned_commit,
                        i64::from(rec.archived),
                        i64::from(rec.released),
                        rec.updated_at,
                    ],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn record_checkout_snapshot(
        &self,
        child_id: &str,
        turn_id: &str,
        commit: &str,
        now: i64,
    ) -> Result<(), BackendError> {
        let cid = child_id.to_owned();
        let tid = turn_id.to_owned();
        let sha = commit.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_checkouts
                     SET last_turn_id = ?2, last_snapshot_commit = ?3, updated_at = ?4
                     WHERE child_id = ?1",
                    params![cid, tid, sha, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn mark_checkout_returned(
        &self,
        child_id: &str,
        commit: &str,
        now: i64,
    ) -> Result<(), BackendError> {
        let cid = child_id.to_owned();
        let sha = commit.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_checkouts
                     SET last_returned_commit = ?2, updated_at = ?3
                     WHERE child_id = ?1",
                    params![cid, sha, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn mark_checkout_archived(
        &self,
        child_id: &str,
        released: bool,
        now: i64,
    ) -> Result<(), BackendError> {
        let cid = child_id.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_checkouts
                     SET archived = 1, released = MAX(released, ?2), updated_at = ?3
                     WHERE child_id = ?1",
                    params![cid, i64::from(released), now],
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
           AND state IN ('preparing', 'running', 'offline', 'waiting_for_user', 'archiving')
         LIMIT 1",
    )?
    .exists([parent_id])
}

pub fn live_child_count_conn(conn: &Connection, parent_id: &str) -> rusqlite::Result<usize> {
    let count: i64 = conn
        .prepare_cached(
            "SELECT COUNT(*) FROM remote_agent_links
             WHERE parent_session_id = ?1 AND state != 'archived'",
        )?
        .query_row([parent_id], |row| row.get(0))?;
    Ok(usize::try_from(count).unwrap_or(0))
}

pub fn watching_for_conn(
    conn: &Connection,
    parent_id: &str,
) -> rusqlite::Result<Vec<WatchedSession>> {
    let mut stmt = conn.prepare_cached(
        "SELECT child_id, remote_env, machine_name, remote_session_id, title, harness, model, state, last_seen_at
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
                last_seen_at: row.get(8)?,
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

pub fn has_unreturned_checkout_for_sessions(
    conn: &Connection,
    session_ids: &[String],
) -> rusqlite::Result<bool> {
    let mut stmt = conn.prepare_cached(
        "SELECT 1 FROM remote_agent_checkouts
         WHERE session_id = ?1 AND released = 0 AND child_id IS NOT NULL
           AND (
               (last_snapshot_commit IS NOT NULL AND (last_returned_commit IS NULL OR last_snapshot_commit != last_returned_commit))
               OR (last_snapshot_commit IS NULL AND archived = 0)
           )
         LIMIT 1",
    )?;
    for sid in session_ids {
        if stmt.exists([sid])? {
            return Ok(true);
        }
    }
    Ok(false)
}

const LINK_SELECT: &str = "SELECT
    child_id, app, parent_session_id, origin_env, remote_env, machine_name,
    remote_session_id, project_id, checkout_root, workspace_key, repository_key,
    title, prompt, harness, model, model_settings_json, runtime_mode,
    start_commit, dirty_start, bundle_path, bundle_bytes, bundle_sha256,
    last_observed_turn, last_returned_commit, return_branch, return_branch_tip,
    pending_branch_name, state, last_error, last_seen_at, archive_force,
    archive_caller_is_user, created_at, updated_at
    FROM remote_agent_links";

const CHECKOUT_SELECT: &str = "SELECT
    workspace_key, slot, worktree_path, branch_name, child_id, app, session_id,
    start_commit, last_turn_id, last_snapshot_commit, last_returned_commit,
    archived, released, updated_at
    FROM remote_agent_checkouts";

fn decode_link(row: &Row<'_>) -> rusqlite::Result<LinkRecord> {
    let app_str: String = row.get(1)?;
    let harness_str: String = row.get(13)?;
    let settings_str: String = row.get(15)?;
    let mode_str: String = row.get(16)?;
    let state_raw: String = row.get(27)?;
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
        workspace_key: row.get(9)?,
        repository_key: row.get(10)?,
        title: row.get(11)?,
        prompt: row.get(12)?,
        harness,
        model: row.get(14)?,
        model_settings,
        runtime_mode,
        start_commit: row.get(17)?,
        dirty_start: row.get::<_, i64>(18)? != 0,
        bundle_path: row.get(19)?,
        bundle_bytes: row.get::<_, Option<i64>>(20)?.map(|b| b.max(0) as u64),
        bundle_sha256: row.get(21)?,
        last_observed_turn: row.get(22)?,
        last_returned_commit: row.get(23)?,
        return_branch: row.get(24)?,
        return_branch_tip: row.get(25)?,
        pending_branch_name: row.get(26)?,
        state: parse_state(&state_raw),
        last_error: row.get(28)?,
        last_seen_at: row.get(29)?,
        archive_force: row.get::<_, i64>(30)? != 0,
        archive_caller_is_user: row.get::<_, i64>(31)? != 0,
        created_at: row.get(32)?,
        updated_at: row.get(33)?,
    })
}

fn decode_checkout(row: &Row<'_>) -> rusqlite::Result<CheckoutRecord> {
    let app_str: Option<String> = row.get(5)?;
    let app = app_str.map(|s| {
        if s == AppId::MINIBOT.as_str() {
            AppId::MINIBOT
        } else {
            AppId::MINICODE
        }
    });
    Ok(CheckoutRecord {
        workspace_key: row.get(0)?,
        slot: row.get(1)?,
        worktree_path: row.get(2)?,
        branch_name: row.get(3)?,
        child_id: row.get(4)?,
        app,
        session_id: row.get(6)?,
        start_commit: row.get(7)?,
        last_turn_id: row.get(8)?,
        last_snapshot_commit: row.get(9)?,
        last_returned_commit: row.get(10)?,
        archived: row.get::<_, i64>(11)? != 0,
        released: row.get::<_, i64>(12)? != 0,
        updated_at: row.get(13)?,
    })
}

fn store_err(error: StoreError) -> BackendError {
    BackendError::new(
        ErrorCode::Internal,
        format!("remote-agents store error: {error}"),
    )
}
