use serde_json::{Value, json};

use super::Core;
use crate::antigravity::acp::{self, str_field};
use minicode_display::tool_title::is_weak_tool_title;
use minicode_harness::api::tool_preview::{extract_tool_preview, format_agent_type};
use minicode_harness::api::{HarnessEvent, HarnessSignal, TurnOutcome};
use minicode_protocol::sessions::ToolPreview;

#[derive(Debug)]
pub(super) struct ToolCall {
    pub turn: u64,
    pub checklist: bool,
    pub subagent: bool,
    pub prompt_sent: bool,
    pub started: bool,
    pub ended: bool,
    pub turn_settled: bool,
}

impl ToolCall {
    pub(super) fn new(turn: u64) -> Self {
        Self {
            turn,
            checklist: false,
            subagent: false,
            prompt_sent: false,
            started: false,
            ended: false,
            turn_settled: false,
        }
    }
}

struct NormalizedTool {
    title: Option<String>,
    kind: Option<String>,
    preview: Option<ToolPreview>,
    suppress_preview: bool,
}

pub(super) fn is_child_call_id(call_id: &str, root_session: Option<&str>) -> bool {
    let Some((prefix, rest)) = call_id.split_once(':') else {
        return false;
    };
    !rest.is_empty()
        && uuid::Uuid::parse_str(prefix).is_ok()
        && root_session.is_none_or(|root| !prefix.eq_ignore_ascii_case(root))
}

fn tool_name(update: &Value) -> Option<&str> {
    str_field(update, "name")
        .or_else(|| str_field(update, "title").and_then(|title| title.strip_prefix("Run ")))
        .map(str::trim)
        .filter(|name| !name.is_empty())
}

fn is_subagent(update: &Value) -> bool {
    tool_name(update) == Some("invoke_subagent")
}

fn input_value<'a>(update: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    for container in ["rawInput", "args"] {
        let Some(obj) = update.get(container) else {
            continue;
        };
        for key in keys {
            if let Some(value) = obj.get(*key).filter(|v| !v.is_null()) {
                return Some(value);
            }
        }
    }
    None
}

