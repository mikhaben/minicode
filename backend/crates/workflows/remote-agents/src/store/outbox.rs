use std::sync::Arc;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::store::StoreError;
use minicode_protocol::remote_agents::RemoteChildState;
use rusqlite::{OptionalExtension, Row, params};

use super::queries;
use super::{
    OutboxItem, OutboxKind, RemoteAgentsStore, RemoteTreePauseCheck, parse_state, store_err,
};

fn decode_outbox(row: &Row<'_>) -> rusqlite::Result<OutboxItem> {
    Ok(OutboxItem {
        seq: row.get(0)?,
        child_id: row.get(1)?,
        kind: OutboxKind::parse(&row.get::<_, String>(2)?),
        command_id: row.get(3)?,
        payload: row.get(4)?,
        steer: row.get::<_, i64>(5)? != 0,
        target_turn: row.get(6)?,
        target_command_id: row.get(7)?,
        state: row.get(8)?,
        created_at: row.get(9)?,
    })
}

const OUTBOX_SELECT: &str = "SELECT seq, child_id, kind, command_id, payload, steer, target_turn,
    target_command_id, state, created_at
    FROM remote_agent_outbox";

struct SendAdmitRow {
    parent_id: String,
    state_raw: String,
    remote_sid: Option<String>,
    removed: i64,
    deleted: i64,
    last_error: Option<String>,
}

#[derive(Debug)]
enum SendAdmitReject {
    TreePaused,
    Archived,
    MachineRemoved(Option<String>),
    SessionDeleted(Option<String>),
    StartFailed(Option<String>),
    NotFound,
}

