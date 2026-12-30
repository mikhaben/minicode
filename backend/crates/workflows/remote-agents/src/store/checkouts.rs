use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::AppId;
use minicode_protocol::remote_agents::RemoteAgentArchiveResult;
use rusqlite::{Connection, OptionalExtension, Row, params};

use super::{RemoteAgentsStore, store_err};

#[derive(Debug, Clone)]
pub struct SendOpRecord {
    pub op: String,
    pub accepted: bool,
    pub run_id: Option<String>,
    pub session_id: Option<String>,
    pub steered: bool,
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
    pub discard_cleaning: bool,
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
            (None, _) => true,
        }
    }
}

impl RemoteAgentsStore {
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
                Ok(conn
                    .prepare_cached(&format!("{CHECKOUT_SELECT} WHERE child_id = ?1"))?
                    .query_row([cid], decode_checkout)
                    .optional()?)
            })
            .await
            .map_err(store_err)
    }

    pub async fn is_known_runner_session(&self, session_id: &str) -> Result<bool, BackendError> {
        let sid = session_id.to_owned();
        self.store
            .read(move |conn| {
                Ok(conn
                    .prepare_cached(
                        "SELECT 1 FROM remote_agent_checkouts WHERE session_id = ?1 LIMIT 1",
                    )?
                    .exists([sid])?)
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
                        archived, released, discard_cleaning, updated_at
                    ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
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
                        discard_cleaning = excluded.discard_cleaning,
                        updated_at = excluded.updated_at",
                    params![
                        rec.workspace_key,
                        rec.slot,
                        rec.worktree_path,
                        rec.branch_name,
                        rec.child_id,
                        rec.app.as_ref().map(AppId::as_str),
                        rec.session_id,
                        rec.start_commit,
                        rec.last_turn_id,
                        rec.last_snapshot_commit,
                        rec.last_returned_commit,
                        i64::from(rec.archived),
                        i64::from(rec.released),
                        i64::from(rec.discard_cleaning),
                        rec.updated_at,
                    ],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn set_checkout_session(
        &self,
        child_id: &str,
        session_id: &str,
        now: i64,
    ) -> Result<(), BackendError> {
        let cid = child_id.to_owned();
        let sid = session_id.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_checkouts
                     SET session_id = ?2, updated_at = ?3
                     WHERE child_id = ?1",
                    params![cid, sid, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn clear_unstarted_checkout(
        &self,
        workspace_key: &str,
        slot: u32,
        child_id: &str,
        now: i64,
    ) -> Result<(), BackendError> {
        let key = workspace_key.to_owned();
        let cid = child_id.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_checkouts
                     SET child_id = NULL, app = NULL, session_id = NULL,
                         start_commit = NULL, archived = 0, released = 1, updated_at = ?4
                     WHERE workspace_key = ?1 AND slot = ?2 AND child_id = ?3 AND session_id IS NULL",
                    params![key, slot, cid, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn mark_checkout_turn_started(
        &self,
        child_id: &str,
        now: i64,
    ) -> Result<(), BackendError> {
        let cid = child_id.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_checkouts
                     SET last_snapshot_commit = NULL, updated_at = ?2
                     WHERE child_id = ?1",
                    params![cid, now],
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
        commit: Option<&str>,
        now: i64,
    ) -> Result<(), BackendError> {
        let cid = child_id.to_owned();
        let tid = turn_id.to_owned();
        let sha = commit.map(str::to_owned);
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_checkouts
                     SET last_turn_id = ?2, last_snapshot_commit = COALESCE(?3, last_snapshot_commit), updated_at = ?4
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
                if released {
                    tx.execute(
                        "DELETE FROM remote_agent_send_ops WHERE child_id = ?1",
                        params![cid],
                    )?;
                }
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn get_send_op(
        &self,
        child_id: &str,
        command_id: &str,
    ) -> Result<Option<SendOpRecord>, BackendError> {
        let cid = child_id.to_owned();
        let cmd = command_id.to_owned();
        self.store
            .read(move |conn| {
                Ok(conn
                    .prepare_cached(
                        "SELECT op, accepted, run_id, session_id, steered
                         FROM remote_agent_send_ops
                         WHERE child_id = ?1 AND command_id = ?2",
                    )?
                    .query_row(params![cid, cmd], |row| {
                        Ok(SendOpRecord {
                            op: row.get(0)?,
                            accepted: row.get::<_, i64>(1)? != 0,
                            run_id: row.get(2)?,
                            session_id: row.get(3)?,
                            steered: row.get::<_, i64>(4)? != 0,
                        })
                    })
                    .optional()?)
            })
            .await
            .map_err(store_err)
    }

    pub async fn set_send_op(
        &self,
        child_id: &str,
        command_id: &str,
        op: &str,
        session_id: Option<&str>,
        now: i64,
    ) -> Result<(), BackendError> {
        let cid = child_id.to_owned();
        let cmd = command_id.to_owned();
        let op = op.to_owned();
        let sid = session_id.map(str::to_owned);
        self.store
            .write(move |tx| {
                tx.execute(
                    "INSERT INTO remote_agent_send_ops (
                        child_id, command_id, op, accepted, run_id, session_id, steered, created_at
                     ) VALUES (?1, ?2, ?3, 0, NULL, ?4, 0, ?5)
                     ON CONFLICT(child_id, command_id) DO UPDATE SET
                        op = excluded.op,
                        session_id = COALESCE(excluded.session_id, remote_agent_send_ops.session_id)",
                    params![cid, cmd, op, sid, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "records accepted send/prepare op with its resolved run_id and session_id"
    )]
    pub async fn mark_send_op_accepted(
        &self,
        child_id: &str,
        command_id: &str,
        op: &str,
        run_id: Option<&str>,
        session_id: &str,
        steered: bool,
        now: i64,
    ) -> Result<(), BackendError> {
        let cid = child_id.to_owned();
        let cmd = command_id.to_owned();
        let op = op.to_owned();
        let rid = run_id.map(str::to_owned);
        let sid = session_id.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "INSERT INTO remote_agent_send_ops (
                        child_id, command_id, op, accepted, run_id, session_id, steered, created_at
                     ) VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6, ?7)
                     ON CONFLICT(child_id, command_id) DO UPDATE SET
                        op = excluded.op,
                        accepted = 1,
                        run_id = COALESCE(excluded.run_id, remote_agent_send_ops.run_id),
                        session_id = excluded.session_id,
                        steered = excluded.steered",
                    params![cid, cmd, op, rid, sid, i64::from(steered), now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn record_cancelled_send_op(
        &self,
        child_id: &str,
        command_id: &str,
        session_id: Option<&str>,
        now: i64,
    ) -> Result<(), BackendError> {
        let cid = child_id.to_owned();
        let cmd = command_id.to_owned();
        let sid = session_id.map(str::to_owned);
        self.store
            .write(move |tx| {
                tx.execute(
                    "INSERT OR IGNORE INTO remote_agent_send_ops (
                        child_id, command_id, op, accepted, run_id, session_id, steered, created_at
                     ) VALUES (?1, ?2, 'cancelled', 0, NULL, ?3, 0, ?4)",
                    params![cid, cmd, sid, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn delete_send_op(
        &self,
        child_id: &str,
        command_id: &str,
    ) -> Result<(), BackendError> {
        let cid = child_id.to_owned();
        let cmd = command_id.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "DELETE FROM remote_agent_send_ops
                     WHERE child_id = ?1 AND command_id = ?2 AND accepted = 0",
                    params![cid, cmd],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn mark_checkout_discard_cleaning(
        &self,
        child_id: &str,
        now: i64,
    ) -> Result<(), BackendError> {
        let cid = child_id.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_checkouts
                     SET archived = 1, discard_cleaning = 1, updated_at = ?2
                     WHERE child_id = ?1",
                    params![cid, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn clear_checkout_discard_cleaning(
        &self,
        child_id: &str,
        now: i64,
    ) -> Result<(), BackendError> {
        let cid = child_id.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_checkouts
                     SET archived = 1, discard_cleaning = 0, updated_at = ?2
                     WHERE child_id = ?1",
                    params![cid, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn complete_checkout_release(
        &self,
        child_id: &str,
        app: AppId,
        result: &RemoteAgentArchiveResult,
        now: i64,
    ) -> Result<(), BackendError> {
        let cid = child_id.to_owned();
        let encoded = serde_json::to_string(result).map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot encode remote agent archive result: {error}"),
            )
        })?;
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_checkouts
                     SET archived = 1, released = 1, discard_cleaning = 0, updated_at = ?2
                     WHERE child_id = ?1",
                    params![cid, now],
                )?;
                tx.execute(
                    "DELETE FROM remote_agent_send_ops WHERE child_id = ?1",
                    params![cid],
                )?;
                tx.execute(
                    "INSERT INTO remote_agent_tombstones (
                        child_id, app, archive_result_json, created_at
                     ) VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(child_id) DO UPDATE SET
                        archive_result_json = excluded.archive_result_json",
                    params![cid, app.as_str(), encoded, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn completed_archive_result(
        &self,
        child_id: &str,
    ) -> Result<Option<RemoteAgentArchiveResult>, BackendError> {
        let cid = child_id.to_owned();
        let raw: Option<String> = self
            .store
            .read(move |conn| {
                Ok(conn
                    .prepare_cached(
                        "SELECT archive_result_json
                         FROM remote_agent_tombstones
                         WHERE child_id = ?1",
                    )?
                    .query_row([cid], |row| row.get::<_, Option<String>>(0))
                    .optional()?
                    .flatten())
            })
            .await
            .map_err(store_err)?;
        match raw {
            Some(json_str) => {
                let parsed = serde_json::from_str::<RemoteAgentArchiveResult>(&json_str).map_err(
                    |error| {
                        BackendError::new(
                            ErrorCode::Internal,
                            format!("cannot decode recorded archive result: {error}"),
                        )
                    },
                )?;
                Ok(Some(parsed))
            }
            None => Ok(None),
        }
    }

    pub async fn insert_tombstone(
        &self,
        child_id: &str,
        app: AppId,
        now: i64,
    ) -> Result<(), BackendError> {
        let cid = child_id.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "INSERT OR IGNORE INTO remote_agent_tombstones (child_id, app, created_at)
                     VALUES (?1, ?2, ?3)",
                    params![cid, app.as_str(), now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn has_tombstone(&self, child_id: &str) -> Result<bool, BackendError> {
        let cid = child_id.to_owned();
        self.store
            .read(move |conn| {
                Ok(conn
                    .prepare_cached(
                        "SELECT 1 FROM remote_agent_tombstones WHERE child_id = ?1 LIMIT 1",
                    )?
                    .exists([cid])?)
            })
            .await
            .map_err(store_err)
    }
}

pub fn has_unreturned_checkout_for_sessions(
    conn: &Connection,
    session_ids: &[String],
) -> rusqlite::Result<bool> {
    let mut stmt = conn.prepare_cached(
        "SELECT 1 FROM remote_agent_checkouts
         WHERE session_id = ?1 AND released = 0 AND child_id IS NOT NULL
           AND (
               last_snapshot_commit IS NULL
               OR last_returned_commit IS NULL
               OR last_snapshot_commit != last_returned_commit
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

const CHECKOUT_SELECT: &str = "SELECT
    workspace_key, slot, worktree_path, branch_name, child_id, app, session_id,
    start_commit, last_turn_id, last_snapshot_commit, last_returned_commit,
    archived, released, discard_cleaning, updated_at
    FROM remote_agent_checkouts";

fn decode_checkout(row: &Row<'_>) -> rusqlite::Result<CheckoutRecord> {
    let app_str: Option<String> = row.get(5)?;
    let app = app_str.map(|s| s.parse::<AppId>().unwrap_or(AppId::MINICODE));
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
        discard_cleaning: row.get::<_, i64>(13)? != 0,
        updated_at: row.get(14)?,
    })
}
