use super::*;

impl Core {
    pub(super) fn prose_frame(&mut self, kind: &str, frame: &Value) {
        let assistant = frame
            .get("message")
            .is_some_and(|message| str_field(message, "role") == Some("assistant"));
        if kind == "message_start"
            && assistant
            && let Some(turn) = self.turn.as_mut()
        {
            turn.prose.clear();
            turn.message_open = true;
        }
        if let Some(delta) = protocol::assistant_delta(frame) {
            let event = &frame["assistantMessageEvent"];
            let index = event
                .get("contentIndex")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let (text, reasoning) = match delta {
                Delta::Text(text) => (text, false),
                Delta::Thinking(text) => (text, true),
            };
            self.prose(index, reasoning, text, false);
        }
        if kind == "message_update" {
            let event = &frame["assistantMessageEvent"];
            let reasoning = match str_field(event, "type") {
                Some("text_end") => Some(false),
                Some("thinking_end") => Some(true),
                _ => None,
            };
            if let Some(reasoning) = reasoning {
                let index = event
                    .get("contentIndex")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                if let Some(text) =
                    str_field(event, "content").or_else(|| str_field(event, "thinking"))
                {
                    self.prose(index, reasoning, text, true);
                }
            }
        }
        if kind == "message_end" && assistant {
            if let Some(content) = frame.pointer("/message/content").and_then(Value::as_array) {
                for (index, part) in content.iter().enumerate() {
                    let (text, reasoning) = match str_field(part, "type") {
                        Some("text") => (str_field(part, "text"), false),
                        Some("thinking") => (str_field(part, "thinking"), true),
                        _ => continue,
                    };
                    if let Some(text) = text {
                        self.prose(index as u64, reasoning, text, true);
                    }
                }
            }
            if let Some(turn) = self.turn.as_mut()
                && std::mem::take(&mut turn.message_open)
            {
                self.turn_event(HarnessEvent::MessageCompleted);
                self.turn_event(HarnessEvent::ReasoningCompleted);
            }
            if let Some(turn) = self.turn.as_mut() {
                turn.prose.clear();
            }
        }
    }

    pub(super) fn prose(&mut self, index: u64, reasoning: bool, text: &str, snapshot: bool) {
        let Some(turn) = self.turn.as_mut() else {
            return;
        };
        let previous = turn.prose.entry((index, reasoning)).or_default();
        let delta = if snapshot {
            text.strip_prefix(previous.as_str())
                .unwrap_or_default()
                .to_owned()
        } else {
            text.to_owned()
        };
        if delta.is_empty() {
            return;
        }
        previous.push_str(&delta);
        turn.message_open = true;
        self.turn_event(if reasoning {
            HarnessEvent::ReasoningDelta { text: delta }
        } else {
            HarnessEvent::MessageDelta { text: delta }
        });
    }

    pub(super) fn upsert_tool(
        &mut self,
        id: &str,
        name: &str,
        input: Map<String, Value>,
        index: Option<i64>,
    ) {
        let Some(turn) = self.turn.as_mut() else {
            return;
        };
        if let Some(index) = index.filter(|index| *index >= 0) {
            turn.tool_index.insert(index, id.to_owned());
        }
        if turn.tools.contains_key(id) {
            if !input.is_empty() {
                self.update_tool(id, &input);
            }
            return;
        }
        let title = tools::title(name, &input);
        let event = HarnessEvent::ToolStarted {
            call_id: id.to_owned(),
            title: title.clone(),
            kind: Some(tools::call_kind(name, &input)),
            status: Some("pending".into()),
            background: false,
            preview: tools::preview(name, &input, None),
            paths: Vec::new(),
            agent_model: None,
        };
        let tasks = tools::task_list(name, &input);
        turn.tools.insert(
            id.to_owned(),
            Tool {
                name: name.to_owned(),
                input,
                partial: String::new(),
                title,
                finished: false,
            },
        );
        self.turn_event(event);
        self.task_list(tasks);
    }

    pub(super) fn update_tool(&mut self, id: &str, input: &Map<String, Value>) {
        let Some(tool) = self.turn.as_mut().and_then(|turn| turn.tools.get_mut(id)) else {
            return;
        };
        protocol::merge_tool_input(&mut tool.input, input);
        tool.title = tools::title(&tool.name, &tool.input);
        let event = HarnessEvent::ToolUpdated {
            call_id: id.to_owned(),
            title: Some(tool.title.clone()),
            kind: Some(tools::call_kind(&tool.name, &tool.input)),
            status: Some("pending".into()),
            detail: Some(tools::summary(&tool.name, &tool.input)),
            preview: tools::preview(&tool.name, &tool.input, None),
            paths: Vec::new(),
            agent_model: None,
        };
        let tasks = tools::task_list(&tool.name, &tool.input);
        self.turn_event(event);
        self.task_list(tasks);
    }

    pub(super) fn task_list(&mut self, items: Option<Vec<minicode_protocol::sessions::TaskItem>>) {
        if let Some(items) = items {
            self.turn_event(HarnessEvent::TasksUpdated {
                key: None,
                explanation: None,
                merge: false,
                authoritative: false,
                provider_session_id: None,
                items,
            });
        }
    }