fn input_str<'a>(update: &'a Value, keys: &[&str]) -> Option<&'a str> {
    input_value(update, keys)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn input_u64(update: &Value, keys: &[&str]) -> Option<u64> {
    match input_value(update, keys)? {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn short_task_id(task_id: &str) -> &str {
    task_id
        .rsplit_once('/')
        .map_or(task_id, |(_, tail)| tail)
        .trim()
}

fn normalize_tool(update: &Value) -> NormalizedTool {
    let name = tool_name(update);
    let raw_title = str_field(update, "title").map(str::to_owned);
    let raw_kind = str_field(update, "kind").map(str::to_owned);
    match name {
        Some("manage_task") => {
            let task = input_str(update, &["TaskId", "taskId", "task_id"]).map(short_task_id);
            let title = match input_str(update, &["Action", "action"])
                .map(str::to_ascii_lowercase)
                .as_deref()
            {
                Some("list") => "List tasks".to_owned(),
                Some("status") => match task {
                    Some(id) => format!("Check {id}"),
                    None => "Check task".to_owned(),
                },
                Some("kill") => match task {
                    Some(id) => format!("Stop {id}"),
                    None => "Stop task".to_owned(),
                },
                Some("send_input") => match task {
                    Some(id) => format!("Send input to {id}"),
                    None => "Send task input".to_owned(),
                },
                _ => "Manage task".to_owned(),
            };
            return NormalizedTool {
                title: Some(title),
                kind: Some("execute".to_owned()),
                preview: None,
                suppress_preview: true,
            };
        }
        Some("schedule") => {
            let (kind, title) = if let Some(secs) =
                input_u64(update, &["DurationSeconds", "durationSeconds"])
            {
                ("wait", format!("Wait {secs}s"))
            } else if let Some(cron) = input_str(update, &["CronExpression", "cronExpression"]) {
                ("schedule", format!("Schedule {cron}"))
            } else {
                ("schedule", "Schedule".to_owned())
            };
            return NormalizedTool {
                title: Some(title),
                kind: Some(kind.to_owned()),
                preview: None,
                suppress_preview: true,
            };
        }
        Some("call_mcp_tool") => {
            let server = input_str(update, &["ServerName", "serverName", "server"]);
            let tool = input_str(update, &["ToolName", "toolName", "tool"]);
            let title = match (server, tool) {
                (Some(s), Some(t)) => format!("{s}:{t}"),
                (None, Some(t)) => t.to_owned(),
                (Some(s), None) => format!("{s}:tool"),
                (None, None) => "MCP tool".to_owned(),
            };
            let preview =
                input_value(update, &["Arguments", "arguments", "args"]).and_then(|args| {
                    let shape = json!({ "title": title, "kind": "mcp", "rawInput": args });
                    extract_tool_preview(&shape, &shape)
                });
            return NormalizedTool {
                title: Some(title),
                kind: Some("mcp".to_owned()),
                preview,
                suppress_preview: true,
            };
        }
        Some(mcp) if mcp.starts_with("mcp_") => {
            let rest = &mcp["mcp_".len()..];
            let title = match rest.split_once('_') {
                Some((server, tool)) if !server.is_empty() && !tool.is_empty() => {
                    format!("{server}:{tool}")
                }
                _ => rest.to_owned(),
            };
            return NormalizedTool {
                title: Some(title),
                kind: Some("mcp".to_owned()),
                preview: acp::tool_preview(update),
                suppress_preview: false,
            };
        }
        Some("search_web") => {
            let kind = match raw_kind.as_deref() {
                None | Some("other") => Some("web".to_owned()),
                _ => raw_kind,
            };
            return NormalizedTool {
                title: raw_title,
                kind,
                preview: acp::tool_preview(update),
                suppress_preview: false,
            };
        }
        _ => {}
    }

    let weak_title = raw_title
        .as_deref()
        .is_none_or(|t| is_weak_tool_title(t) || t.eq_ignore_ascii_case("Run run_command"));
    let title = if weak_title {
        input_str(
            update,
            &["toolSummary", "summary", "CommandLine", "command"],
        )
        .map(str::to_owned)
        .or(raw_title)
    } else {
        raw_title
    };
    NormalizedTool {
        title,
        kind: raw_kind,
        preview: acp::tool_preview(update),
        suppress_preview: false,
    }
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
        let detail = acp::tool_detail(update);
        let ended = matches!(status.as_deref(), Some("completed" | "failed"));
        let current = self.turn.as_ref().map(|turn| turn.seq);
        if let Some(call) = self
            .tools
            .get_mut(&call_id)
            .filter(|call| Some(call.turn) != current)
        {
            if call.started && !call.checklist && !call.subagent && !call.ended {
                let emit_status = if call.turn_settled && !ended {
                    None
                } else {
                    status
                };
                call.ended = ended;
                if emit_status.is_some() || detail.is_some() {
                    self.tool_event(
                        update,
                        call_id,
                        emit_status,
                        false,
                        false,
                        Vec::new(),
                        detail,
                    );
                }
            }
            return;
        }
        let Some(current) = current else {
            return;
        };
        let norm = normalize_tool(update);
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
        let paths = if norm.suppress_preview {
            Vec::new()
        } else {
            acp::tool_paths(update)
        };
        self.tool_event_normalized(call_id, norm, status, started, false, paths, detail);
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

    pub(super) fn report_idle(&mut self) {
        self.outbox.push(HarnessSignal::ExecutionState {
            running: Vec::new(),
            agents: Vec::new(),
            known: true,
        });
    }

    pub(super) fn settle_open_tools(&mut self, seq: u64, outcome: &TurnOutcome) {
        let status = match outcome {
            TurnOutcome::Completed => "completed",
            TurnOutcome::Cancelled => "cancelled",
            TurnOutcome::Failed { .. } | TurnOutcome::FailedBy { .. } => "failed",
        };
        let mut open: Vec<(String, bool)> = self
            .tools
            .iter()
            .filter_map(|(id, call)| {
                let candidate = call.turn == seq
                    && call.started
                    && !call.checklist
                    && !call.ended
                    && !call.turn_settled;
                candidate.then(|| (id.clone(), call.subagent))
            })
            .collect();
        open.sort_by(|a, b| a.0.cmp(&b.0));
        for (call_id, subagent) in open {
            if let Some(call) = self.tools.get_mut(&call_id) {
                call.turn_settled = true;
                if subagent {
                    call.ended = true;
                }
            }
            self.event(HarnessEvent::ToolUpdated {
                call_id,
                title: None,
                kind: subagent.then(|| "agent".to_owned()),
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
        background: bool,
        paths: Vec<String>,
        detail: Option<String>,
    ) {
        let norm = normalize_tool(update);
        self.tool_event_normalized(call_id, norm, status, started, background, paths, detail);
    }

    #[allow(clippy::too_many_arguments)]
    fn tool_event_normalized(
        &mut self,
        call_id: String,
        norm: NormalizedTool,
        status: Option<String>,
        started: bool,
        background: bool,
        paths: Vec<String>,
        detail: Option<String>,
    ) {
        let event = if started {
            HarnessEvent::ToolStarted {
                call_id,
                title: norm.title.unwrap_or_else(|| "Tool".to_owned()),
                kind: norm.kind,
                status,
                background,
                preview: norm.preview,
                paths,
                agent_model: None,
            }
        } else {
            HarnessEvent::ToolUpdated {
                call_id,
                title: norm.title,
                kind: norm.kind,
                status,
                detail,
                preview: norm.preview,
                paths,
                agent_model: None,
            }
        };
        self.event(event);
    }
}
