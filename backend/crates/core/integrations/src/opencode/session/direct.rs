use super::super::api::REQUEST_TIMEOUT;
use super::*;

#[async_trait]
impl NativeAgentControl for OpenCodeSession {
    async fn execute(&self, op: NativeAgentOperation) -> NativeAdmission {
        if let NativeAction::Start { text } | NativeAction::Steer { text } = &op.action {
            return self.shared.child_message(&op, text).await;
        }
        let shared = &self.shared;
        if !shared.client.native_stop_supported() {
            return NativeAdmission::Refused {
                reason: NativeRefusal::Unsupported,
                message: "this OpenCode version has no qualified subagent Stop".into(),
            };
        }
        {
            let mut core = shared.core();
            let taken = if core.exited || shared.stop.is_cancelled() {
                Err(NativeRefusal::Unavailable)
            } else {
                core.stream.stop_native(&op.agent_key, &op.execution_key)
            };
            if let Err(reason) = taken {
                let message = match reason {
                    NativeRefusal::Stale => "the subagent no longer runs that task",
                    _ => "OpenCode no longer runs that subagent",
                };
                return NativeAdmission::Refused {
                    reason,
                    message: message.into(),
                };
            }
        }
        match shared.client.abort(&op.agent_key).await {
            Ok(true) => NativeAdmission::Accepted,
            Ok(false) => {
                shared.core().stream.stop_refused(&op.execution_key);
                NativeAdmission::Refused {
                    reason: NativeRefusal::Stale,
                    message: "OpenCode reported no active execution to interrupt.".into(),
                }
            }
            Err(error) if is_definite(&error) => {
                shared.core().stream.stop_refused(&op.execution_key);
                NativeAdmission::Refused {
                    reason: NativeRefusal::Unavailable,
                    message: format!("OpenCode didn't take the Stop: {}", describe(&error)),
                }
            }
            Err(error) => NativeAdmission::Uncertain {
                message: format!("OpenCode didn't answer the Stop: {}", describe(&error)),
            },
        }
    }
}

impl Shared {
    async fn child_message(&self, op: &NativeAgentOperation, text: &str) -> NativeAdmission {
        let id = format!("msg_minicode_native_{}", hex::encode(&op.operation_id));
        let input = {
            let mut core = self.core();
            if core.exited || self.stop.is_cancelled() {
                Err(NativeRefusal::Unavailable)
            } else {
                core.stream.child_input(op, &id)
            }
        };
        let mut receipt = match input {
            Ok(receipt) => receipt,
            Err(reason) => {
                return NativeAdmission::Refused {
                    reason,
                    message: "Check the current subagent run before sending this message.".into(),
                };
            }
        };
        let child = &op.agent_key;
        let uncertain = || NativeAdmission::Uncertain {
            message: "OpenCode did not confirm delivery. Check the subagent before sending again."
                .into(),
        };
        let result = async {
            match self.client.child_prompt(child, &id, text).await {
                Ok(()) => {
                    tokio::time::sleep(REQUEST_TIMEOUT).await;
                }
                Err(HttpError::Status {
                    status: 400 | 401 | 403 | 404 | 422,
                    ..
                }) => {
                    return NativeAdmission::Refused {
                        reason: NativeRefusal::Unavailable,
                        message: "OpenCode refused the message. Check the subagent permissions."
                            .into(),
                    };
                }
                Err(_) => {}
            }
            if self.client.child_delivered(child, &id).await {
                NativeAdmission::Delivered {
                    agent_key: child.clone(),
                    execution_key: None,
                }
            } else {
                uncertain()
            }
        };
        let admission = tokio::select! {
            biased;
            answer=&mut receipt=>return answer.unwrap_or_else(|_|uncertain()),
            ()=self.stop.cancelled()=>uncertain(),
            answer=result=>answer,
        };
        self.core().stream.forget_child_input(&id);
        receipt.try_recv().unwrap_or(admission)
    }
}
