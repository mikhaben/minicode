use super::*;

impl Core {
    pub(super) fn stream_event(&mut self, rec: &Value, subagent: bool, fx: &mut Effects) {
        let delta = wire::stream_delta(rec);
        if subagent {
            if let Some(StreamDelta::ToolStart(tool, _)) = delta {
                self.subagent_tool(rec, tool.id, tool.name, &tool.input, fx);
            }
            return;
        }
        if !self.settle.is_active() {
            return;
        }
        match delta {
            Some(StreamDelta::Text(text)) => {
                self.close_message(fx);
                self.turn.text.push_str(text);
                self.turn_event(HarnessEvent::MessageDelta { text: text.into() }, fx);
            }
            Some(StreamDelta::Thinking(text)) => {
                self.turn.reasoning.push_str(text);
                self.turn_event(HarnessEvent::ReasoningDelta { text: text.into() }, fx);
            }
            Some(StreamDelta::ToolStart(tool, index)) => {
                if let Some(index) = index {
                    self.turn.blocks.retain(|(at, _)| *at != index);
                    self.turn.blocks.push((index, tool.id.into()));
                }
                self.tool_started(tool.id, tool.name, tool.input, fx);
            }
            Some(StreamDelta::BlockStop(index)) => {
                let Some(id) = self.block_tool(index) else {
                    return;
                };
                self.turn.blocks.retain(|(_, open)| *open != id);
                let Some(tool) = self.turn.tool_mut(&id) else {
                    return;
                };
                tool.complete = true;
                let runs = Self::tool_status(&tool.name, true);
                if runs == Self::tool_status(&tool.name, false) {
                    return;
                }
                let updated = HarnessEvent::ToolUpdated {
                    call_id: id,
                    title: Some(tool.title.clone()),
                    kind: Some(tools::kind(&tool.name)),
                    status: Some(runs.into()),
                    detail: None,
                    preview: tools::preview(&tool.name, &tool.input, None),
                    paths: Vec::new(),
                    agent_model: None,
                };
                self.turn_event(updated, fx);
            }
            Some(StreamDelta::ToolInput(index, partial)) => {
                let Some(id) = self.block_tool(index) else {
                    return;
                };
                let Some(tool) = self.turn.tool_mut(&id) else {
                    return;
                };
                tool.partial.push_str(partial);
                if !tool.completion.push(partial) {
                    return;
                }
                #[cfg(test)]
                {
                    tool.parse_attempts += 1;
                }
                let Some(input) = serde_json::from_str::<Value>(&tool.partial)
                    .ok()
                    .filter(Value::is_object)
                else {
                    return;
                };
                tool.input = input.clone();
                tool.title = tools::title(&tool.name, &input);
                let (name, title) = (tool.name.clone(), tool.title.clone());
                let call = id.clone();
                self.turn_event(
                    HarnessEvent::ToolUpdated {
                        call_id: id,
                        title: Some(title),
                        kind: Some(tools::kind(&name)),
                        status: Some("pending".into()),
                        detail: Some(tools::summary(&name, &input)),
                        preview: tools::preview(&name, &input, None),
                        paths: Vec::new(),
                        agent_model: Self::agent_model(&name, &input),
                    },
                    fx,
                );
                self.task_list(&name, &input, fx);
                self.note_agent_call(&call, &name, &input, fx);
            }
            _ => {}
        }
    }

