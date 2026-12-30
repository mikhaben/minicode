use std::sync::Arc;

use minicode_kernel::error::BackendError;
use minicode_protocol::remote_agents::RemoteChildState;
use minicode_protocol::sessions::AgentMessage;
use rusqlite::params;

use super::{RemoteAgentsStore, RemoteOutcomeWriter, state_str, store_err};

impl RemoteAgentsStore {
    #[allow(
        clippy::too_many_arguments,
        reason = "atomic turn-outcome commit updates link metadata and enqueues parent delivery"
    )]
    pub async fn record_turn_outcome_with_writer(
        &self,
        writer: Arc<dyn RemoteOutcomeWriter>,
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

    #[allow(
        clippy::too_many_arguments,
        reason = "atomic deleted-session commit updates link flags and enqueues parent delivery"
    )]
    pub async fn record_session_deleted_outcome_with_writer(
        &self,
        writer: Arc<dyn RemoteOutcomeWriter>,
        child_id: String,
        parent_id: String,
        turn_id: String,
        returned_commit: Option<String>,
        return_branch: Option<String>,
        return_branch_tip: Option<String>,
        reason: String,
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
                         session_deleted = 1,
                         state = CASE WHEN state IN ('archiving', 'archived') THEN state ELSE 'failed' END,
                         offline = 0,
                         last_error = ?6,
                         last_seen_at = ?7,
                         updated_at = ?7
                     WHERE child_id = ?1",
                    params![
                        child_id,
                        turn_id,
                        returned_commit,
                        return_branch,
                        return_branch_tip,
                        reason,
                        now,
                    ],
                )?;
                Ok(inserted)
            })
            .await
            .map_err(store_err)
    }

    pub async fn mark_machine_removed_with_writer(
        &self,
        writer: Arc<dyn RemoteOutcomeWriter>,
        child_id: String,
        parent_id: String,
        reason: String,
        message: AgentMessage,
        now: i64,
    ) -> Result<bool, BackendError> {
        let delivery_id = format!("remote:{child_id}:machine-removed");
        self.store
            .write(move |tx| {
                let inserted = writer.enqueue_remote_outcome(
                    tx,
                    &delivery_id,
                    &parent_id,
                    &child_id,
                    "machine-removed",
                    &message,
                )?;
                tx.execute(
                    "UPDATE remote_agent_links
                     SET machine_removed = 1,
                         offline = 1,
                         current_turn = NULL,
                         state = CASE WHEN state IN ('archiving', 'archived') THEN state ELSE 'failed' END,
                         last_error = ?2,
                         updated_at = ?3
                     WHERE child_id = ?1",
                    params![child_id, reason, now],
                )?;
                Ok(inserted)
            })
            .await
            .map_err(store_err)
    }

    pub async fn mark_start_failed_with_writer(
        &self,
        writer: Arc<dyn RemoteOutcomeWriter>,
        child_id: String,
        parent_id: String,
        reason: String,
        message: AgentMessage,
        now: i64,
    ) -> Result<bool, BackendError> {
        let delivery_id = format!("remote:{child_id}:start-failed");
        self.store
            .write(move |tx| {
                let inserted = writer.enqueue_remote_outcome(
                    tx,
                    &delivery_id,
                    &parent_id,
                    &child_id,
                    "start-failed",
                    &message,
                )?;
                tx.execute(
                    "UPDATE remote_agent_links
                     SET state = CASE WHEN state IN ('archiving', 'archived') THEN state ELSE 'failed' END,
                         last_error = ?2,
                         updated_at = ?3
                     WHERE child_id = ?1",
                    params![child_id, reason, now],
                )?;
                Ok(inserted)
            })
            .await
            .map_err(store_err)
    }

    pub async fn mark_prepare_stopped_with_writer(
        &self,
        writer: Arc<dyn RemoteOutcomeWriter>,
        child_id: String,
        parent_id: String,
        message: AgentMessage,
        now: i64,
    ) -> Result<bool, BackendError> {
        let delivery_id = format!("remote:{child_id}:prepare-stopped");
        self.store
            .write(move |tx| {
                let inserted = writer.enqueue_remote_outcome(
                    tx,
                    &delivery_id,
                    &parent_id,
                    &child_id,
                    "prepare-stopped",
                    &message,
                )?;
                tx.execute(
                    "UPDATE remote_agent_links
                     SET prepare_state = 'cancelled',
                         prepare_stop_requested = 0,
                         current_turn = NULL,
                         state = CASE WHEN state IN ('archiving', 'archived') THEN state ELSE 'stopped' END,
                         updated_at = ?2
                     WHERE child_id = ?1",
                    params![child_id, now],
                )?;
                tx.execute(
                    "UPDATE remote_agent_outbox
                     SET state = 'cancelled', updated_at = ?2
                     WHERE child_id = ?1 AND state IN ('pending', 'sending')",
                    params![child_id, now],
                )?;
                Ok(inserted)
            })
            .await
            .map_err(store_err)
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "atomic send refusal marks outbox refused and enqueues parent refusal notice"
    )]
    pub async fn mark_send_refused_with_writer(
        &self,
        writer: Arc<dyn RemoteOutcomeWriter>,
        seq: i64,
        child_id: String,
        parent_id: String,
        turn_label: String,
        delivery_id: String,
        message: AgentMessage,
        now: i64,
    ) -> Result<bool, BackendError> {
        self.store
            .write(move |tx| {
                let inserted = writer.enqueue_remote_outcome(
                    tx,
                    &delivery_id,
                    &parent_id,
                    &child_id,
                    &turn_label,
                    &message,
                )?;
                tx.execute(
                    "UPDATE remote_agent_outbox
                     SET state = 'refused', updated_at = ?2
                     WHERE seq = ?1 AND state IN ('pending', 'sending')",
                    params![seq, now],
                )?;
                tx.execute(
                    "UPDATE remote_agent_links
                     SET state = CASE
                             WHEN state = 'running' AND current_turn IS NULL THEN 'idle'
                             ELSE state
                         END,
                         updated_at = ?2
                     WHERE child_id = ?1",
                    params![child_id, now],
                )?;
                Ok(inserted)
            })
            .await
            .map_err(store_err)
    }
}
