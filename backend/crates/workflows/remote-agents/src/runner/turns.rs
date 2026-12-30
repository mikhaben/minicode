use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{CommandId, SessionId};
use minicode_protocol::Method;
use minicode_protocol::remote_agents::{
    RemoteAgentTurnSendParams, RemoteAgentTurnSendResult, RemoteAgentTurnStopParams,
    RemoteAgentTurnStopResult,
};
use minicode_protocol::sessions::{
    Block, SessionStatus, SessionsCancel, SessionsSend, SessionsSteer, TurnState,
};
use minicode_runtime::CallContext;
use minicode_sessions::api::CommandContext;
use serde_json::json;

use super::validate_child_id;
use crate::service::RemoteAgentsService;
use crate::turn::{
    find_turn_run_id, is_terminal_turn, latest_turn_anchor, resolve_running_run_id,
    resolve_running_run_id_by_run,
};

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
        let now = self.clock.now_ms();
        let existing_op = self
            .store
            .get_send_op(&params.child_id, &params.command_id)
            .await?;

        if let Some(op) = &existing_op {
            if op.op == "cancelled" {
                let sid = op
                    .session_id
                    .clone()
                    .unwrap_or_else(|| params.session_id.clone());
                return Ok(RemoteAgentTurnSendResult {
                    session_id: sid,
                    steered: false,
                });
            }
            if op.accepted {
                crate::origin::test_pause("remote_agents.runner.after_send_replay").await;
                let sid = op
                    .session_id
                    .clone()
                    .unwrap_or_else(|| params.session_id.clone());
                return Ok(RemoteAgentTurnSendResult {
                    session_id: sid,
                    steered: op.steered,
                });
            }
        }

        let checkout = self.require_runner_checkout(app, &params.child_id).await?;
        let session_id = Self::require_runner_session_id(&checkout, &params.child_id)?;

        if let Some(op) = &existing_op
            && op.op == "send"
            && let Some(live) = self
                .sessions
                .session(app, &SessionId(session_id.clone()))
                .await?
        {
            let anchor_id = format!("{}:send", params.command_id);
            let already_present = live
                .session
                .blocks
                .iter()
                .any(|b| matches!(&**b, Block::User(u) if u.id == anchor_id));
            if already_present {
                let run_id = find_turn_run_id(&live, &anchor_id);
                self.store
                    .mark_send_op_accepted(
                        &params.child_id,
                        &params.command_id,
                        "send",
                        run_id.as_deref(),
                        &session_id,
                        false,
                        now,
                    )
                    .await?;
                return Ok(RemoteAgentTurnSendResult {
                    session_id,
                    steered: false,
                });
            }
        }

        let _active = self
            .check_runner_limit(limit, Some(&params.child_id))
            .await?;
        if checkout.released {
            return Err(BackendError::new(
                ErrorCode::Conflict,
                "this child's checkout has been released to another session",
            )
            .with_reason("checkout_released"));
        }

        let (op_kind, steered, run_id) = match existing_op.as_ref().map(|o| o.op.as_str()) {
            Some("steer") => {
                self.steer_or_fallback_send(app, &checkout, &params, &session_id, now)
                    .await?
            }
            Some("send") => {
                let anchor_id = format!("{}:send", params.command_id);
                let send_ctx = CommandContext::system(CommandId(anchor_id.clone()), app);
                self.sessions
                    .command(
                        SessionsSend::NAME,
                        json!({ "sessionId": session_id, "text": params.text }),
                        send_ctx,
                    )
                    .await?;
                let run_id = self
                    .sessions
                    .session(app, &SessionId(session_id.clone()))
                    .await?
                    .and_then(|live| find_turn_run_id(&live, &anchor_id));
                ("send", false, run_id)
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
                        .set_send_op(
                            &params.child_id,
                            &params.command_id,
                            "steer",
                            Some(&session_id),
                            now,
                        )
                        .await?;
                    self.steer_or_fallback_send(app, &checkout, &params, &session_id, now)
                        .await?
                } else {
                    self.store
                        .set_send_op(
                            &params.child_id,
                            &params.command_id,
                            "send",
                            Some(&session_id),
                            now,
                        )
                        .await?;
                    let anchor_id = format!("{}:send", params.command_id);
                    let send_ctx = CommandContext::system(CommandId(anchor_id.clone()), app);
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
                    let run_id = self
                        .sessions
                        .session(app, &SessionId(session_id.clone()))
                        .await?
                        .and_then(|live| find_turn_run_id(&live, &anchor_id));
                    ("send", false, run_id)
                }
            }
        };

        self.store
            .mark_send_op_accepted(
                &params.child_id,
                &params.command_id,
                op_kind,
                run_id.as_deref(),
                &session_id,
                steered,
                self.clock.now_ms(),
            )
            .await?;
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

    async fn steer_or_fallback_send(
        &self,
        app: minicode_protocol::AppId,
        checkout: &crate::store::CheckoutRecord,
        params: &RemoteAgentTurnSendParams,
        session_id: &str,
        now: i64,
    ) -> Result<(&'static str, bool, Option<String>), BackendError> {
        let send_ctx = CommandContext::system(CommandId(params.command_id.clone()), app);
        match self
            .sessions
            .command(
                SessionsSteer::NAME,
                json!({ "sessionId": session_id, "text": params.text }),
                send_ctx,
            )
            .await
        {
            Ok(_) => {
                let run_id = self
                    .sessions
                    .session(app, &SessionId(session_id.to_owned()))
                    .await?
                    .and_then(|live| live.run_id);
                Ok(("steer", true, run_id))
            }
            Err(error) if error.reason.as_deref() == Some("not_running") => {
                if let Some(after) = self
                    .sessions
                    .session(app, &SessionId(session_id.to_owned()))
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
                    .set_send_op(
                        &params.child_id,
                        &params.command_id,
                        "send",
                        Some(session_id),
                        now,
                    )
                    .await?;
                let anchor_id = format!("{}:send", params.command_id);
                let fallback_ctx = CommandContext::system(CommandId(anchor_id.clone()), app);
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
                let run_id = self
                    .sessions
                    .session(app, &SessionId(session_id.to_owned()))
                    .await?
                    .and_then(|live| find_turn_run_id(&live, &anchor_id));
                Ok(("send", false, run_id))
            }
            Err(error) => {
                let _ = self
                    .store
                    .delete_send_op(&params.child_id, &params.command_id)
                    .await;
                Err(error)
            }
        }
    }

    pub async fn runner_turn_stop(
        &self,
        ctx: &CallContext,
        params: RemoteAgentTurnStopParams,
    ) -> Result<RemoteAgentTurnStopResult, BackendError> {
        let app = self.require_bridge(ctx, params.app.as_ref())?;
        validate_child_id(&params.child_id)?;
        let command_id = params
            .command_id
            .filter(|id| !id.trim().is_empty())
            .ok_or_else(|| {
                BackendError::new(
                    ErrorCode::BadRequest,
                    "remoteAgents.turn.stop requires commandId",
                )
                .with_reason("command_id_required")
            })?;
        if params.target_turn.is_none() && params.target_command_id.is_none() {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "remoteAgents.turn.stop requires targetTurn or targetCommandId",
            )
            .with_reason("untargeted_stop"));
        }
        let _prepare_guard = self.prepare_lock.lock().await;
        let now = self.clock.now_ms();
        let checkout = self.store.checkout_by_child(&params.child_id).await?;
        if let Some(rec) = &checkout
            && rec.app.is_some()
            && rec.app != Some(app)
        {
            return Err(BackendError::new(
                ErrorCode::NotFound,
                format!("remote child {} was not found on runner", params.child_id),
            ));
        }

        let (session_id, resolved_run_id) = if let Some(target_cmd) =
            params.target_command_id.as_deref()
        {
            let op = self.store.get_send_op(&params.child_id, target_cmd).await?;
            match op {
                None => {
                    let checkout_sid = checkout.as_ref().and_then(|c| c.session_id.clone());
                    let live = match &checkout_sid {
                        Some(sid) => self.sessions.session(app, &SessionId(sid.clone())).await?,
                        None => None,
                    };
                    if let Some(live) = &live
                        && let Some(run_id) = resolve_running_run_id(live, target_cmd)
                    {
                        return self
                            .cancel_runner_run(app, command_id, live.session.id.clone(), run_id)
                            .await;
                    }
                    let never_started = live
                        .as_ref()
                        .is_some_and(|live| latest_turn_anchor(&live.session).is_none());
                    let known_sid = if never_started {
                        None
                    } else {
                        checkout_sid.or_else(|| params.session_id.clone())
                    };
                    self.store
                        .record_cancelled_send_op(
                            &params.child_id,
                            target_cmd,
                            known_sid.as_deref(),
                            now,
                        )
                        .await?;
                    return Ok(RemoteAgentTurnStopResult {
                        session_id: known_sid.unwrap_or_default(),
                        stopped: false,
                    });
                }
                Some(op) if op.op == "cancelled" => {
                    return Ok(RemoteAgentTurnStopResult {
                        session_id: op.session_id.unwrap_or_default(),
                        stopped: false,
                    });
                }
                Some(op) => {
                    let sid = op
                        .session_id
                        .or_else(|| checkout.as_ref().and_then(|c| c.session_id.clone()))
                        .or(params.session_id)
                        .unwrap_or_default();
                    if sid.is_empty() {
                        return Ok(RemoteAgentTurnStopResult {
                            session_id: String::new(),
                            stopped: false,
                        });
                    }
                    let Some(live) = self.sessions.session(app, &SessionId(sid.clone())).await?
                    else {
                        return Ok(RemoteAgentTurnStopResult {
                            session_id: sid,
                            stopped: false,
                        });
                    };
                    let run_id = match op.op.as_str() {
                        "prepare" => resolve_running_run_id(&live, target_cmd).or_else(|| {
                            op.run_id
                                .as_deref()
                                .and_then(|r| resolve_running_run_id_by_run(&live, r))
                        }),
                        "send" => {
                            let anchor = format!("{target_cmd}:send");
                            resolve_running_run_id(&live, &anchor).or_else(|| {
                                op.run_id
                                    .as_deref()
                                    .and_then(|r| resolve_running_run_id_by_run(&live, r))
                            })
                        }
                        _ => op
                            .run_id
                            .as_deref()
                            .and_then(|r| resolve_running_run_id_by_run(&live, r)),
                    };
                    (sid, run_id)
                }
            }
        } else {
            let target_turn = params.target_turn.as_deref().unwrap_or_default();
            let rec = checkout.ok_or_else(|| {
                BackendError::new(
                    ErrorCode::NotFound,
                    format!("remote child {} was not found on runner", params.child_id),
                )
            })?;
            let sid = Self::require_runner_session_id(&rec, &params.child_id)?;
            let Some(live) = self.sessions.session(app, &SessionId(sid.clone())).await? else {
                return Ok(RemoteAgentTurnStopResult {
                    session_id: sid,
                    stopped: false,
                });
            };
            let run_id = resolve_running_run_id(&live, target_turn);
            (sid, run_id)
        };

        let Some(run_id) = resolved_run_id else {
            return Ok(RemoteAgentTurnStopResult {
                session_id,
                stopped: false,
            });
        };

        self.cancel_runner_run(app, command_id, session_id, run_id)
            .await
    }

    async fn cancel_runner_run(
        &self,
        app: minicode_protocol::AppId,
        command_id: String,
        session_id: String,
        run_id: String,
    ) -> Result<RemoteAgentTurnStopResult, BackendError> {
        let cancel_ctx = CommandContext::system(CommandId(command_id), app);
        let stopped = match self
            .sessions
            .command(
                SessionsCancel::NAME,
                json!({ "sessionId": session_id, "runId": run_id }),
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
