use super::*;

impl Stream {
    pub(crate) fn frame(&mut self, frame: &Value, out: &mut Out) {
        let kind = frame
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let empty = Value::Object(Map::new());
        let props = frame
            .get("properties")
            .filter(|p| p.is_object())
            .unwrap_or(&empty);
        if matches!(kind, "session.created" | "session.updated") {
            if let Some(info) = props.get("info")
                && let Some(id) = string(info, "id")
            {
                self.parents.insert(id, string(info, "parentID"));
            }
            return;
        }
        let session = event_session(frame);
        if session.as_deref() == Some(self.root.as_str())
            && let Some(turn) = self.turn.as_mut()
        {
            turn.heard = true;
            if matches!(turn.deadline, Some((_, Deadline::Stall))) {
                turn.deadline = None;
            }
        }
        if let Some(session) = session.filter(|session| *session != self.root) {
            if matches!(kind, "message.updated" | "message.part.updated") {
                self.subagent_event(&session, kind, props, out);
                return;
            }
            self.child_event(&session, kind, props, out);
            if !matches!(kind, "permission.asked" | "question.asked") {
                return;
            }
            match self.ancestry(&session) {
                Ancestry::Descendant => {}
                Ancestry::Unrelated => return,
                Ancestry::Unknown(missing) => {
                    out.lookups.push((missing, frame.clone()));
                    return;
                }
            }
        }
        if matches!(kind, "message.updated" | "message.part.updated") {
            self.proceeded(out);
        }
        match kind {
            "message.updated" => self.message_updated(props, out),
            "message.part.updated" => {
                if let Some(mut part) = props.get("part").and_then(Part::parse) {
                    if let Some(previous) = self.parts.get(&part.id)
                        && matches!(part.kind.as_str(), "text" | "reasoning")
                    {
                        if previous.ended && !part.ended {
                            return;
                        }
                        part.text = Some(
                            merge_text(
                                previous.text.as_deref(),
                                part.text.as_deref().unwrap_or_default(),
                            )
                            .0,
                        );
                    }
                    self.parts.insert(part.id.clone(), part.clone());
                    if self.role_for(&part) == Some(Role::Assistant) {
                        self.text(&part, out);
                    }
                    if part.kind == "tool" {
                        self.tool(&part, out);
                    }
                }
            }
            "permission.asked" => self.permission(event_session(frame).as_deref(), props, out),
            "question.asked" => self.question(event_session(frame).as_deref(), props, out),
            "session.status" => self.status(props, out),
            "session.execution.started" => match self.turn.as_mut() {
                Some(turn) => turn.ended = None,
                None => self.started_by_opencode(out),
            },
            "session.execution.interrupted" => self.end(Ending::Cancelled, out),
            "session.inbox.delivered" | "session.inbox.cancelled" => {
                if event_session(frame).as_deref() != Some(self.root.as_str()) {
                    return;
                }
                let Some(id) = string(props, "inboxID") else {
                    return;
                };
                let delivered = kind == "session.inbox.delivered";
                self.resolve_input(&id, if delivered { "started" } else { "cancelled" }, out);
                if let Some(turn) = self.turn.as_mut()
                    && turn.steers.remove(&id)
                {
                    turn.steer_requests.remove(&id);
                    if delivered {
                        turn.ended = None;
                    } else if turn.steers.is_empty()
                        && let Some(ending) = turn.ended.take()
                    {
                        self.end_turn(ending, out);
                    }
                }
            }
            "session.error" => {
                let kind = props.pointer("/error/type").and_then(Value::as_str);
                let message = session_error(props.get("error"));
                if self.turn.is_some() {
                    let ending = super::refusals::ending(kind, props.get("error"), message);
                    self.end(ending, out);
                } else {
                    tracing::warn!(
                        event = "harness.error_between_turns",
                        subsystem = "opencode",
                        outcome = "error",
                        error_kind = if kind == Some("provider.auth") {
                            "harness.unauthorized"
                        } else {
                            "harness.failed"
                        },
                    );
                }
            }
            "session.compacted" => self.emit(HarnessEvent::ContextUnknown, out),
            _ => {}
        }
    }