impl RemoteAgentsStore {
    #[allow(
        clippy::too_many_arguments,
        reason = "atomic send admission checks tree pause and link state in one transaction"
    )]
    pub async fn enqueue_send_checked(
        &self,
        pause_check: Arc<dyn RemoteTreePauseCheck>,
        caller_session_id: &str,
        child_id: &str,
        command_id: &str,
        prompt: &str,
        steer: bool,
        now: i64,
    ) -> Result<(), BackendError> {
        let caller = caller_session_id.to_owned();
        let cid = child_id.to_owned();
        let cmd = command_id.to_owned();
        let text = prompt.to_owned();
        let outcome = self
            .store
            .write(
                move |tx| -> Result<Result<(), SendAdmitReject>, StoreError> {
                    let row: Option<SendAdmitRow> = tx
                        .prepare_cached(
                            "SELECT parent_session_id, state, remote_session_id, machine_removed,
                                session_deleted, last_error
                         FROM remote_agent_links WHERE child_id = ?1",
                        )?
                        .query_row([&cid], |row| {
                            Ok(SendAdmitRow {
                                parent_id: row.get(0)?,
                                state_raw: row.get(1)?,
                                remote_sid: row.get(2)?,
                                removed: row.get(3)?,
                                deleted: row.get(4)?,
                                last_error: row.get(5)?,
                            })
                        })
                        .optional()?;
                    let Some(SendAdmitRow {
                        parent_id,
                        state_raw,
                        remote_sid,
                        removed,
                        deleted,
                        last_error,
                    }) = row
                    else {
                        return Ok(Err(SendAdmitReject::NotFound));
                    };
                    if pause_check.is_tree_paused(tx, &caller)?
                        || pause_check.is_tree_paused(tx, &parent_id)?
                    {
                        return Ok(Err(SendAdmitReject::TreePaused));
                    }
                    let state = parse_state(&state_raw);
                    if matches!(
                        state,
                        RemoteChildState::Archived | RemoteChildState::Archiving
                    ) {
                        return Ok(Err(SendAdmitReject::Archived));
                    }
                    if removed != 0 {
                        return Ok(Err(SendAdmitReject::MachineRemoved(last_error)));
                    }
                    if deleted != 0 {
                        return Ok(Err(SendAdmitReject::SessionDeleted(last_error)));
                    }
                    if remote_sid.is_none() && state == RemoteChildState::Failed {
                        return Ok(Err(SendAdmitReject::StartFailed(last_error)));
                    }
                    tx.execute(
                        "INSERT OR IGNORE INTO remote_agent_outbox (
                        child_id, kind, command_id, payload, steer, target_turn,
                        target_command_id, state, created_at, updated_at
                    ) VALUES (?1, 'send', ?2, ?3, ?4, NULL, NULL, 'pending', ?5, ?5)",
                        params![cid, cmd, text, i64::from(steer), now],
                    )?;
                    Ok(Ok(()))
                },
            )
            .await
            .map_err(store_err)?;

        match outcome {
            Ok(()) => Ok(()),
            Err(SendAdmitReject::TreePaused) => Err(BackendError::new(
                ErrorCode::Busy,
                "The user must resume the paused tree before assigning work",
            )
            .with_reason("tree_paused")),
            Err(SendAdmitReject::Archived) => Err(BackendError::new(
                ErrorCode::Conflict,
                "remote child is archived",
            )
            .with_reason("session_archived")),
            Err(SendAdmitReject::MachineRemoved(last_error)) => {
                let why = last_error
                    .as_deref()
                    .unwrap_or("remote machine was removed from settings");
                Err(BackendError::new(ErrorCode::Conflict, why.to_owned())
                    .with_reason("unknown_environment"))
            }
            Err(SendAdmitReject::SessionDeleted(last_error)) => {
                let why = last_error
                    .as_deref()
                    .unwrap_or("remote session was deleted on the remote machine");
                Err(BackendError::new(ErrorCode::Conflict, why.to_owned())
                    .with_reason("session_not_found"))
            }
            Err(SendAdmitReject::StartFailed(last_error)) => {
                let why = last_error
                    .as_deref()
                    .unwrap_or("remote child failed to start");
                Err(BackendError::new(
                    ErrorCode::Conflict,
                    format!("remote child never started: {why}"),
                )
                .with_reason("start_failed"))
            }
            Err(SendAdmitReject::NotFound) => Err(BackendError::new(
                ErrorCode::NotFound,
                format!("remote child {child_id} was not found"),
            )),
        }
    }

    pub async fn enqueue_stop(
        &self,
        child_id: &str,
        command_id: &str,
        now: i64,
    ) -> Result<bool, BackendError> {
        let cid = child_id.to_owned();
        let cmd = command_id.to_owned();
        self.store
            .write(move |tx| Ok(queries::store_stop(tx, &cid, &cmd, now)?))
            .await
            .map_err(store_err)
    }

    pub async fn has_actionable_outbox(&self, child_id: &str) -> Result<bool, BackendError> {
        let cid = child_id.to_owned();
        self.store
            .read(move |conn| {
                Ok(conn
                    .prepare_cached(
                        "SELECT 1 FROM remote_agent_outbox
                         WHERE child_id = ?1 AND state IN ('pending', 'sending')
                         LIMIT 1",
                    )?
                    .exists([cid])?)
            })
            .await
            .map_err(store_err)
    }

    pub async fn next_pending_stop(
        &self,
        child_id: &str,
    ) -> Result<Option<OutboxItem>, BackendError> {
        let cid = child_id.to_owned();
        self.store
            .read(move |conn| {
                Ok(conn
                    .prepare_cached(&format!(
                        "{OUTBOX_SELECT}
                         WHERE child_id = ?1 AND kind = 'stop' AND state = 'pending'
                         ORDER BY seq ASC LIMIT 1"
                    ))?
                    .query_row([cid], decode_outbox)
                    .optional()?)
            })
            .await
            .map_err(store_err)
    }

    pub async fn in_flight_send(&self, child_id: &str) -> Result<Option<OutboxItem>, BackendError> {
        let cid = child_id.to_owned();
        self.store
            .read(move |conn| {
                Ok(conn
                    .prepare_cached(&format!(
                        "{OUTBOX_SELECT}
                         WHERE child_id = ?1 AND kind = 'send' AND state = 'sending'
                         ORDER BY seq ASC LIMIT 1"
                    ))?
                    .query_row([cid], decode_outbox)
                    .optional()?)
            })
            .await
            .map_err(store_err)
    }

    pub async fn has_stop_targeting_command(
        &self,
        child_id: &str,
        target_command_id: &str,
    ) -> Result<bool, BackendError> {
        let cid = child_id.to_owned();
        let target = target_command_id.to_owned();
        self.store
            .read(move |conn| {
                Ok(conn
                    .prepare_cached(
                        "SELECT 1 FROM remote_agent_outbox
                         WHERE child_id = ?1
                           AND kind = 'stop'
                           AND target_command_id = ?2
                           AND state IN ('pending', 'sent')
                         LIMIT 1",
                    )?
                    .exists(params![cid, target])?)
            })
            .await
            .map_err(store_err)
    }

    pub async fn claim_next_send(
        &self,
        child_id: &str,
        now: i64,
    ) -> Result<Option<OutboxItem>, BackendError> {
        let cid = child_id.to_owned();
        self.store
            .write(move |tx| {
                let link_ok: Option<(String, i64, i64)> = tx
                    .prepare_cached(
                        "SELECT state, machine_removed, session_deleted
                         FROM remote_agent_links WHERE child_id = ?1",
                    )?
                    .query_row([&cid], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                    .optional()?;
                let Some((state_raw, removed, deleted)) = link_ok else {
                    return Ok(None);
                };
                if removed != 0
                    || deleted != 0
                    || matches!(
                        parse_state(&state_raw),
                        RemoteChildState::Archiving | RemoteChildState::Archived
                    )
                {
                    return Ok(None);
                }
                let stop_waiting = tx
                    .prepare_cached(
                        "SELECT 1 FROM remote_agent_outbox
                         WHERE child_id = ?1 AND kind = 'stop' AND state = 'pending'
                         LIMIT 1",
                    )?
                    .exists([&cid])?;
                if stop_waiting {
                    return Ok(None);
                }
                let next: Option<OutboxItem> = tx
                    .prepare_cached(&format!(
                        "{OUTBOX_SELECT}
                         WHERE child_id = ?1 AND kind = 'send' AND state = 'pending'
                         ORDER BY seq ASC LIMIT 1"
                    ))?
                    .query_row([&cid], decode_outbox)
                    .optional()?;
                let Some(mut item) = next else {
                    return Ok(None);
                };
                let changed = tx.execute(
                    "UPDATE remote_agent_outbox
                     SET state = 'sending', updated_at = ?2
                     WHERE seq = ?1 AND state = 'pending'",
                    params![item.seq, now],
                )?;
                if changed == 0 {
                    return Ok(None);
                }
                tx.execute(
                    "UPDATE remote_agent_links
                     SET state = CASE WHEN state IN ('archiving', 'archived') THEN state ELSE 'running' END,
                         offline = 0,
                         last_seen_at = ?2,
                         last_error = NULL,
                         updated_at = ?2
                     WHERE child_id = ?1",
                    params![cid, now],
                )?;
                item.state = "sending".to_owned();
                Ok(Some(item))
            })
            .await
            .map_err(store_err)
    }

    pub async fn mark_send_accepted(
        &self,
        seq: i64,
        child_id: &str,
        now: i64,
    ) -> Result<(), BackendError> {
        let cid = child_id.to_owned();
        self.store
            .write(move |tx| {
                let changed = tx.execute(
                    "UPDATE remote_agent_outbox
                     SET state = 'accepted', updated_at = ?2
                     WHERE seq = ?1 AND state = 'sending'",
                    params![seq, now],
                )?;
                if changed > 0 {
                    tx.execute(
                        "UPDATE remote_agent_links
                         SET state = CASE WHEN state IN ('archiving', 'archived') THEN state ELSE 'running' END,
                             offline = 0,
                             last_seen_at = ?2,
                             last_error = NULL,
                             updated_at = ?2
                         WHERE child_id = ?1",
                        params![cid, now],
                    )?;
                }
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn requeue_sending_or_cancel(
        &self,
        seq: i64,
        child_id: &str,
        command_id: &str,
        now: i64,
    ) -> Result<(), BackendError> {
        let cid = child_id.to_owned();
        let cmd = command_id.to_owned();
        self.store
            .write(move |tx| {
                let stopped = tx
                    .prepare_cached(
                        "SELECT 1 FROM remote_agent_outbox
                         WHERE child_id = ?1
                           AND kind = 'stop'
                           AND target_command_id = ?2
                           AND state IN ('pending', 'sent')
                         LIMIT 1",
                    )?
                    .exists(params![cid, cmd])?;
                let next_state = if stopped { "cancelled" } else { "pending" };
                tx.execute(
                    "UPDATE remote_agent_outbox
                     SET state = ?2, updated_at = ?3
                     WHERE seq = ?1 AND state = 'sending'",
                    params![seq, next_state, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn mark_outbox_state_if(
        &self,
        seq: i64,
        from_state: &'static str,
        to_state: &'static str,
        now: i64,
    ) -> Result<(), BackendError> {
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_outbox
                     SET state = ?3, updated_at = ?4
                     WHERE seq = ?1 AND state = ?2",
                    params![seq, from_state, to_state, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }

    pub async fn mark_prepare_stops_sent(
        &self,
        child_id: &str,
        target_command_id: &str,
        now: i64,
    ) -> Result<(), BackendError> {
        let cid = child_id.to_owned();
        let target = target_command_id.to_owned();
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE remote_agent_outbox
                     SET state = 'sent', updated_at = ?3
                     WHERE child_id = ?1
                       AND kind = 'stop'
                       AND target_command_id = ?2
                       AND state = 'pending'",
                    params![cid, target, now],
                )?;
                Ok(())
            })
            .await
            .map_err(store_err)
    }
}