    pub(super) fn assistant(&mut self, rec: &Value, subagent: bool, fx: &mut Effects) {
        if subagent {
            let Some((call_id, title)) = self.subagent_parent(rec) else {
                return;
            };
            let fallback = match wire::message_id(rec) {
                Some(_) => String::new(),
                None => self.next_local_id(),
            };
            let parent = Parent {
                call_id: &call_id,
                title: &title,
            };
            let mut events = subagent::narration(&parent, rec, &fallback);
            for tool in wire::tool_uses(rec) {
                events.extend(subagent::tool(&parent, tool.id, tool.name, &tool.input));
            }
            agent_events(events, fx);
            return;
        }
        if !self.settle.is_active() {
            return;
        }
        if wire::is_authentication_error(rec) {
            self.turn.unauthorized = true;
            if wire::is_synthetic(rec) {
                return;
            }
        }
        if let Some(reason) = wire::assistant_unavailable(rec) {
            self.turn.unavailable = Some(reason);
        }
        if let Some(reason) = wire::account_block(rec) {
            self.turn.account_block = Some(reason);
        }
        if let Some(used) = limits::assistant_context(rec) {
            if let Some(probe) = &mut self.context_probe {
                probe.moved = true;
            }
            self.turn_event(
                HarnessEvent::Context {
                    used: Some(used),
                    window: None,
                },
                fx,
            );
        }
        let snapshot = wire::assistant_text(rec);
        if !snapshot.is_empty() {
            self.close_message(fx);
        }
        let extra = snapshot_remainder(&self.turn.text, &snapshot).to_owned();
        if !extra.is_empty() {
            self.turn.text.push_str(&extra);
            self.turn_event(HarnessEvent::MessageDelta { text: extra }, fx);
        }
        for tool in wire::tool_uses(rec) {
            if let Some(known) = self.turn.tool_mut(tool.id) {
                if known.input != tool.input {
                    known.input = tool.input.clone();
                    known.title = tools::title(tool.name, &tool.input);
                    let title = known.title.clone();
                    let status = Self::tool_status(tool.name, known.complete);
                    self.turn_event(
                        HarnessEvent::ToolUpdated {
                            call_id: tool.id.into(),
                            title: Some(title),
                            kind: Some(tools::kind(tool.name)),
                            status: Some(status.into()),
                            detail: None,
                            preview: tools::preview(tool.name, &tool.input, None),
                            paths: Vec::new(),
                            agent_model: Self::agent_model(tool.name, &tool.input),
                        },
                        fx,
                    );
                    self.task_list(tool.name, &tool.input, fx);
                    self.note_agent_call(tool.id, tool.name, &tool.input, fx);
                }
            } else {
                self.tool_started(tool.id, tool.name, tool.input.clone(), fx);
            }
        }
        self.turn.message_open = !snapshot.is_empty() || !self.turn.text.is_empty();
        self.turn.text.clear();
        self.turn.reasoning.clear();
    }

    pub(super) fn user(&mut self, rec: &Value, subagent: bool, now: Instant, fx: &mut Effects) {
        if subagent {
            if let Some((call_id, title)) = self.subagent_parent(rec) {
                let parent = Parent {
                    call_id: &call_id,
                    title: &title,
                };
                agent_events(subagent::results(&parent, rec), fx);
            }
            return;
        }
        if !self.settle.is_active() {
            return;
        }
        for result in wire::tool_results(rec) {
            self.turn
                .open_tools
                .retain(|open| open != result.tool_use_id);
            let Some(tool) = self.turn.tool(result.tool_use_id) else {
                continue;
            };
            let agent = tools::is_agent(&tool.name);
            if agent && self.settle.agent_backgrounded(result.tool_use_id) {
                continue;
            }
            let updated = HarnessEvent::ToolUpdated {
                call_id: tool.id.clone(),
                title: Some(tool.title.clone()),
                kind: Some(tools::kind(&tool.name)),
                status: Some(
                    if result.is_error {
                        "failed"
                    } else {
                        "completed"
                    }
                    .into(),
                ),
                detail: (!result.text.is_empty()).then(|| result.text.clone()),
                preview: tools::preview(&tool.name, &tool.input, Some(&result.text)),
                paths: Vec::new(),
                agent_model: None,
            };
            self.turn_event(updated, fx);
            if !result.is_error
                && let Some(list) = self.tasks.apply(&tool.name, &tool.input, &result.text)
            {
                self.turn_event(list, fx);
            }
            if agent && !result.is_error && !result.text.trim().is_empty() {
                self.turn_event(
                    HarnessEvent::AgentStep {
                        call_id: result.tool_use_id.into(),
                        step_id: format!("{}:report", result.tool_use_id),
                        kind: AgentStepKind::Message,
                        text: result.text.clone(),
                        tool_kind: None,
                        status: None,
                        detail: None,
                        preview: None,
                        agent_name: None,
                        agent_type: None,
                    },
                    fx,
                );
            }
            let done = if agent {
                self.settle.inline_agent_done(result.tool_use_id, now)
            } else {
                Vec::new()
            };
            if !done.is_empty() {
                self.sync_background(fx);
            }
            for (task_id, agent) in done {
                let ended = NativeExecutionState::Settled;
                fx.signals.push(native_agent(&task_id, &agent, ended));
            }
        }
    }