    pub(super) fn proceeded(&mut self, out: &mut Out) {
        if let Some(turn) = self.turn.as_mut().filter(|turn| turn.retrying) {
            turn.retrying = false;
            self.emit(HarnessEvent::RetryUpdated { text: None }, out);
        }
    }

    pub(super) fn started_by_opencode(&mut self, out: &mut Out) {
        let Some(settings) = self.last_settings.clone() else {
            return;
        };
        self.next_seq += 1;
        self.turn = Some(Turn::new(self.next_seq, TurnKind::Prompt, settings, true));
        out.signals.push(HarnessSignal::TurnStarted {
            wake: Wake {
                reason: WakeReason::Harness,
                summary: None,
            },
        });
        self.sync_background(out);
    }

    pub(super) fn ancestry(&self, session: &str) -> Ancestry {
        let mut visited = HashSet::new();
        let mut current = session.to_owned();
        loop {
            if current == self.root {
                return Ancestry::Descendant;
            }
            if !visited.insert(current.clone()) {
                return Ancestry::Unrelated;
            }
            match self.parents.get(&current) {
                None => return Ancestry::Unknown(current),
                Some(None) => return Ancestry::Unrelated,
                Some(Some(parent)) => current = parent.clone(),
            }
        }
    }

    pub(super) fn role_for(&self, part: &Part) -> Option<Role> {
        if let Some(role) = part.message.as_ref().and_then(|m| self.roles.get(m)) {
            return Some(*role);
        }
        matches!(part.kind.as_str(), "tool" | "text" | "reasoning").then_some(Role::Assistant)
    }

    pub(super) fn message_updated(&mut self, props: &Value, out: &mut Out) {
        let Some(info) = props.get("info") else {
            return;
        };
        let role = string(info, "role");
        let hidden =
            string(info, "agent").is_some_and(|agent| HIDDEN_AGENTS.contains(&agent.as_str()));
        let id = string(info, "id");
        if let Some(id) = &id {
            match role.as_deref() {
                Some("user") => {
                    self.roles.insert(id.clone(), Role::User);
                }
                Some("assistant") => {
                    let role = if hidden {
                        Role::Hidden
                    } else {
                        Role::Assistant
                    };
                    self.roles.insert(id.clone(), role);
                }
                _ => {}
            }
        }
        if role.as_deref() != Some("assistant") || hidden || self.turn.is_none() {
            return;
        }
        let metrics = turn_metrics(info);
        let aggregate = match (metrics, &id, self.turn.as_mut()) {
            (Some(metrics), Some(id), Some(turn)) => {
                turn.metrics.insert(id.clone(), metrics);
                aggregate_metrics(turn.metrics.values())
            }
            (Some(metrics), None, _) => Some(metrics),
            (None, _, Some(turn)) => aggregate_metrics(turn.metrics.values()),
            _ => None,
        };
        if let Some(aggregate) = aggregate {
            self.emit(HarnessEvent::TurnMetrics(aggregate), out);
        }
        if let Some(used) = context_used(info) {
            let window = match (string(info, "providerID"), string(info, "modelID")) {
                (Some(provider), Some(model)) => {
                    Some(self.windows.of(&format!("{provider}/{model}")).unwrap_or(0))
                }
                _ => None,
            };
            self.emit(
                HarnessEvent::Context {
                    used: Some(used),
                    window,
                },
                out,
            );
        }
    }

    pub(super) fn text(&mut self, part: &Part, out: &mut Out) {
        let Some(text) = &part.text else {
            return;
        };
        let (latest, delta) = merge_text(self.emitted.get(&part.id).map(String::as_str), text);
        self.emitted.insert(part.id.clone(), latest);
        self.delta(part, &delta, out);
    }

    pub(super) fn delta(&mut self, part: &Part, text: &str, out: &mut Out) {
        if text.is_empty() {
            return;
        }
        let text = text.to_owned();
        let event = if part.kind == "reasoning" {
            HarnessEvent::ReasoningDelta { text }
        } else {
            HarnessEvent::MessageDelta { text }
        };
        self.emit(event, out);
    }

