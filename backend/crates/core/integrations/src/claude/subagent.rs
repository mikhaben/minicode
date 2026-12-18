use serde_json::Value;

use super::{tools, wire};
use minicode_harness::api::HarnessEvent;
use minicode_protocol::sessions::AgentStepKind;

pub(crate) struct Parent<'a> {
    pub call_id: &'a str,
    pub title: &'a str,
}

pub(crate) fn tool(parent: &Parent<'_>, id: &str, name: &str, input: &Value) -> Vec<HarnessEvent> {
    vec![
        running(parent),
        HarnessEvent::AgentStep {
            call_id: parent.call_id.into(),
            step_id: id.into(),
            kind: AgentStepKind::Tool,
            text: tools::title(name, input),
            tool_kind: Some(tools::kind(name)),
            status: Some("in_progress".into()),
            detail: None,
            preview: tools::preview(name, input, None),
            agent_name: None,
            agent_type: None,
        },
    ]
}

pub(crate) fn narration(parent: &Parent<'_>, rec: &Value, message: &str) -> Vec<HarnessEvent> {
    let mut events = Vec::new();
    if let Some(model) = rec.get("message").and_then(|m| wire::str_field(m, "model")) {
        events.push(HarnessEvent::ToolUpdated {
            call_id: parent.call_id.into(),
            title: None,
            kind: Some("agent".into()),
            status: None,
            detail: None,
            preview: None,
            paths: Vec::new(),
            agent_model: Some(model.into()),
        });
    }
    let message = wire::message_id(rec).unwrap_or(message);
    for (suffix, kind, text) in [
        (
            "thinking",
            AgentStepKind::Reasoning,
            wire::assistant_thinking(rec),
        ),
        ("text", AgentStepKind::Message, wire::assistant_text(rec)),
    ] {
        let text = text.trim();
        if !text.is_empty() {
            events.push(step(
                parent,
                format!("{message}:{suffix}"),
                kind,
                text.into(),
            ));
        }
    }
    events
}

pub(crate) fn results(parent: &Parent<'_>, rec: &Value) -> Vec<HarnessEvent> {
    wire::tool_results(rec)
        .into_iter()
        .map(|result| HarnessEvent::AgentStep {
            call_id: parent.call_id.into(),
            step_id: result.tool_use_id.into(),
            kind: AgentStepKind::Tool,
            text: String::new(),
            tool_kind: None,
            status: Some(
                if result.is_error {
                    "failed"
                } else {
                    "completed"
                }
                .into(),
            ),
            detail: (result.is_error && !result.text.is_empty()).then_some(result.text),
            preview: None,
            agent_name: None,
            agent_type: None,
        })
        .collect()
}

pub(crate) fn prompt(call_id: &str, input: &Value) -> Option<HarnessEvent> {
    Some(HarnessEvent::AgentPrompt {
        call_id: call_id.into(),
        prompt: wire::str_field(input, "prompt")?.into(),
    })
}

pub(crate) fn running(parent: &Parent<'_>) -> HarnessEvent {
    HarnessEvent::ToolUpdated {
        call_id: parent.call_id.into(),
        title: Some(parent.title.into()),
        kind: Some("agent".into()),
        status: Some("in_progress".into()),
        detail: None,
        preview: None,
        paths: Vec::new(),
        agent_model: None,
    }
}

pub(crate) fn step(
    parent: &Parent<'_>,
    step_id: String,
    kind: AgentStepKind,
    text: String,
) -> HarnessEvent {
    HarnessEvent::AgentStep {
        call_id: parent.call_id.into(),
        step_id,
        kind,
        text,
        tool_kind: None,
        status: None,
        detail: None,
        preview: None,
        agent_name: None,
        agent_type: None,
    }
}
