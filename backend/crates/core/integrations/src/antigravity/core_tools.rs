use serde_json::Value;

use super::{Core, ToolCall};
use crate::antigravity::acp::{self, str_field};
use minicode_harness::api::HarnessEvent;

impl Core {
    pub(super) fn tool(&mut self, update: &Value) {
        let Some(call_id) = str_field(update, "toolCallId").map(str::to_owned) else {
            return;
        };
        let status = str_field(update, "status").map(str::to_owned);
        let ended = matches!(status.as_deref(), Some("completed" | "failed"));
        let current = self.turn.as_ref().map(|turn| turn.seq);
        if let Some(call) = self
            .tools
            .get_mut(&call_id)
            .filter(|call| Some(call.turn) != current)
        {
            if call.started && !call.checklist && !call.ended {
                call.ended = ended;
                self.tool_event(update, call_id, status, false, Vec::new());
            }
            return;
        }
        let Some(current) = current else {
            return;
        };
        let call = self
            .tools
            .entry(call_id.clone())
            .or_insert_with(|| ToolCall::new(current));
        call.checklist |= acp::is_checklist(update);
        call.ended |= ended;
        let checklist = call.checklist;
        let started = !std::mem::replace(&mut call.started, true);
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
        self.tool_event(update, call_id, status, started, acp::tool_paths(update));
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