    pub(super) fn tool(&mut self, part: &Part, out: &mut Out) {
        let call = part.call.clone().unwrap_or_else(|| part.id.clone());
        if child_session(part)
            .and_then(|child| self.natives.get(&child))
            .is_some_and(|native| native.call == call && native.key != call)
        {
            return;
        }
        if self.turn.is_none() {
            if self.background.contains_key(&call) && part.status() != "running" {
                let update = tool_update(part, &call);
                out.signals.push(HarnessSignal::Event(update));
                if let Some(child) = child_session(part) {
                    self.track_native(&child, &call, part, out);
                }
                self.background.remove(&call);
                self.sync_background(out);
                self.forget_parts();
            }
            return;
        }
        let name = part.tool.clone().unwrap_or_else(|| "tool".into());
        let kind = tool_kind(&name);
        let preview = tool_preview(part);
        let title = tool_title(part, preview.as_ref());
        let input = part.state.get("input").cloned().unwrap_or(Value::Null);
        if let Some(items) = todo_items(&name, &input) {
            self.emit(
                HarnessEvent::TasksUpdated {
                    key: None,
                    explanation: None,
                    merge: false,
                    authoritative: false,
                    provider_session_id: None,
                    items,
                },
                out,
            );
        }
        if let Some(turn) = self.turn.as_mut() {
            turn.tools.insert(call.clone());
        }
        let status = part.status().to_owned();
        let agent = kind == "agent";
        if status == "pending" {
            self.emit(
                HarnessEvent::ToolStarted {
                    call_id: call.clone(),
                    title,
                    kind: Some(kind),
                    status: Some(status),
                    background: false,
                    preview,
                    paths: Vec::new(),
                    agent_model: None,
                },
                out,
            );
        } else {
            if status == "running" && part.state.get("background") == Some(&Value::Bool(true)) {
                self.background.insert(call.clone(), (title, agent));
            } else {
                self.background.remove(&call);
            }
            self.emit(tool_update(part, &call), out);
        }
        if agent {
            self.track_subagent(&call, part, out);
        }
    }

    pub(super) fn track_native(&mut self, child: &str, call: &str, part: &Part, out: &mut Out) {
        let mut state = match part.status() {
            "completed" => NativeExecutionState::Settled,
            "error" => NativeExecutionState::Failed,
            _ => NativeExecutionState::Running,
        };
        if !state.live() && self.stopping.remove(call) {
            state = NativeExecutionState::Stopped;
        }
        if !state.live() && !self.natives.contains_key(child) {
            return;
        }
        let input = part.state.get("input");
        let field = |key: &str| input.and_then(|input| string(input, key));
        let native = self
            .natives
            .entry(child.to_owned())
            .or_insert_with(|| NativeChild {
                call: call.to_owned(),
                key: call.to_owned(),
                started: None,
                continuous: true,
                name: None,
                agent_type: None,
                state,
            });
        if native.call != call {
            native.call = call.to_owned();
            native.key = call.to_owned();
            native.started = None;
            native.continuous = true;
        }
        native.state = state;
        native.name = field("description").or(native.name.take());
        native.agent_type = field("agent").or(native.agent_type.take());
        self.sync_native(out);
    }

    pub(super) fn native_owner(&self, session: &str) -> Option<String> {
        let mut visited = HashSet::new();
        let mut current = session.to_owned();
        loop {
            if self.natives.get(&current).is_some_and(|n| n.state.live()) {
                return Some(current);
            }
            if current == self.root || !visited.insert(current.clone()) {
                return None;
            }
            current = self.parents.get(&current).cloned().flatten()?;
        }
    }

