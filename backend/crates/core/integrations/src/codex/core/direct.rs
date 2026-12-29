use super::*;
use minicode_harness::api::{NativeAction, NativeAdmission, NativeAgentOperation, NativeRefusal};
use minicode_harness::shared::jsonrpc::{RpcClient, RpcError};
use tokio::sync::oneshot;

pub(super) struct Pending {
    thread: String,
    turn: Option<String>,
    request: Option<u64>,
    receipt: oneshot::Sender<NativeAdmission>,
}

fn refused(reason: NativeRefusal, message: impl Into<String>) -> NativeAdmission {
    NativeAdmission::Refused {
        reason,
        message: message.into(),
    }
}

impl Core {
    pub(in crate::codex) fn direct_message(
        &mut self,
        rpc: &RpcClient,
        op: &NativeAgentOperation,
    ) -> Result<oneshot::Receiver<NativeAdmission>, NativeAdmission> {
        let thread = op.agent_key.as_str();
        if self.exited || self.stopping.is_some() {
            return Err(refused(
                NativeRefusal::Unavailable,
                "The session is stopping or has ended.",
            ));
        }
        let Some(child) = self
            .subagents
            .addressed(thread)
            .filter(|child| child.direct)
        else {
            return Err(refused(
                NativeRefusal::Unsupported,
                "Codex offers no direct input to this subagent.",
            ));
        };
        let start = matches!(op.action, NativeAction::Start { .. });
        if !child
            .turn
            .as_ref()
            .is_some_and(|(key, state)| key == &op.execution_key && state.live() != start)
            || (!start
                && self
                    .stopped_children
                    .contains_key(&(thread.to_owned(), op.execution_key.clone())))
        {
            return Err(refused(
                NativeRefusal::Stale,
                "The subagent's turn changed. Check its current run.",
            ));
        }
        let (method, text) = match &op.action {
            NativeAction::Start { text } => ("turn/start", text),
            NativeAction::Steer { text } => ("turn/steer", text),
            NativeAction::Stop => unreachable!(),
        };
        let mut params = json!({"threadId":thread,"clientUserMessageId":op.operation_id,"input":[{"type":"text","text":text}]});
        if !start {
            params["expectedTurnId"] = json!(op.execution_key);
        }
        let request = rpc
            .call_in_order(method, params)
            .map_err(|error| refused(NativeRefusal::Unavailable, error.to_string()))?;
        if start && self.suppress_wake {
            self.subagents.permit_start(thread);
        }
        let (receipt, rx) = oneshot::channel();
        self.direct.insert(
            op.operation_id.clone(),
            Pending {
                thread: thread.to_owned(),
                turn: (!start).then(|| op.execution_key.clone()),
                request: Some(request),
                receipt,
            },
        );
        Ok(rx)
    }

    pub(in crate::codex) fn input_reply(
        &mut self,
        request: u64,
        result: Result<Value, RpcError>,
        fx: &mut Effects,
    ) {
        let Some((id, pending)) = self
            .direct
            .iter_mut()
            .find(|(_, p)| p.request == Some(request))
        else {
            self.inputs.reply(request, result, fx);
            return;
        };
        let id = id.clone();
        match result {
            Ok(reply) => {
                pending.request = None;
                if pending.turn.is_none() {
                    pending.turn = protocol::turn_id(&reply).map(str::to_owned);
                }
                if let Some(turn) = &pending.turn
                    && self
                        .subagents
                        .addressed(&pending.thread)
                        .and_then(|c| c.turn.as_ref())
                        .is_some_and(|(key, state)| key == turn && !state.live())
                {
                    self.forget_message(&id);
                }
            }
            Err(RpcError::Remote {
                code: Some(-32602..=-32600),
                message,
                ..
            }) => {
                let reason = if pending.turn.is_some() {
                    NativeRefusal::Stale
                } else {
                    NativeRefusal::Unavailable
                };
                if let Some(pending) = self.direct.remove(&id) {
                    if pending.turn.is_none() {
                        self.subagents.revoke(&pending.thread);
                    }
                    let _ = pending.receipt.send(refused(reason, message));
                }
            }
            Err(_) => self.forget_message(&id),
        }
    }

    pub(super) fn record_direct(&mut self, thread: &str, turn: &str, id: &str) {
        if self
            .direct
            .get(id)
            .is_some_and(|p| p.thread == thread && p.turn.as_deref().is_none_or(|t| t == turn))
            && let Some(pending) = self.direct.remove(id)
        {
            let _ = pending.receipt.send(NativeAdmission::Delivered {
                agent_key: pending.thread,
                execution_key: Some(turn.into()),
            });
        }
    }

    pub(super) fn direct_ended(&mut self, thread: &str, turn: &str) {
        self.direct.retain(|_, p| {
            p.request.is_some() || p.thread != thread || p.turn.as_deref() != Some(turn)
        });
    }

    pub(in crate::codex) fn forget_message(&mut self, id: &str) {
        if let Some(pending) = self.direct.remove(id)
            && self.subagents.running_turn(&pending.thread).is_none()
        {
            self.subagents.revoke(&pending.thread);
        }
    }
}