    pub(super) fn tool_delta(&mut self, index: i64, delta: &str) {
        let Some(turn) = self.turn.as_mut() else {
            return;
        };
        let Some(id) = turn.tool_index.get(&index).cloned() else {
            return;
        };
        let Some(tool) = turn.tools.get_mut(&id) else {
            return;
        };
        tool.partial.push_str(delta);
        if let Some(parsed) = protocol::try_parse_json_record(&tool.partial) {
            self.update_tool(&id, &parsed);
        }
    }

    pub(super) fn tool_event(
        &self,
        id: &str,
        status: &str,
        output: Option<&str>,
    ) -> Option<HarnessEvent> {
        let tool = self.turn.as_ref()?.tools.get(id)?;
        Some(HarnessEvent::ToolUpdated {
            call_id: id.to_owned(),
            title: Some(tool.title.clone()),
            kind: Some(tools::call_kind(&tool.name, &tool.input)),
            status: Some(status.into()),
            detail: output.map(str::to_owned),
            preview: tools::preview(&tool.name, &tool.input, output),
            paths: Vec::new(),
            agent_model: None,
        })
    }

    pub(super) fn tool_running(&mut self, id: &str, output: Option<&str>) {
        if let Some(event) = self.tool_event(id, "running", output) {
            self.turn_event(event);
        }
    }

    pub(super) fn tool_progress(
        &mut self,
        id: &str,
        output: Option<String>,
        input: &Map<String, Value>,
        partial: Option<&Value>,
    ) {
        let Some(tool) = self
            .turn
            .as_mut()
            .and_then(|turn| turn.tools.get_mut(id))
            .filter(|tool| !tool.finished)
        else {
            return;
        };
        if !input.is_empty() {
            protocol::merge_tool_input(&mut tool.input, input);
            tool.title = tools::title(&tool.name, &tool.input);
        }
        let agent = tools::is_agent(&tool.name, &tool.input);
        let tool_input = tool.input.clone();
        self.tool_running(id, output.as_deref());
        if agent {
            for event in subagent_events(id, &tool_input, partial, false, false) {
                self.turn_event(event);
            }
        }
    }

    pub(super) fn tool_end(
        &mut self,
        id: &str,
        output: Option<String>,
        is_error: bool,
        result: Option<&Value>,
    ) {
        let Some(tool) = self.turn.as_mut().and_then(|turn| turn.tools.get_mut(id)) else {
            return;
        };
        tool.finished = true;
        let agent = tools::is_agent(&tool.name, &tool.input);
        let tool_input = tool.input.clone();
        let status = if is_error { "failed" } else { "completed" };
        if let Some(event) = self.tool_event(id, status, output.as_deref()) {
            self.turn_event(event);
        }
        if agent {
            for event in subagent_events(id, &tool_input, result, true, is_error) {
                self.turn_event(event);
            }
            let background = (!is_error)
                .then(|| background_launch(id, &tool_input, result))
                .flatten();
            if !is_error
                && tool_input.get("async") == Some(&Value::Bool(true))
                && background.is_none()
            {
                self.unknown_execution = true;
            }
            if let Some(background) = background {
                self.turn_event(HarnessEvent::ToolStarted {
                    call_id: background.call_id.clone(),
                    title: background.title.clone(),
                    kind: Some("agent".into()),
                    status: Some("in_progress".into()),
                    background: true,
                    preview: None,
                    paths: Vec::new(),
                    agent_model: background.model.clone(),
                });
                self.native(&background, NativeExecutionState::Running);
                self.background_subagents
                    .insert(background.run_id.clone(), background);
                self.background_subagents_updated();
            }
        }
    }

    pub(super) fn ui_request(
        &mut self,
        request: UiRequest,
        timeout: Option<Duration>,
        fx: &mut Effects,
    ) {
        let Some(id) = request.reply_id().map(str::to_owned) else {
            if let UiRequest::Show { title: Some(_) } = &request {
                let text = request.title();
                if !text.trim().is_empty() && !self.muted {
                    self.turn_event(HarnessEvent::Status { text });
                }
            }
            return;
        };
        if self.muted || !self.live() {
            fx.writes.push(request.response(false, None));
            return;
        }
        let request_id = RequestId(id.clone());
        let title = request.title();
        let auto_resolve_at = timeout.map(|after| {
            let ms = i64::try_from(after.as_millis()).unwrap_or(i64::MAX);
            now_ms().saturating_add(ms)
        });
        let event = match &request {
            UiRequest::Confirm { .. } => HarnessEvent::ApprovalRequested {
                request_id,
                title,
                kind: Some("other".into()),
                call_id: None,
                preview: None,
            },
            UiRequest::Select { options, .. } => {
                question(request_id, title, false, options, auto_resolve_at)
            }
            UiRequest::Text { .. } => question(request_id, title, true, &[], auto_resolve_at),
            UiRequest::Show { .. } => return,
        };
        if let Some(after) = timeout {
            fx.tasks.push(Task::DialogTimeout {
                id: id.clone(),
                after,
            });
        }
        self.waiting.insert(id, request);
        self.turn_event(event);
    }
}