    pub(super) fn native_observation(
        &self,
        child: &str,
        native: &NativeChild,
    ) -> NativeAgentObservation {
        let interactions = self
            .native_requests
            .iter()
            .filter(|(_, request)| native.state.live() && request.child == child)
            .map(|(id, request)| NativeInteractionObservation {
                request_id: RequestId(id.clone()),
                kind: match request.pending {
                    Pending::Approval => NativeInteractionKind::Approval,
                    Pending::Question(..) => NativeInteractionKind::Question,
                },
                title: request.title.clone(),
                command: request.command.clone(),
                questions: match &request.pending {
                    Pending::Approval => Vec::new(),
                    Pending::Question(asked, _) => asked.clone(),
                },
            })
            .collect();
        NativeAgentObservation {
            key: child.to_owned(),
            parent_key: None,
            call_id: Some(native.call.clone()),
            name: native.name.clone(),
            agent_type: native.agent_type.clone(),
            model: self.subagent_models.get(child).cloned(),
            effort: None,
            profile: if native.continuous {
                self.native_profile
            } else {
                NativeControlProfile::ReadOnly
            },
            execution: Some(NativeExecutionObservation {
                key: native.key.clone(),
                state: if !native.continuous && native.state.live() {
                    NativeExecutionState::Unknown
                } else {
                    native.state
                },
            }),
            interactions,
        }
    }

    pub(super) fn sync_native(&mut self, out: &mut Out) {
        let observations: Vec<_> = self
            .natives
            .iter()
            .map(|(child, native)| self.native_observation(child, native))
            .collect();
        for observation in observations {
            let key = observation.key.clone();
            let execution = observation.execution.as_ref().map(|run| run.key.clone());
            let ended = !self.natives[&key].state.live();
            if self.native_sent.get(&key) != Some(&observation) {
                self.native_sent.insert(key.clone(), observation.clone());
                out.signals.push(HarnessSignal::NativeAgent(observation));
            }
            if ended {
                if let Some(execution) = execution {
                    self.stopping.remove(&execution);
                }
                if self.native_profile != NativeControlProfile::DirectConversation {
                    self.natives.remove(&key);
                    self.native_sent.remove(&key);
                }
                self.native_requests
                    .retain(|_, request| request.child != key);
            }
        }
    }

    pub(crate) fn stop_native(&mut self, child: &str, call: &str) -> Result<(), NativeRefusal> {
        if self
            .natives
            .get(child)
            .is_some_and(|native| !native.continuous)
        {
            return Err(NativeRefusal::Stale);
        }
        self.stop_background(child, call)
    }

    pub(crate) fn stop_background(&mut self, child: &str, call: &str) -> Result<(), NativeRefusal> {
        let Some(native) = self.natives.get(child) else {
            return Err(NativeRefusal::Unavailable);
        };
        if native.key != call || !native.state.live() || !self.stopping.insert(call.to_owned()) {
            return Err(NativeRefusal::Stale);
        }
        Ok(())
    }

    pub(crate) fn stop_refused(&mut self, call: &str) {
        self.stopping.remove(call);
    }

    pub(super) fn track_subagent(&mut self, call: &str, part: &Part, out: &mut Out) {
        if let Some(child) = child_session(part).filter(|child| *child != self.root) {
            self.bind(&child, call, out);
            self.track_native(&child, call, part, out);
        }
    }

    pub(super) fn bind(&mut self, child: &str, call: &str, out: &mut Out) {
        if self.subagents.get(child).map(String::as_str) == Some(call) {
            return;
        }
        self.subagents.insert(child.to_owned(), call.to_owned());
        if let Some(model) = self.subagent_models.get(child).cloned() {
            self.agent_model(call, model, out);
        }
        self.backlog_order.retain(|session| session != child);
        for part in self.backlog.remove(child).unwrap_or_default() {
            self.step(call, child, &part, out);
        }
    }

    pub(super) fn agent_model(&mut self, call: &str, model: String, out: &mut Out) {
        if !self.shows(call) {
            return;
        }
        self.emit_row(
            call,
            HarnessEvent::ToolUpdated {
                call_id: call.to_owned(),
                title: None,
                kind: Some("agent".into()),
                status: None,
                detail: None,
                preview: None,
                paths: Vec::new(),
                agent_model: Some(model),
            },
            out,
        );
    }

    pub(super) fn shows(&self, call: &str) -> bool {
        self.turn
            .as_ref()
            .is_some_and(|turn| turn.tools.contains(call))
            || self.background.contains_key(call)
    }

