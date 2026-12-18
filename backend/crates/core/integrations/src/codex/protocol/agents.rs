use super::*;

pub(super) fn sub_agent_activity(item: &Value, id: &str, completed: bool) -> HarnessEvent {
    let kind = str_field(item, "kind").unwrap_or_default().to_lowercase();
    let title = match agent_leaf(item) {
        Some(leaf) => format!("{} subagent", format_agent_type(leaf)),
        None => "Subagent".into(),
    };
    let agent = |updated: bool, status: &str, detail: Option<&str>| {
        tool_event(
            updated,
            Tool {
                id,
                title: Some(title.clone()),
                kind: "agent",
                status: Some(status.into()),
                detail: detail.map(str::to_owned),
                preview: None,
                paths: Vec::new(),
                agent_model: None,
            },
        )
    };
    match kind.as_str() {
        "interrupted" => agent(true, "failed", Some("Subagent interrupted.")),
        "interacted" => agent(completed, "in_progress", None),
        _ => agent(false, "in_progress", None),
    }
}

pub(super) fn collab_agent_tool_call(item: &Value, id: &str, completed: bool) -> HarnessEvent {
    let tool = str_field(item, "tool").unwrap_or_default();
    let receivers = receiver_threads(item);
    let fallback = match tool {
        "spawnAgent" => "Spawn subagent".to_owned(),
        "sendInput" => "Message subagent".into(),
        "resumeAgent" => "Resume subagent".into(),
        "wait" if receivers.len() > 1 => format!("Wait for {} subagents", receivers.len()),
        "wait" => "Wait for subagent".into(),
        "closeAgent" => "Close subagent".into(),
        _ => "Subagent".into(),
    };
    let title = match agent_brief(item) {
        Some(brief) if tool == "spawnAgent" => brief,
        _ => fallback,
    };
    let detail = collab_failure_detail(item);
    let failed = str_field(item, "status") == Some("failed") || detail.is_some();
    let spawns = tool == "spawnAgent" || tool == "resumeAgent";
    let settled = completed && (!spawns || failed);
    let status = match (settled, failed) {
        (true, true) => "failed",
        (true, false) => "completed",
        (false, _) => "in_progress",
    };
    tool_event(
        completed,
        Tool {
            id,
            title: Some(title),
            kind: match tool {
                "wait" => "wait",
                _ if spawns => "agent",
                _ => "other",
            },
            status: Some(status.into()),
            detail,
            preview: None,
            paths: Vec::new(),
            agent_model: str_field(item, "model")
                .filter(|_| spawns)
                .map(str::to_owned),
        },
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AgentState {
    pub thread: String,
    pub failed: bool,
    pub message: Option<String>,
}

pub(crate) fn subagent_states(item: &Value) -> Vec<AgentState> {
    let Some(states) = agent_states(item) else {
        return Vec::new();
    };
    states
        .iter()
        .filter_map(|(thread, state)| {
            let status = str_field(state, "status")
                .unwrap_or_default()
                .to_lowercase();
            if thread.is_empty() || !TERMINAL_AGENT_STATES.contains(&status.as_str()) {
                return None;
            }
            Some(AgentState {
                thread: thread.clone(),
                failed: FAILED_AGENT_STATES.contains(&status.as_str()),
                message: str_field(state, "message").map(|m| m.trim().to_owned()),
            })
        })
        .collect()
}

pub(crate) fn subagent_thread_ids(item: &Value) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    let mut add = |id: &str| {
        if !id.is_empty() && !ids.iter().any(|known| known == id) {
            ids.push(id.to_owned());
        }
    };
    for key in ["agentThreadId", "agent_thread_id"] {
        if let Some(id) = str_field(item, key) {
            add(id);
        }
    }
    for id in receiver_threads(item) {
        add(&id);
    }
    if let Some(states) = agent_states(item) {
        for id in states.keys() {
            add(id);
        }
    }
    ids
}

pub(crate) fn map_subagent_steps(call_id: &str, method: &str, params: &Value) -> Vec<HarnessEvent> {
    if method == "thread/started" {
        let model = params
            .get("thread")
            .and_then(|thread| str_field(thread, "model"));
        return model
            .map(|model| HarnessEvent::ToolUpdated {
                call_id: call_id.to_owned(),
                title: None,
                kind: Some("agent".into()),
                status: None,
                detail: None,
                preview: None,
                paths: Vec::new(),
                agent_model: Some(model.to_owned()),
            })
            .into_iter()
            .collect();
    }
    if method != "item/started" && method != "item/completed" {
        return Vec::new();
    }
    let Some(item_id) = params.get("item").and_then(|item| str_field(item, "id")) else {
        return Vec::new();
    };
    let mut steps = Vec::new();
    for event in map_notification(method, params).events {
        let (step_id, kind, text, tool_kind, status, detail, preview) = match event {
            HarnessEvent::ToolStarted {
                call_id: step_id,
                title,
                kind,
                status,
                preview,
                ..
            } => (
                step_id,
                AgentStepKind::Tool,
                title,
                kind,
                status,
                None,
                preview,
            ),
            HarnessEvent::ToolUpdated {
                call_id: step_id,
                title,
                kind,
                status,
                detail,
                preview,
                ..
            } => {
                let detail = detail.filter(|_| status.as_deref() == Some("failed"));
                let text = title.unwrap_or_default();
                (
                    step_id,
                    AgentStepKind::Tool,
                    text,
                    kind,
                    status,
                    detail,
                    preview,
                )
            }
            HarnessEvent::MessageDelta { text } | HarnessEvent::MessageSnapshot { text } => (
                format!("{item_id}:text"),
                AgentStepKind::Message,
                text,
                None,
                None,
                None,
                None,
            ),
            HarnessEvent::ReasoningDelta { text } | HarnessEvent::ReasoningSnapshot { text } => (
                format!("{item_id}:reasoning"),
                AgentStepKind::Reasoning,
                text,
                None,
                None,
                None,
                None,
            ),
            _ => continue,
        };
        steps.push(HarnessEvent::AgentStep {
            call_id: call_id.to_owned(),
            step_id,
            kind,
            text,
            tool_kind,
            status,
            detail,
            preview,
            agent_name: None,
            agent_type: None,
        });
    }
    steps
}

pub(super) fn receiver_threads(item: &Value) -> Vec<String> {
    item.get("receiverThreadIds")
        .or_else(|| item.get("receiver_thread_ids"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect()
}

pub(super) fn agent_states(item: &Value) -> Option<&Map<String, Value>> {
    item.get("agentsStates")
        .and_then(Value::as_object)
        .or_else(|| item.get("agents_states").and_then(Value::as_object))
}

pub(super) fn agent_leaf(item: &Value) -> Option<&str> {
    str_field(item, "agentPath")
        .or_else(|| str_field(item, "agent_path"))?
        .split(['/', '\\'])
        .rfind(|part| !part.is_empty())
}

pub(super) fn agent_brief(item: &Value) -> Option<String> {
    if let Some(leaf) = agent_leaf(item) {
        return Some(format!("{} subagent", format_agent_type(leaf)));
    }
    let line = str_field(item, "prompt")?
        .split('\n')
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    if line.chars().count() <= BRIEF_CHARS {
        return Some(line.to_owned());
    }
    let mut cut: String = line.chars().take(BRIEF_CHARS - 1).collect();
    cut.push('…');
    Some(cut)
}

pub(super) fn collab_failure_detail(item: &Value) -> Option<String> {
    let mut errors: Vec<String> = Vec::new();
    for state in agent_states(item).into_iter().flat_map(Map::values) {
        let status = str_field(state, "status")
            .unwrap_or_default()
            .to_lowercase();
        if matches!(status.as_str(), "errored" | "notfound" | "not_found") {
            let message = str_field(state, "message")
                .unwrap_or("Subagent failed.")
                .to_owned();
            if !errors.contains(&message) {
                errors.push(message);
            }
        }
    }
    if !errors.is_empty() {
        return Some(errors.join("\n"));
    }
    (str_field(item, "status") == Some("failed")).then(|| "Subagent operation failed.".into())
}
