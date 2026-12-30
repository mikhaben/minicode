use serde_json::Value;

use super::{Core, ToolCall};
use crate::antigravity::acp::{self, str_field};
use minicode_harness::api::tool_preview::format_agent_type;
use minicode_harness::api::{HarnessEvent, TurnOutcome};

pub(super) fn is_child_call_id(call_id: &str, root_session: Option<&str>) -> bool {
    let Some((prefix, rest)) = call_id.split_once(':') else {
        return false;
    };
    !rest.is_empty()
        && uuid::Uuid::parse_str(prefix).is_ok()
        && root_session.is_none_or(|root| !prefix.eq_ignore_ascii_case(root))
}

fn is_subagent(update: &Value) -> bool {
    str_field(update, "name") == Some("invoke_subagent")
        || str_field(update, "title") == Some("Run invoke_subagent")
}

fn input_str<'a>(update: &'a Value, keys: &[&str]) -> Option<&'a str> {
    for container in ["rawInput", "args"] {
        let Some(obj) = update.get(container) else {
            continue;
        };
        for key in keys {
            if let Some(value) = str_field(obj, key).map(str::trim).filter(|s| !s.is_empty()) {
                return Some(value);
            }
        }
    }
    None
}

fn subagent_fields(update: &Value) -> (String, Option<String>, Option<String>) {
    let title = input_str(update, &["Role", "role"])
        .map(str::to_owned)
        .or_else(|| input_str(update, &["TypeName", "typeName"]).map(format_agent_type))
        .unwrap_or_else(|| "Subagent".to_owned());
    let prompt = input_str(update, &["Prompt", "prompt"]).map(str::to_owned);
    let model = input_str(update, &["Model", "model"])
        .filter(|value| !value.eq_ignore_ascii_case("inherit"))
        .map(str::to_owned);
    (title, prompt, model)
}

impl Core {
    pub(super) fn tool(&mut self, update: &Value) {
        let Some(call_id) = str_field(update, "toolCallId").map(str::to_owned) else {
            return;
        };
        if is_child_call_id(&call_id, self.session.as_deref()) {
            if self.turn.is_some() {
                self.ack();
            }
            return;
        }
        let status = str_field(update, "status").map(str::to_owned);
        let ended = matches!(status.as_deref(), Some("completed" | "failed"));
        let current = self.turn.as_ref().map(|turn| turn.seq);
        if let Some(call) = self
            .tools
            .get_mut(&call_id)
            .filter(|call| Some(call.turn) != current)
        {
            if call.started && !call.checklist && !call.subagent && !call.ended {
                call.ended = ended;
                self.tool_event(update, call_id, status, false, Vec::new());
            }
            return;
        }
        let Some(current) = current else {
            return;
        };
        let (checklist, subagent, started, prompt_sent) = {
            let call = self
                .tools
                .entry(call_id.clone())
                .or_insert_with(|| ToolCall::new(current));
            call.checklist |= acp::is_checklist(update);
            call.subagent |= is_subagent(update);
            let started = !std::mem::replace(&mut call.started, true);
            if call.subagent {
                if status.as_deref() == Some("failed") {
                    call.ended = true;
                }
            } else {
                call.ended |= ended;
            }
            (call.checklist, call.subagent, started, call.prompt_sent)
        };
        self.ack();
        self.flush_pending_warning();
        if checklist {
            if let Some(items) = acp::checklist_items(update) {
                self.event(HarnessEvent::TasksUpdated {
                    key: None,
                    explanation: None,
                    merge: false,
                    authoritative: true,
                    provider_session_id: None,
                    items,
                });
            }
            return;
        }
        self.end_message();
        self.end_reasoning();
        if subagent {
            self.subagent_event(update, call_id, status.as_deref(), started, prompt_sent);
            return;
        }
        self.tool_event(update, call_id, status, started, acp::tool_paths(update));
    }

    fn subagent_event(
        &mut self,
        update: &Value,
        call_id: String,
        status: Option<&str>,
        started: bool,
        prompt_sent: bool,
    ) {
        let (title, prompt, agent_model) = subagent_fields(update);
        if started {
            let initial_status = if status == Some("failed") {
                "failed"
            } else {
                "in_progress"
            };
            self.event(HarnessEvent::ToolStarted {
                call_id: call_id.clone(),
                title,
                kind: Some("agent".to_owned()),
                status: Some(initial_status.to_owned()),
                background: false,
                preview: None,
                paths: Vec::new(),
                agent_model,
            });
            if let Some(prompt) = prompt {
                if let Some(call) = self.tools.get_mut(&call_id) {
                    call.prompt_sent = true;
                }
                self.event(HarnessEvent::AgentPrompt { call_id, prompt });
            }
            return;
        }
        if !prompt_sent && let Some(prompt) = prompt {
            if let Some(call) = self.tools.get_mut(&call_id) {
                call.prompt_sent = true;
            }
            self.event(HarnessEvent::AgentPrompt {
                call_id: call_id.clone(),
                prompt,
            });
        }
        if status == Some("failed") {
            self.event(HarnessEvent::ToolUpdated {
                call_id,
                title: None,
                kind: Some("agent".to_owned()),
                status: Some("failed".to_owned()),
                detail: acp::tool_detail(update),
                preview: None,
                paths: Vec::new(),
                agent_model: None,
            });
        }
    }

    pub(super) fn settle_open_subagents(&mut self, seq: u64, outcome: &TurnOutcome) {
        let status = match outcome {
            TurnOutcome::Completed => "completed",
            TurnOutcome::Cancelled => "stopped",
            TurnOutcome::Failed { .. } | TurnOutcome::FailedBy { .. } => "failed",
        };
        let mut open: Vec<String> = self
            .tools
            .iter()
            .filter_map(|(id, call)| {
                (call.turn == seq && call.started && call.subagent && !call.ended)
                    .then(|| id.clone())
            })
            .collect();
        open.sort();
        for call_id in open {
            if let Some(call) = self.tools.get_mut(&call_id) {
                call.ended = true;
            }
            self.event(HarnessEvent::ToolUpdated {
                call_id,
                title: None,
                kind: Some("agent".to_owned()),
                status: Some(status.to_owned()),
                detail: None,
                preview: None,
                paths: Vec::new(),
                agent_model: None,
            });
        }
    }

    fn tool_event(
        &mut self,
        update: &Value,
        call_id: String,
        status: Option<String>,
        started: bool,
        paths: Vec<String>,
    ) {
        let title = str_field(update, "title").map(str::to_owned);
        let kind = str_field(update, "kind").map(str::to_owned);
        let preview = acp::tool_preview(update);
        let event = if started {
            HarnessEvent::ToolStarted {
                call_id,
                title: title.unwrap_or_else(|| "Tool".to_owned()),
                kind,
                status,
                background: false,
                preview,
                paths,
                agent_model: None,
            }
        } else {
            HarnessEvent::ToolUpdated {
                call_id,
                title,
                kind,
                status,
                detail: acp::tool_detail(update),
                preview,
                paths,
                agent_model: None,
            }
        };
        self.event(event);
    }
}