    pub(super) fn emit_row(&mut self, call: &str, event: HarnessEvent, out: &mut Out) {
        if self
            .turn
            .as_ref()
            .is_some_and(|turn| turn.tools.contains(call))
        {
            self.emit(event, out);
        } else {
            out.signals.push(HarnessSignal::Event(event));
        }
    }

    pub(super) fn subagent_event(
        &mut self,
        session: &str,
        kind: &str,
        props: &Value,
        out: &mut Out,
    ) {
        let mut visited = HashSet::new();
        let mut ancestor = Some(session.to_owned());
        loop {
            let Some(current) = ancestor else {
                return;
            };
            if current == self.root || self.subagents.contains_key(&current) {
                break;
            }
            if !visited.insert(current.clone()) {
                return;
            }
            ancestor = self.parents.get(&current).cloned().flatten();
        }
        if kind == "message.updated" {
            let Some(info) = props.get("info") else {
                return;
            };
            let role = string(info, "role");
            let hidden =
                string(info, "agent").is_some_and(|agent| HIDDEN_AGENTS.contains(&agent.as_str()));
            let direct =
                self.parents.get(session).cloned().flatten().as_deref() == Some(self.root.as_str());
            if role.as_deref() == Some("assistant")
                && !hidden
                && direct
                && let Some(model) = string(info, "modelID")
            {
                self.subagent_models
                    .insert(session.to_owned(), model.clone());
                if let Some(call) = self.subagents.get(session).cloned() {
                    self.agent_model(&call, model, out);
                }
                self.sync_native(out);
            }
            let Some(id) = string(info, "id") else {
                return;
            };
            let role = match role.as_deref() {
                Some("user") => Role::User,
                Some("assistant") if hidden => Role::Hidden,
                Some("assistant") => Role::Assistant,
                _ => return,
            };
            self.roles.insert(id.clone(), role);
            let parts: Vec<Part> = self
                .parts
                .values()
                .filter(|part| part.message.as_deref() == Some(id.as_str()))
                .cloned()
                .collect();
            for part in parts {
                self.mirror(session, part, out);
            }
            return;
        }
        let part = match kind {
            "message.part.updated" => props.get("part").and_then(Part::parse),
            _ => None,
        };
        let Some(part) = part else {
            return;
        };
        if self
            .parts
            .get(&part.id)
            .is_some_and(|previous| previous.ended && !part.ended)
        {
            return;
        }
        self.parts.insert(part.id.clone(), part.clone());
        self.mirror(session, part, out);
    }

    pub(super) fn mirror(&mut self, session: &str, part: Part, out: &mut Out) {
        if let Some(call) = self.subagents.get(session).cloned() {
            self.step(&call, session, &part, out);
            return;
        }
        if !matches!(part.kind.as_str(), "tool" | "text" | "reasoning") {
            return;
        }
        if !self.backlog.contains_key(session) {
            if self.backlog_order.len() >= SUBAGENT_BACKLOG_SESSIONS
                && let Some(oldest) = self.backlog_order.pop_front()
            {
                self.backlog.remove(&oldest);
                tracing::warn!(
                    event = "harness.backlog_dropped",
                    subsystem = "opencode",
                    outcome = "dropped",
                    error_kind = "limit.subagent_backlog_sessions",
                    max = SUBAGENT_BACKLOG_SESSIONS as u64,
                    asked_for = SUBAGENT_BACKLOG_SESSIONS as u64 + 1,
                );
            }
            self.backlog_order.push_back(session.to_owned());
        }
        let banked = self.backlog.entry(session.to_owned()).or_default();
        match banked.iter_mut().find(|known| known.id == part.id) {
            Some(known) => *known = part,
            None => banked.push_back(part),
        }
        if banked.len() > SUBAGENT_BACKLOG_PARTS {
            banked.pop_front();
            tracing::warn!(
                event = "harness.backlog_dropped",
                subsystem = "opencode",
                outcome = "dropped",
                error_kind = "limit.subagent_backlog_parts",
                max = SUBAGENT_BACKLOG_PARTS as u64,
                asked_for = SUBAGENT_BACKLOG_PARTS as u64 + 1,
            );
        }
    }
}
