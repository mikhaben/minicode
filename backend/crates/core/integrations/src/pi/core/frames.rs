use super::*;

impl Core {
    pub(crate) fn frame(&mut self, frame: &Value, fx: &mut Effects) {
        self.activity_generation = self.activity_generation.wrapping_add(1);
        if let Some((op, reply)) = super::super::gates::checkpoint(frame) {
            fx.tasks.push(Task::Gate { op, reply });
        } else if let Some(request) = protocol::parse_ui_request(frame) {
            self.ui_request(request, protocol::dialog_timeout(frame), fx);
            return;
        }
        if let Some(level) = protocol::thinking_level_changed(frame) {
            self.thinking = Some(level.to_owned());
            return;
        }
        let kind = protocol::kind(frame).unwrap_or_default();
        match kind {
            "compaction_start" => self.compacting = true,
            "compaction_end" => self.compacting = false,
            _ => {}
        }
        if kind == "compaction_end" && frame.get("result").is_some_and(|result| !result.is_null()) {
            let after = frame
                .get("result")
                .and_then(|result| protocol::count_field(result, "estimatedTokensAfter"))
                .filter(|n| *n > 0);
            if self.manual_compacting.is_none()
                && let Some(used) = after
            {
                self.push(HarnessSignal::Event(HarnessEvent::Context {
                    used: Some(used),
                    window: self.context_window,
                }));
            }
            self.objectives_generation += 1;
            let derived = self
                .objectives
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .derive();
            if let Some(signal) = derived {
                self.push(signal);
            }
        }
        if kind == "message_end"
            && frame
                .get("message")
                .is_some_and(|message| str_field(message, "role") == Some("assistant"))
        {
            self.wrote = true;
        }
        if kind == "message_start" {
            self.steer_started(frame);
        }
        let self_started = kind == "agent_start" && self.turn.is_none();
        if self_started && self.suppress_wake {
            tracing::info!(event = "harness.wake_suppressed", subsystem = "pi");
            fx.tasks.push(Task::Abort);
            return;
        }
        if self.muted {
            return;
        }
        if self_started {
            self.begin(false);
            self.push(HarnessSignal::TurnStarted {
                wake: Wake {
                    reason: WakeReason::Harness,
                    summary: None,
                },
            });
        }
        if self.background_subagent_message(kind, frame) {
            return;
        }
        if self.background_stop_message(kind, frame) {
            return;
        }
        self.agent_frame(kind, frame, fx);
    }

    pub(super) fn background_stop_message(&mut self, kind: &str, frame: &Value) -> bool {
        let Some(message) = frame.get("message") else {
            return false;
        };
        let Some(update) = background_stop_result(message) else {
            return false;
        };
        if kind != "message_start" {
            return true;
        }
        let Some(pending) = self.pending_background_stop.as_mut() else {
            return true;
        };
        match pending.request_id.as_deref() {
            None if update.outcome.is_none() => pending.request_id = Some(update.request_id),
            Some(request_id) if request_id == update.request_id && update.outcome.is_some() => {
                pending.outcome = update.outcome;
            }
            _ => {}
        }
        true
    }

    pub(super) fn background_subagent_message(&mut self, kind: &str, frame: &Value) -> bool {
        let Some(message) = frame.get("message") else {
            return false;
        };
        let Some((completions, content)) = background_completions(message) else {
            return false;
        };
        if kind != "message_start" {
            return true;
        }
        let one = completions.len() == 1;
        let mut changed = false;
        for completion in completions {
            let Some(agent) = self.background_subagents.remove(&completion.run_id) else {
                continue;
            };
            changed = true;
            let state = match completion.status.as_str() {
                "completed" => NativeExecutionState::Settled,
                "stopped" => NativeExecutionState::Stopped,
                "paused" => NativeExecutionState::Interrupted,
                _ => NativeExecutionState::Failed,
            };
            self.native(&agent, state);
            self.durable_event(HarnessEvent::ToolUpdated {
                call_id: agent.call_id,
                title: Some(agent.title),
                kind: Some("agent".into()),
                status: Some(completion.status),
                detail: (one && !content.trim().is_empty()).then(|| content.clone()),
                preview: None,
                paths: Vec::new(),
                agent_model: agent.model,
            });
        }
        if changed {
            self.background_subagents_updated();
        }
        true
    }

    pub(super) fn background_subagents_updated(&mut self) {
        let tasks: Vec<String> = self
            .background_subagents
            .values()
            .map(|agent| agent.title.clone())
            .collect();
        let agents = tasks.len();
        self.durable_event(HarnessEvent::BackgroundUpdated { tasks, agents });
    }

