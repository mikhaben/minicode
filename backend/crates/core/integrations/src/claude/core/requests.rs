use super::*;

impl Core {
    pub(super) fn control_request(&mut self, request: ControlRequest, fx: &mut Effects) {
        let id = request.request_id.clone();
        if request.subtype == "hook_callback" {
            let op = gates::hook_op(request.callback_id.as_deref().unwrap_or(""), &request.input);
            fx.gates.push(Gate {
                op,
                reply: wire::control_response(&id, json!({})),
            });
            return;
        }
        if !request.asks_permission() {
            fx.writes.push(wire::control_response(&id, json!({})));
            return;
        }
        let tool = request.tool_name.as_deref().unwrap_or("tool");
        let respond = |decision: PermissionDecision| {
            wire::control_response(&id, wire::permission_result(&decision, &request.input))
        };
        let denied = |fx: &mut Effects| {
            let reply = respond(PermissionDecision::Deny { message: None });
            let op = match &request.tool_use_id {
                Some(call_id) => GateOp::Closed {
                    call_id: call_id.clone(),
                    end: CallEnd::Denied,
                },
                None => GateOp::None,
            };
            fx.gates.push(Gate { op, reply });
        };
        if self.cancelled || self.muted {
            denied(fx);
            return;
        }
        if !self.settle.is_active() {
            denied(fx);
            tracing::debug!(
                event = "harness.permission_denied",
                subsystem = "claude",
                outcome = "no_turn",
                tool_call_id = request.tool_use_id.as_deref(),
            );
            return;
        }
        if tool == questions::ASK_USER_QUESTION {
            let parsed = match questions::parse(&request.input) {
                Ok(parsed) => parsed,
                Err(message) => {
                    fx.writes.push(respond(PermissionDecision::Deny {
                        message: Some(message.clone()),
                    }));
                    self.turn_event(
                        HarnessEvent::Error {
                            message,
                            continues: true,
                            auth_required: false,
                            unavailable: None,
                        },
                        fx,
                    );
                    return;
                }
            };
            let asked = HarnessEvent::QuestionAsked {
                request_id: RequestId(id.clone()),
                title: Some(questions::title(&parsed)),
                questions: parsed,
                call_id: request.tool_use_id.clone(),
                auto_resolve_at: None,
            };
            self.questions.push(Question {
                id,
                input: request.input,
                asked,
            });
            let mut out = Vec::new();
            self.show_next_question(&mut out);
            self.extend_turn(out, fx);
            return;
        }
        let status = if self.full_access {
            "in_progress"
        } else {
            "pending"
        };
        if let Some(call_id) = &request.tool_use_id {
            self.known_tool_input(tool, &request.input, call_id, status, fx);
        }
        if self.full_access {
            fx.writes.push(respond(PermissionDecision::Allow));
            return;
        }
        self.turn_event(
            HarnessEvent::ApprovalRequested {
                request_id: RequestId(id.clone()),
                title: tools::title(tool, &request.input),
                kind: Some(tools::kind(tool)),
                call_id: request.tool_use_id.clone(),
                preview: minicode_harness::api::tool_preview::approval_preview(
                    tools::preview(tool, &request.input, None),
                    (tool == "Bash")
                        .then(|| {
                            request
                                .input
                                .get("command")
                                .and_then(Value::as_str)
                                .map(str::to_owned)
                        })
                        .flatten(),
                ),
            },
            fx,
        );
        self.approvals.push(Approval {
            id,
            input: request.input,
            call_id: request.tool_use_id,
        });
    }

    pub(super) fn known_tool_input(
        &mut self,
        name: &str,
        input: &Value,
        call_id: &str,
        status: &str,
        fx: &mut Effects,
    ) {
        if input.as_object().is_none_or(Map::is_empty) {
            return;
        }
        let title = tools::title(name, input);
        if let Some(tool) = self.turn.tool_mut(call_id) {
            tool.input = input.clone();
            tool.title = title.clone();
        }
        self.turn_event(
            HarnessEvent::ToolUpdated {
                call_id: call_id.into(),
                title: Some(title),
                kind: Some(tools::kind(name)),
                status: Some(status.into()),
                detail: None,
                preview: tools::preview(name, input, None),
                paths: Vec::new(),
                agent_model: None,
            },
            fx,
        );
    }