    pub(super) fn result(&mut self, rec: &Value, now: Instant, fx: &mut Effects) {
        if rec["origin"]["kind"] == "peer" {
            return;
        }
        if self.steered && !self.cancelled && wire::is_aborted(rec) {
            return;
        }
        self.steered = false;
        let outcome = match wire::result_outcome(rec) {
            TurnOutcome::Failed { message, .. } if self.turn.unauthorized => TurnOutcome::Failed {
                message,
                auth_required: true,
                unavailable: None,
            },
            TurnOutcome::Failed {
                message,
                auth_required,
                unavailable,
            } => TurnOutcome::Failed {
                message,
                auth_required,
                unavailable: self.turn.unavailable.or(unavailable),
            },
            outcome => outcome,
        };
        if !self.turn.compact && self.settle.is_active() {
            let main = limits::MainModel {
                init: self.init_model.as_deref(),
                response: self.response_model.as_deref(),
            };
            let (used, window) = limits::result_context(rec, main);
            let (shown, withheld) = if self.context_reported {
                (None, window)
            } else {
                (window, None)
            };
            if used.is_some() || shown.is_some() {
                self.turn_event(
                    HarnessEvent::Context {
                        used,
                        window: shown,
                    },
                    fx,
                );
            }
            fx.writes.extend(self.ask_context(withheld));
        }
        if let Some(metrics) = limits::turn_metrics(rec) {
            self.turn_event(HarnessEvent::TurnMetrics(metrics), fx);
        }
        let failed = rec.get("is_error") == Some(&Value::Bool(true))
            || matches!(outcome, TurnOutcome::Failed { .. });
        let limit = self
            .refused
            .take()
            .or_else(|| limits::is_usage_limit_result(rec).then(limits::Refusal::default));
        let limit_only = limit.is_some() && failed && wire::subtype(rec) == Some("success");
        let blocked = self
            .turn
            .account_block
            .filter(|_| failed && !self.cancelled && !self.turn.unauthorized);
        if let Some(reason) = blocked
            && !self.turn.limited
        {
            self.turn.limited = true;
            self.turn_event(HarnessEvent::AccountBlocked { reason }, fx);
        } else if let Some(limits::Refusal { resets_at, window }) = limit
            && failed
            && !self.cancelled
            && !self.turn.limited
        {
            self.turn.limited = true;
            self.turn_event(HarnessEvent::UsageLimited { resets_at, window }, fx);
        }
        let outcome = if limit_only {
            TurnOutcome::Completed
        } else {
            outcome
        };
        self.settle.result(outcome, now);
        self.background_rows(fx);
        self.settle.end_at_result();
    }

    pub(super) fn subagent_parent(&self, rec: &Value) -> Option<(String, String)> {
        self.agent_call(wire::str_field(rec, "parent_tool_use_id")?)
    }

    pub(super) fn agent_call(&self, id: &str) -> Option<(String, String)> {
        if let Some(tool) = self.turn.tool(id) {
            return tools::is_agent(&tool.name).then(|| (tool.id.clone(), tool.title.clone()));
        }
        self.settle
            .agents()
            .iter()
            .find(|(_, agent)| agent.backgrounded && agent.tool_use_id.as_deref() == Some(id))
            .map(|(_, agent)| (id.to_owned(), agent.description.clone()))
    }

    pub(super) fn subagent_tool(
        &mut self,
        rec: &Value,
        id: &str,
        name: &str,
        input: &Value,
        fx: &mut Effects,
    ) {
        let Some((call_id, title)) = self.subagent_parent(rec) else {
            return;
        };
        let parent = Parent {
            call_id: &call_id,
            title: &title,
        };
        agent_events(subagent::tool(&parent, id, name, input), fx);
    }

    pub(super) fn tool_progress(&mut self, progress: ToolProgress, fx: &mut Effects) {
        let call = self.agent_call(&progress.tool_use_id).or_else(|| {
            progress
                .parent_tool_use_id
                .as_deref()
                .and_then(|parent| self.agent_call(parent))
        });
        let Some((call_id, title)) = call else {
            return;
        };
        let parent = Parent {
            call_id: &call_id,
            title: &title,
        };
        let mut events = vec![subagent::running(&parent)];
        if let Some(name) = progress.tool_name {
            events.push(HarnessEvent::AgentStep {
                call_id: call_id.clone(),
                step_id: progress.tool_use_id,
                kind: AgentStepKind::Tool,
                text: name,
                tool_kind: None,
                status: Some("in_progress".into()),
                detail: None,
                preview: None,
                agent_name: None,
                agent_type: progress.subagent_type,
            });
        }
        agent_events(events, fx);
    }
}