    pub(super) fn agent_frame(&mut self, kind: &str, frame: &Value, fx: &mut Effects) {
        if matches!(
            kind,
            "agent_start" | "compaction_start" | "auto_retry_start"
        ) {
            self.invalidate_idle();
        }
        if matches!(kind, "agent_start" | "auto_retry_start")
            && let Some(turn) = self.turn.as_mut()
        {
            turn.saw_activity = true;
        }
        let compact_turn = self.turn.as_ref().is_some_and(|turn| turn.compact);
        match kind {
            "compaction_start" if compact_turn => {
                fx.acked = self.turn.as_ref().map(|turn| turn.seq);
            }
            "compaction_end" => {
                if frame.get("willRetry") == Some(&Value::Bool(true))
                    && let Some(turn) = self.turn.as_mut()
                {
                    turn.error = None;
                    turn.failure = None;
                }
                if self.turn.as_ref().is_some_and(|turn| {
                    turn.settle_when_idle || turn.settling || !turn.saw_activity
                }) {
                    self.settle(fx);
                }
            }
            "auto_retry_start" | "auto_retry_end" => {
                if let Some(turn) = self.turn.as_mut() {
                    turn.retrying = kind == "auto_retry_start";
                    if kind == "auto_retry_end" {
                        if frame.get("success") == Some(&Value::Bool(true)) {
                            turn.error = None;
                            turn.failure = None;
                            turn.unavailable = None;
                        } else if frame.get("success") == Some(&Value::Bool(false)) {
                            turn.unavailable = Some(FallbackReason::Overloaded);
                            turn.error = Some(
                                str_field(frame, "finalError")
                                    .unwrap_or("Pi auto-retry failed")
                                    .to_owned(),
                            );
                        }
                    }
                }
            }
            _ => {}
        }
        if let Some(text) = protocol::status(frame) {
            self.turn_event(HarnessEvent::Status { text });
        }
        if let Some(error) = protocol::turn_error(frame)
            && let Some(turn) = self.turn.as_mut()
        {
            turn.error = Some(error);
        }
        if let Some((used, window)) = protocol::context_from_usage(frame, self.context_window)
            && let context = (used.filter(|used| *used > 0), window)
            && context != (None, None)
            && let Some(turn) = self.turn.as_mut()
            && turn.sent_context.replace(context) != Some(context)
        {
            let (used, window) = context;
            self.turn_event(HarnessEvent::Context { used, window });
        }
        if let Some(turn) = self.turn.as_mut()
            && let Some(metrics) = turn.spent.add(frame)
            && turn.sent_metrics.as_ref() != Some(&metrics)
        {
            turn.sent_metrics = Some(metrics.clone());
            self.turn_event(HarnessEvent::TurnMetrics(metrics));
        }
        self.prose_frame(kind, frame);
        if let Some((id, name, index)) = protocol::tool_call_start(frame) {
            self.upsert_tool(id, name, Map::new(), Some(index));
        }
        if let Some((index, delta)) = protocol::tool_call_delta(frame) {
            self.tool_delta(index, delta);
        }
        if let Some((id, name, input)) = protocol::tool_call_end(frame) {
            self.upsert_tool(id, name, input, None);
        }
        if let Some((id, name, input)) = protocol::tool_execution_start(frame) {
            self.upsert_tool(id, name, input, None);
            self.tool_running(id, None);
        }
        if let Some((id, output, input)) = protocol::tool_execution_update(frame) {
            self.tool_progress(id, output, &input, frame.get("partialResult"));
        }
        if let Some((id, output, is_error)) = protocol::tool_execution_end(frame) {
            self.tool_end(id, output, is_error, frame.get("result"));
        }
        if kind == "agent_settled" {
            if let Some(turn) = self.turn.as_mut() {
                turn.aborted = frame.get("aborted") == Some(&Value::Bool(true));
            }
            self.flush_error();
            self.settle(fx);
            return;
        }
        match protocol::agent_end_will_retry(frame) {
            Some(true) => {}
            Some(false) => {
                let retrying = self.turn.as_ref().is_some_and(|turn| turn.retrying);
                if !self.compacting && !retrying {
                    self.flush_error();
                    self.settle(fx);
                }
            }
            None => {}
        }
    }

    pub(super) fn flush_error(&mut self) {
        if let Some(turn) = self.turn.as_mut()
            && let Some(error) = turn.error.take()
        {
            turn.failure = Some(if error.is_empty() {
                "Pi turn failed".into()
            } else {
                error
            });
        }
    }

    pub(super) fn settle(&mut self, fx: &mut Effects) {
        let Some(turn) = self.turn.as_mut() else {
            return;
        };
        if turn.compact || turn.cancelled {
            return;
        }
        if turn.settling {
            turn.resettle = true;
            return;
        }
        turn.settling = true;
        let seq = turn.seq;
        fx.tasks.push(Task::ConfirmIdle {
            seq,
            generation: turn.generation,
        });
    }
}
