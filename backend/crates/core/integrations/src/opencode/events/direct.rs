use super::*;
use minicode_harness::api::{NativeAction, NativeAdmission, NativeAgentOperation};
use tokio::sync::oneshot;

pub(super) struct Input {
    child: String,
    result: oneshot::Sender<NativeAdmission>,
}

impl Stream {
    pub(crate) fn with_direct(mut self, supported: bool) -> Self {
        if supported && self.native_profile == NativeControlProfile::StopOnly {
            self.native_profile = NativeControlProfile::DirectConversation;
        }
        self
    }

    pub(crate) fn child_execution(&self, child: &str) -> Option<String> {
        self.natives.get(child).map(|native| native.key.clone())
    }

    pub(crate) fn disconnected_children(&self, active: &[String]) -> Vec<String> {
        active
            .iter()
            .filter(|child| {
                self.natives
                    .get(*child)
                    .is_some_and(|native| !native.continuous)
            })
            .cloned()
            .collect()
    }

    pub(crate) fn attach_active(&mut self, active: &[String], out: &mut Out) {
        for child in self.disconnected_children(active) {
            if self.natives[&child].state.live() {
                self.attach_child(&child, out);
            } else {
                self.recover_child(&child, None, out);
            }
        }
    }

    pub(crate) fn recover_child(&mut self, child: &str, start: Option<u64>, out: &mut Out) {
        let Some(native) = self
            .natives
            .get_mut(child)
            .filter(|native| !native.continuous)
        else {
            return;
        };
        let key = match start {
            Some(seq) if native.started.is_none_or(|last| seq > last) => {
                native.started = Some(seq);
                native.continuous = true;
                format!("{child}:execution:{seq}")
            }
            Some(seq)
                if native.started == Some(seq)
                    && native.state.live()
                    && (native.key == native.call
                        || native.key == format!("{child}:execution:{seq}")) =>
            {
                native.continuous = true;
                native.key.clone()
            }
            _ => format!("{child}:unverified:{}", self.gap),
        };
        if native.key != key {
            self.stopping.remove(&native.key);
            native.key = key;
        }
        self.attach_child(child, out);
    }

    fn attach_child(&mut self, child: &str, out: &mut Out) {
        let Some(native) = self.natives.get_mut(child) else {
            return;
        };
        native.state = NativeExecutionState::Running;
        self.subagents.insert(child.to_owned(), native.call.clone());
        self.background.insert(
            native.call.clone(),
            (
                native.name.clone().unwrap_or_else(|| "Subagent".into()),
                true,
            ),
        );
        self.sync_native(out);
        self.sync_background(out);
    }

    pub(crate) fn child_input(
        &mut self,
        op: &NativeAgentOperation,
        id: &str,
    ) -> Result<oneshot::Receiver<NativeAdmission>, NativeRefusal> {
        if self.native_profile != NativeControlProfile::DirectConversation {
            return Err(NativeRefusal::Unsupported);
        }
        let native = self
            .natives
            .get(&op.agent_key)
            .ok_or(NativeRefusal::Unavailable)?;
        self.direct_inputs
            .retain(|_, input| !input.result.is_closed());
        if !native.continuous
            || native.key != op.execution_key
            || native.state.live() != matches!(op.action, NativeAction::Steer { .. })
            || self.stopping.contains(&native.key)
            || self.direct_inputs.contains_key(id)
        {
            return Err(NativeRefusal::Stale);
        }
        let (result, receipt) = oneshot::channel();
        self.direct_inputs.insert(
            id.to_owned(),
            Input {
                child: op.agent_key.clone(),
                result,
            },
        );
        Ok(receipt)
    }

    pub(crate) fn forget_child_input(&mut self, id: &str) {
        self.direct_inputs.remove(id);
    }

    pub(super) fn child_event(&mut self, child: &str, kind: &str, props: &Value, out: &mut Out) {
        if self.native_profile != NativeControlProfile::DirectConversation {
            return;
        }
        if matches!(kind, "question.asked" | "permission.asked") && !self.execution_known {
            self.recover_child(child, None, out);
        }
        let Some(native) = self.natives.get_mut(child) else {
            return;
        };
        let seq = props.get("durableSeq").and_then(Value::as_u64);
        match kind {
            "session.inbox.delivered" | "session.inbox.cancelled" => {
                let Some(id) = props.get("inboxID").and_then(Value::as_str) else {
                    return;
                };
                if self
                    .direct_inputs
                    .get(id)
                    .is_none_or(|input| input.child != child)
                {
                    return;
                }
                let Some(input) = self.direct_inputs.remove(id) else {
                    return;
                };
                let result = if kind == "session.inbox.delivered" {
                    let in_period = native.state.live()
                        && native.continuous
                        && native
                            .started
                            .is_none_or(|start| seq.is_none_or(|delivery| delivery > start));
                    NativeAdmission::Delivered {
                        agent_key: input.child,
                        execution_key: in_period.then(|| native.key.clone()),
                    }
                } else {
                    NativeAdmission::Refused {
                        reason: NativeRefusal::Unavailable,
                        message: "OpenCode cancelled the message before delivery. Check the subagent before sending again.".into(),
                    }
                };
                let _ = input.result.send(result);
                return;
            }
            "session.execution.started" => {
                let Some(start) = seq else {
                    return;
                };
                if native.started.is_some_and(|last| last >= start) {
                    return;
                }
                let first_tool_start = native.state.live()
                    && native.key == native.call
                    && native.started.is_none()
                    && native.continuous;
                native.started = Some(start);
                native.continuous = true;
                if first_tool_start {
                    return;
                }
                self.stopping.remove(&native.key);
                self.native_requests
                    .retain(|_, request| request.child != child);
                native.key = format!("{child}:execution:{start}");
                self.attach_child(child, out);
                return;
            }
            "session.execution.interrupted" | "session.status" | "session.error" => {
                if seq
                    .zip(native.started)
                    .is_some_and(|(end, start)| end <= start)
                    || (kind == "session.status"
                        && props.pointer("/status/type").and_then(Value::as_str) != Some("idle"))
                {
                    return;
                }
                if !native.continuous {
                    native.continuous = true;
                    if native.key == native.call && native.state.live() {
                        native.key = format!("{child}:unverified:{}", self.gap);
                    }
                }
                if !native.state.live() || native.key == native.call {
                    return;
                }
                native.state = match kind {
                    "session.execution.interrupted" if self.stopping.contains(&native.key) => {
                        NativeExecutionState::Stopped
                    }
                    "session.execution.interrupted" => NativeExecutionState::Interrupted,
                    "session.error" => NativeExecutionState::Failed,
                    _ => NativeExecutionState::Settled,
                };
                self.native_requests
                    .retain(|_, request| request.child != child);
                self.background.remove(&native.call);
                if self.turn.is_none() {
                    self.forget_parts();
                }
            }
            _ => return,
        }
        self.sync_native(out);
        self.sync_background(out);
    }
}