    pub(super) fn allowed_tool(&self, call_id: &str) -> Option<HarnessEvent> {
        if !self.turn.open_tools.iter().any(|open| open == call_id) {
            return None;
        }
        let tool = self.turn.tool(call_id)?;
        Some(HarnessEvent::ToolUpdated {
            call_id: tool.id.clone(),
            title: Some(tool.title.clone()),
            kind: Some(tools::kind(&tool.name)),
            status: Some("in_progress".into()),
            detail: None,
            preview: tools::preview(&tool.name, &tool.input, None),
            paths: Vec::new(),
            agent_model: None,
        })
    }

    pub(super) fn task_list(&self, name: &str, input: &Value, fx: &mut Effects) {
        if !tools::is_task_list_tool(name) {
            return;
        }
        if let Some(items) = wire::todo_items(input) {
            self.turn_event(
                HarnessEvent::TasksUpdated {
                    key: None,
                    explanation: None,
                    merge: false,
                    authoritative: false,
                    provider_session_id: None,
                    items,
                },
                fx,
            );
        }
    }

    pub(super) fn note_agent_call(
        &mut self,
        id: &str,
        name: &str,
        input: &Value,
        fx: &mut Effects,
    ) {
        if tools::is_agent(name) {
            self.agent_efforts
                .insert(id.to_owned(), self.efforts.of_call(input));
            fx.signals.extend(subagent::prompt(id, input).map(event));
        }
    }

    pub(super) fn call_effort(&self, id: Option<&str>) -> Option<String> {
        id.and_then(|id| self.agent_efforts.get(id).cloned().flatten())
    }

    pub(super) fn agent_model(name: &str, input: &Value) -> Option<String> {
        tools::is_agent(name)
            .then(|| wire::str_field(input, "model").map(String::from))
            .flatten()
    }

    pub(super) fn tool_status(name: &str, complete: bool) -> &'static str {
        if tools::is_agent(name) || (complete && name != questions::ASK_USER_QUESTION) {
            "in_progress"
        } else {
            "pending"
        }
    }

    pub(super) fn tool_started(&mut self, id: &str, name: &str, input: Value, fx: &mut Effects) {
        let title = tools::title(name, &input);
        self.turn_event(
            HarnessEvent::ToolStarted {
                call_id: id.into(),
                title: title.clone(),
                kind: Some(tools::kind(name)),
                status: Some(Self::tool_status(name, false).into()),
                background: false,
                preview: tools::preview(name, &input, None),
                paths: Vec::new(),
                agent_model: Self::agent_model(name, &input),
            },
            fx,
        );
        self.task_list(name, &input, fx);
        self.note_agent_call(id, name, &input, fx);
        let tool = Tool {
            id: id.into(),
            name: name.into(),
            input,
            partial: String::new(),
            completion: InputCompletion::default(),
            #[cfg(test)]
            parse_attempts: 0,
            title,
            complete: false,
        };
        match self.turn.tool_mut(id) {
            Some(known) => *known = tool,
            None => self.turn.tools.push(tool),
        }
        if !self.turn.open_tools.iter().any(|open| open == id) {
            self.turn.open_tools.push(id.into());
        }
    }

    pub(crate) fn steer_priority(&self) -> &'static str {
        if self.turn.open_tools.is_empty() {
            "now"
        } else {
            "next"
        }
    }

    pub(super) fn close_message(&mut self, fx: &mut Effects) {
        if std::mem::take(&mut self.turn.message_open) {
            self.turn_event(HarnessEvent::MessageCompleted, fx);
        }
    }

    pub(super) fn block_tool(&self, index: Option<u64>) -> Option<String> {
        let index = index?;
        self.turn
            .blocks
            .iter()
            .find(|(at, _)| *at == index)
            .map(|(_, id)| id.clone())
    }
}
