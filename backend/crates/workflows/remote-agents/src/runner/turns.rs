use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{CommandId, SessionId};
use minicode_protocol::Method;
use minicode_protocol::remote_agents::{
    RemoteAgentTurnSendParams, RemoteAgentTurnSendResult, RemoteAgentTurnStopParams,
    RemoteAgentTurnStopResult,
};
use minicode_protocol::sessions::{
    SessionStatus, SessionsCancel, SessionsSend, SessionsSteer, TurnState,
};
use minicode_runtime::CallContext;
use minicode_sessions::api::CommandContext;
use serde_json::json;
use uuid::Uuid;

use super::validate_child_id;
use crate::service::RemoteAgentsService;
use crate::turn::{is_terminal_turn, latest_turn_anchor, target_reaches_anchor};

impl RemoteAgentsService {
    pub async fn runner_turn_send(
        &self,
        ctx: &CallContext,
        params: RemoteAgentTurnSendParams,
    ) -> Result<RemoteAgentTurnSendResult, BackendError> {
        let app = self.require_bridge(ctx, params.app.as_ref())?;
        validate_child_id(&params.child_id)?;
        let limit = self.require_accept_agents().await?;

        let _prepare_guard = self.prepare_lock.lock().await;
        let _active = self
            .check_runner_limit(limit, Some(&params.child_id))
            .await?;
        let checkout = self.require_runner_checkout(app, &params.child_id).await?;
        if checkout.released {
            return Err(BackendError::new(
                ErrorCode::Conflict,
                "this child's checkout has been released to another session",
            )
            .with_reason("checkout_released"));
        }
        let session_id = Self::require_runner_session_id(&checkout, &params.child_id)?;
        let now = self.clock.now_ms();
        let existing_op = self
            .store
            .get_send_op(&params.child_id, &params.command_id)
            .await?;

        let steered = match existing_op.as_deref() {
            Some("steer") => {
                let send_ctx = CommandContext::system(CommandId(params.command_id.clone()), app);
                self.sessions
                    .command(
                        SessionsSteer::NAME,
                        json!({ "sessionId": session_id, "text": params.text }),
                        send_ctx,
                    )
                    .await?;
                true
            }
            Some("send") => {
                let send_ctx =
                    CommandContext::system(CommandId(format!("{}:send", params.command_id)), app);
                self.sessions
                    .command(
                        SessionsSend::NAME,
                        json!({ "sessionId": session_id, "text": params.text }),
                        send_ctx,
                    )
                    .await?;
                false
            }
            _ => {
                let live_session = self
                    .sessions
                    .session(app, &SessionId(session_id.clone()))
                    .await?
                    .ok_or_else(|| {
                        BackendError::new(
                            ErrorCode::NotFound,
                            format!("runner session {session_id} was not found"),
                        )
                        .with_reason("session_not_found")
                    })?;
                let anchor = latest_turn_anchor(&live_session.session);
                if let Some((turn_id, turn_state)) = &anchor
                    && is_terminal_turn(*turn_state)
                    && checkout.last_turn_id.as_deref() != Some(turn_id.as_str())
                {
                    return Err(BackendError::new(
                        ErrorCode::Conflict,
                        format!(
                            "settled turn {turn_id} has not been snapshotted yet; snapshot before sending another turn"
                        ),
                    )
                    .with_reason("snapshot_pending"));
                }
                let is_running = live_session.status == SessionStatus::Running
                    || anchor.is_some_and(|(_, st)| st == TurnState::Running);
                let try_steer = params.steer && is_running;
                if try_steer {
                    self.store
                        .set_send_op(&params.child_id, &params.command_id, "steer", now)
                        .await?;
                    let send_ctx =
                        CommandContext::system(CommandId(params.command_id.clone()), app);
                    match self
                        .sessions
                        .command(
                            SessionsSteer::NAME,
                            json!({ "sessionId": session_id, "text": params.text }),
                            send_ctx,
                        )
                        .await
                    {
                        Ok(_) => true,
                        Err(error) if error.reason.as_deref() == Some("not_running") => {
                            if let Some(after) = self
                                .sessions
                                .session(app, &SessionId(session_id.clone()))
                                .await?
                                && let Some((tid, tst)) = latest_turn_anchor(&after.session)
                                && is_terminal_turn(tst)
                                && checkout.last_turn_id.as_deref() != Some(tid.as_str())
                            {
                                let _ = self
                                    .store
                                    .delete_send_op(&params.child_id, &params.command_id)
                                    .await;
                                return Err(BackendError::new(
                                    ErrorCode::Conflict,
                                    format!(
                                        "settled turn {tid} has not been snapshotted yet; snapshot before sending another turn"
                                    ),
                                )
                                .with_reason("snapshot_pending"));
                            }
                            self.store
                                .set_send_op(&params.child_id, &params.command_id, "send", now)
                                .await?;
                            let fallback_ctx = CommandContext::system(
                                CommandId(format!("{}:send", params.command_id)),
                                app,
                            );
                            if let Err(send_err) = self
                                .sessions
                                .command(
                                    SessionsSend::NAME,
                                    json!({ "sessionId": session_id, "text": params.text }),
                                    fallback_ctx,
                                )
                                .await
                            {
                                let _ = self
                                    .store
                                    .delete_send_op(&params.child_id, &params.command_id)
                                    .await;
                                return Err(send_err);
                            }
                            false
                        }
                        Err(error) => {
                            let _ = self
                                .store
                                .delete_send_op(&params.child_id, &params.command_id)
                                .await;
                            return Err(error);
                        }
                    }
                } else {
                    self.store
                        .set_send_op(&params.child_id, &params.command_id, "send", now)
                        .await?;
                    let send_ctx = CommandContext::system(
                        CommandId(format!("{}:send", params.command_id)),
                        app,
                    );
                    if let Err(error) = self
                        .sessions
                        .command(
                            SessionsSend::NAME,
                            json!({ "sessionId": session_id, "text": params.text }),
                            send_ctx,
                        )
                        .await
                    {
                        let _ = self
                            .store
                            .delete_send_op(&params.child_id, &params.command_id)
                            .await;
                        return Err(error);
                    }
                    false
                }
            }
        };
        self.store
            .mark_checkout_turn_started(&params.child_id, self.clock.now_ms())
            .await?;
        self.sync_runner_guards().await;
        crate::origin::test_pause("remote_agents.runner.after_send").await;
        Ok(RemoteAgentTurnSendResult {
            session_id,
            steered,
        })
    }

