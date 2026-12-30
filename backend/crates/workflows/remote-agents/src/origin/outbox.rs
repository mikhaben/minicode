use std::sync::Arc;

use minicode_kernel::error::ErrorCode;
use minicode_protocol::Method;
use minicode_protocol::remote_agents::{
    RemoteAgentTurnSendParams, RemoteAgentTurnStopParams, RemoteAgentsTurnSend,
    RemoteAgentsTurnStop,
};
use minicode_protocol::sessions::{Actor, AgentMessage, AgentMessageKind, AgentMessageStatus};
use serde_json::json;

use super::{DriverStepError, is_machine_removed};
use crate::service::RemoteAgentsService;
use crate::store::LinkRecord;

pub(super) enum OutboxFlush {
    Ok,
    SnapshotPending,
}

impl RemoteAgentsService {
    pub(super) async fn flush_outbox(
        &self,
        link: &LinkRecord,
        remote_sid: &str,
        allow_send: bool,
    ) -> Result<OutboxFlush, DriverStepError> {
        loop {
            let now = self.clock.now_ms();
            if let Some(stop_item) = self.store.next_pending_stop(&link.child_id).await? {
                if stop_item.target_turn.is_none() && stop_item.target_command_id.is_none() {
                    self.store
                        .mark_outbox_state_if(stop_item.seq, "pending", "cancelled", now)
                        .await?;
                    continue;
                }
                let res = self
                    .remote
                    .call(
                        &link.remote_env,
                        link.app,
                        RemoteAgentsTurnStop::NAME,
                        json!(RemoteAgentTurnStopParams {
                            app: Some(link.app),
                            child_id: link.child_id.clone(),
                            session_id: Some(remote_sid.to_owned()),
                            command_id: Some(stop_item.command_id.clone()),
                            target_turn: stop_item.target_turn.clone(),
                            target_command_id: stop_item.target_command_id.clone(),
                        }),
                    )
                    .await;
                match res {
                    Ok(_) => {
                        self.store
                            .mark_outbox_state_if(stop_item.seq, "pending", "sent", now)
                            .await?;
                    }
                    Err(error) if is_machine_removed(&error) => {
                        return Err(DriverStepError::MachineRemoved(error));
                    }
                    Err(error) if error.code == ErrorCode::NotFound => {
                        self.store
                            .mark_outbox_state_if(stop_item.seq, "pending", "cancelled", now)
                            .await?;
                    }
                    Err(error) => return Err(DriverStepError::Transient(error)),
                }
                continue;
            }

            let claimed = if let Some(in_flight) = self.store.in_flight_send(&link.child_id).await?
            {
                if self
                    .store
                    .has_stop_targeting_command(&link.child_id, &in_flight.command_id)
                    .await?
                {
                    self.store
                        .mark_outbox_state_if(in_flight.seq, "sending", "cancelled", now)
                        .await?;
                    continue;
                }
                if !allow_send {
                    break;
                }
                in_flight
            } else {
                if !allow_send {
                    break;
                }
                let Some(next) = self.store.claim_next_send(&link.child_id, now).await? else {
                    break;
                };
                self.publish_links(link.app).await;
                next
            };

            let text = claimed.payload.unwrap_or_default();
            let res = self
                .remote
                .call(
                    &link.remote_env,
                    link.app,
                    RemoteAgentsTurnSend::NAME,
                    json!(RemoteAgentTurnSendParams {
                        app: Some(link.app),
                        child_id: link.child_id.clone(),
                        session_id: remote_sid.to_owned(),
                        text,
                        command_id: claimed.command_id.clone(),
                        steer: claimed.steer,
                    }),
                )
                .await;
            let done_now = self.clock.now_ms();
            match res {
                Ok(_) => {
                    self.store
                        .mark_send_accepted(claimed.seq, &link.child_id, done_now)
                        .await?;
                    super::test_pause("remote_agents.origin.after_send_marked").await;
                    self.publish_links(link.app).await;
                }
                Err(error) if is_machine_removed(&error) => {
                    return Err(DriverStepError::MachineRemoved(error));
                }
                Err(error) if error.reason.as_deref() == Some("snapshot_pending") => {
                    self.store
                        .requeue_sending_or_cancel(
                            claimed.seq,
                            &link.child_id,
                            &claimed.command_id,
                            done_now,
                        )
                        .await?;
                    return Ok(OutboxFlush::SnapshotPending);
                }
                Err(error)
                    if !claimed.steer
                        && (error.code == ErrorCode::Busy
                            || matches!(
                                error.reason.as_deref(),
                                Some("session_running" | "snapshot_in_progress")
                            )) =>
                {
                    self.store
                        .requeue_sending_or_cancel(
                            claimed.seq,
                            &link.child_id,
                            &claimed.command_id,
                            done_now,
                        )
                        .await?;
                    break;
                }
                Err(error)
                    if matches!(
                        error.code,
                        ErrorCode::Forbidden
                            | ErrorCode::Conflict
                            | ErrorCode::BadRequest
                            | ErrorCode::NotFound
                    ) =>
                {
                    let delivery_id =
                        format!("remote:{}:send-refused:{}", link.child_id, claimed.seq);
                    let msg = AgentMessage {
                        version: 1,
                        kind: AgentMessageKind::Outcome,
                        from: link.child_id.clone(),
                        to: link.parent_session_id.clone(),
                        origin: Some(Actor::daemon()),
                        status: Some(AgentMessageStatus::Failed),
                        delivery_id: Some(delivery_id.clone()),
                        body: format!(
                            "Follow-up message to `{}` on {} was refused: {}",
                            link.title, link.machine_name, error.message
                        ),
                        ..AgentMessage::default()
                    };
                    self.store
                        .mark_send_refused_with_writer(
                            Arc::clone(&self.outcomes),
                            claimed.seq,
                            link.child_id.clone(),
                            link.parent_session_id.clone(),
                            format!("send-refused-{}", claimed.seq),
                            delivery_id,
                            msg,
                            done_now,
                        )
                        .await?;
                    self.publish_links(link.app).await;
                    self.sessions.reports_ready().await;
                }
                Err(error) => return Err(DriverStepError::Transient(error)),
            }
        }
        Ok(OutboxFlush::Ok)
    }
}