    pub async fn runner_turn_stop(
        &self,
        ctx: &CallContext,
        params: RemoteAgentTurnStopParams,
    ) -> Result<RemoteAgentTurnStopResult, BackendError> {
        let app = self.require_bridge(ctx, params.app.as_ref())?;
        validate_child_id(&params.child_id)?;
        let checkout = self.require_runner_checkout(app, &params.child_id).await?;
        let session_id = Self::require_runner_session_id(&checkout, &params.child_id)?;
        if let Some(target_turn) = params.target_turn.as_deref()
            && let Ok(Some(session)) = self
                .sessions
                .session(app, &SessionId(session_id.clone()))
                .await
            && latest_turn_anchor(&session.session)
                .is_some_and(|(cur, _)| !target_reaches_anchor(&session.session, target_turn, &cur))
        {
            return Ok(RemoteAgentTurnStopResult {
                session_id,
                stopped: false,
            });
        }
        let cancel_ctx = CommandContext::system(
            CommandId(format!("remote-stop-{}", Uuid::new_v4().simple())),
            app,
        );
        let stopped = match self
            .sessions
            .command(
                SessionsCancel::NAME,
                json!({ "sessionId": session_id }),
                cancel_ctx,
            )
            .await
        {
            Ok(_) => true,
            Err(error) if error.reason.as_deref() == Some("stale_run") => false,
            Err(error) => return Err(error),
        };
        self.sync_runner_guards().await;
        Ok(RemoteAgentTurnStopResult {
            session_id,
            stopped,
        })
    }
}
