use serde_json::{Map, Value, json};
use std::path::Path;

use super::profile;
use minicode_harness::api::stream_text::stream_text_delta;
use minicode_harness::api::{PermissionDecision, TurnConfig, TurnOutcome};
use minicode_harness::shared::task_list;
pub(crate) use minicode_harness::shared::task_list::task_status;
use minicode_protocol::accounts::UsageFailureReason;
use minicode_protocol::sessions::{FallbackReason, RuntimeMode, TaskItem};

const SETTING_SOURCES: &str = "user,project,local";

const NO_MCP_SERVERS: &str = r#"{"mcpServers":{}}"#;

const BUILTIN_SUBAGENT_TOOLS: &str = "Agent,Workflow";

const DEFAULT_DENY_MESSAGE: &str = "User declined tool execution.";

pub(crate) struct Launch<'a> {
    pub config: &'a TurnConfig,
    pub isolated: bool,
    pub user_hooks: bool,
    pub disable_subagents: bool,
    pub resume: Option<&'a str>,
    pub session_id: Option<&'a str>,
    pub instructions: Option<&'a str>,
    pub agent_socket: Option<&'a str>,
    pub objectives_file: Option<&'a Path>,
}

pub(crate) fn spawn_args(launch: &Launch<'_>) -> Vec<String> {
    let flags = profile::flags(launch.config, launch.isolated, launch.user_hooks);
    let isolated = launch.isolated;
    let mut args: Vec<String> = [
        "--output-format",
        "stream-json",
        "--verbose",
        "--input-format",
        "stream-json",
    ]
    .map(String::from)
    .to_vec();
    if !isolated {
        args.extend(["--permission-prompt-tool".into(), "stdio".into()]);
    }
    args.push("--include-partial-messages".into());
    if !isolated {
        args.push("--replay-user-messages".into());
    }
    if isolated {
        args.extend(
            [
                "--no-session-persistence",
                "--strict-mcp-config",
                "--mcp-config",
                NO_MCP_SERVERS,
            ]
            .map(String::from),
        );
    } else {
        args.push(format!("--setting-sources={SETTING_SOURCES}"));
    }
    let mut settings = match launch.agent_socket {
        Some(socket) => profile::allow_socket(&flags.settings, socket),
        None => flags.settings,
    };
    if !isolated && let Some(path) = launch.objectives_file {
        let mut value: Value = serde_json::from_str(&settings).unwrap_or_else(|_| json!({}));
        let command = format!(
            "cat '{}'",
            path.display().to_string().replace('\'', "'\"'\"'")
        );
        if !value["hooks"].is_object() {
            value["hooks"] = json!({});
        }
        if !value["hooks"]["SessionStart"].is_array() {
            value["hooks"]["SessionStart"] = json!([]);
        }
        if let Some(hooks) = value["hooks"]["SessionStart"].as_array_mut() {
            hooks.push(json!({"matcher":"compact","hooks":[{"type":"command","command":command}]}));
        }
        settings = value.to_string();
    }
    args.extend(["--settings".into(), settings]);
    if launch.disable_subagents {
        args.extend(["--disallowedTools".into(), BUILTIN_SUBAGENT_TOOLS.into()]);
    }
    if let Some(model) = flags.model {
        args.extend(["--model".into(), model]);
    }
    if let Some(effort) = flags.effort {
        args.extend(["--effort".into(), effort]);
    }
    if !isolated {
        args.extend(["--permission-mode".into(), flags.permission_mode.into()]);
    }
    if !isolated && launch.config.runtime_mode == RuntimeMode::FullAccess {
        args.push("--allow-dangerously-skip-permissions".into());
    }
    match (launch.resume, launch.session_id) {
        (Some(resume), _) => args.extend(["--resume".into(), resume.into()]),
        (None, Some(id)) => args.extend(["--session-id".into(), id.into()]),
        (None, None) => {}
    }
    if let Some(instructions) = launch.instructions.filter(|text| !text.is_empty()) {
        args.extend(["--append-system-prompt".into(), instructions.into()]);
    }
    args
}

pub(crate) fn catalog_args(session_id: &str) -> Vec<String> {
    spawn_args(&Launch {
        config: &TurnConfig::default(),
        isolated: true,
        user_hooks: false,
        disable_subagents: false,
        resume: None,
        session_id: Some(session_id),
        instructions: None,
        agent_socket: None,
        objectives_file: None,
    })
}

pub(crate) use minicode_harness::shared::json::str_field;

pub(crate) fn kind(rec: &Value) -> Option<&str> {
    str_field(rec, "type")
}

pub(crate) fn subtype(rec: &Value) -> Option<&str> {
    str_field(rec, "subtype")
}

pub(crate) fn is_subagent(rec: &Value) -> bool {
    str_field(rec, "parent_tool_use_id").is_some()
}

pub(crate) const SYNTHETIC_MODEL: &str = "<synthetic>";

pub(crate) fn session_id(rec: &Value) -> Option<&str> {
    if kind(rec) == Some("system") && subtype(rec).is_some_and(|s| s.starts_with("hook_")) {
        return None;
    }
    if is_subagent(rec) {
        return None;
    }
    str_field(rec, "session_id")
}

pub(crate) fn user_message(content: Vec<Value>, priority: Option<&str>) -> Value {
    let mut line = json!({
        "type": "user",
        "session_id": "",
        "parent_tool_use_id": null,
        "message": {"role": "user", "content": content},
    });
    if let Some(priority) = priority {
        line["priority"] = Value::String(priority.into());
    }
    line
}

pub(crate) fn control_request(request_id: &str, request: Value) -> Value {
    json!({"type": "control_request", "request_id": request_id, "request": request})
}

pub(crate) fn control_response(request_id: &str, response: Value) -> Value {
    json!({
        "type": "control_response",
        "response": {"subtype": "success", "request_id": request_id, "response": response},
    })
}

pub(crate) fn permission_result(decision: &PermissionDecision, input: &Value) -> Value {
    match decision {
        PermissionDecision::Allow => json!({"behavior": "allow", "updatedInput": input}),
        PermissionDecision::Deny { message } => json!({
            "behavior": "deny",
            "message": message.as_deref().unwrap_or(DEFAULT_DENY_MESSAGE),
        }),
    }
}

pub(crate) struct ControlRequest {
    pub request_id: String,
    pub subtype: String,
    pub tool_name: Option<String>,
    pub tool_use_id: Option<String>,
    pub input: Value,
    pub callback_id: Option<String>,
}

impl ControlRequest {
    pub(crate) fn asks_permission(&self) -> bool {
        self.subtype == "can_use_tool" || self.subtype == "permission"
    }
}

pub(crate) fn parse_control_request(rec: &Value) -> Option<ControlRequest> {
    if !matches!(kind(rec), Some("control_request" | "sdk_control_request")) {
        return None;
    }
    let nested = rec.get("request").unwrap_or(&Value::Null);
    let request_id = str_field(rec, "request_id").or_else(|| str_field(nested, "request_id"))?;
    let subtype = str_field(nested, "subtype").or_else(|| str_field(rec, "subtype"))?;
    let input = [
        nested.get("input"),
        nested.get("tool_input"),
        rec.get("input"),
    ]
    .into_iter()
    .flatten()
    .find(|value| value.is_object())
    .cloned()
    .unwrap_or_else(|| Value::Object(Map::new()));
    Some(ControlRequest {
        request_id: request_id.into(),
        subtype: subtype.into(),
        tool_name: str_field(nested, "tool_name")
            .or_else(|| str_field(rec, "tool_name"))
            .map(String::from),
        tool_use_id: str_field(nested, "tool_use_id")
            .or_else(|| str_field(nested, "toolUseID"))
            .or_else(|| str_field(rec, "tool_use_id"))
            .map(String::from),
        input,
        callback_id: str_field(nested, "callback_id").map(String::from),
    })
}

pub(crate) struct ControlReply {
    pub id: String,
    pub ok: bool,
    pub payload: Option<Value>,
}

pub(crate) fn control_reply(rec: &Value) -> Option<ControlReply> {
    if kind(rec) != Some("control_response") {
        return None;
    }
    let nested = rec.get("response").unwrap_or(&Value::Null);
    let id = str_field(nested, "request_id").or_else(|| str_field(rec, "request_id"))?;
    let ok = match str_field(nested, "subtype") {
        Some("error") => false,
        Some("success") | None => true,
        Some(_) => return None,
    };
    Some(ControlReply {
        id: id.into(),
        ok,
        payload: ok
            .then(|| nested.get("response").filter(|p| p.is_object()).cloned())
            .flatten(),
    })
}

pub(crate) fn is_init(rec: &Value) -> bool {
    kind(rec) == Some("system") && matches!(subtype(rec), Some("init" | "initialized"))
}

pub(crate) fn control_cancel_id(rec: &Value) -> Option<&str> {
    if kind(rec) != Some("control_cancel_request") {
        return None;
    }
    str_field(rec, "request_id")
        .or_else(|| rec.get("request").and_then(|r| str_field(r, "request_id")))
}

const LIFECYCLE_STATUSES: [&str; 18] = [
    "requesting",
    "request",
    "responding",
    "response",
    "streaming",
    "thinking",
    "working",
    "running",
    "pending",
    "queued",
    "waiting",
    "in_progress",
    "tool_use",
    "idle",
    "done",
    "completed",
    "status",
    "compact",
];

pub(crate) struct ApiRetry {
    pub status: Option<i64>,
}

pub(crate) fn api_retry(rec: &Value) -> Option<ApiRetry> {
    if kind(rec) != Some("system") || subtype(rec) != Some("api_retry") {
        return None;
    }
    Some(ApiRetry {
        status: rec.get("error_status").and_then(Value::as_i64),
    })
}

pub(crate) fn status_text(rec: &Value) -> Option<(String, bool)> {
    if kind(rec) != Some("system") {
        return None;
    }
    let subtype = subtype(rec).unwrap_or_default();
    let compact = subtype.starts_with("compact");
    if subtype != "status" && !compact {
        return None;
    }
    let text = str_field(rec, "message").unwrap_or_default().trim();
    let token = text
        .to_lowercase()
        .trim_end_matches(|c: char| c.is_whitespace() || c == '.' || c == '…')
        .to_owned();
    if !text.is_empty() && !LIFECYCLE_STATUSES.contains(&token.as_str()) {
        return Some((text.to_owned(), compact));
    }
    if subtype == "status" && str_field(rec, "status") == Some("compacting") {
        return Some(("Compacting context…".to_owned(), false));
    }
    compact.then(|| ("Compacted context".to_owned(), true))
}

pub(crate) enum StreamDelta<'a> {
    Text(&'a str),
    Thinking(&'a str),
    ToolStart(ToolUse<'a>, Option<u64>),
    ToolInput(Option<u64>, &'a str),
    BlockStop(Option<u64>),
}

pub(crate) fn stream_delta(rec: &Value) -> Option<StreamDelta<'_>> {
    let event = rec.get("event")?;
    let index = event.get("index").and_then(Value::as_u64);
    match str_field(event, "type")? {
        "content_block_start" => {
            let block = event.get("content_block")?;
            if !matches!(
                str_field(block, "type")?,
                "tool_use" | "server_tool_use" | "mcp_tool_use"
            ) {
                return None;
            }
            Some(StreamDelta::ToolStart(tool_use(block)?, index))
        }
        "content_block_delta" => {
            let delta = event.get("delta")?;
            let text = |key| Some(stream_text_delta(delta.get(key))).filter(|t| !t.is_empty());
            match str_field(delta, "type")? {
                "text_delta" => text("text").map(StreamDelta::Text),
                "thinking_delta" => text("thinking").map(StreamDelta::Thinking),
                "input_json_delta" => {
                    text("partial_json").map(|partial| StreamDelta::ToolInput(index, partial))
                }
                _ => None,
            }
        }
        "content_block_stop" => Some(StreamDelta::BlockStop(index)),
        _ => None,
    }
}

fn content_blocks(rec: &Value) -> &[Value] {
    rec.get("message")
        .and_then(|m| m.get("content"))
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

pub(crate) fn message_id(rec: &Value) -> Option<&str> {
    rec.get("message").and_then(|m| str_field(m, "id"))
}

fn joined_blocks(rec: &Value, block_type: &str, field: &str) -> String {
    content_blocks(rec)
        .iter()
        .filter(|block| str_field(block, "type") == Some(block_type))
        .filter_map(|block| block.get(field).and_then(Value::as_str))
        .collect()
}

pub(crate) fn assistant_text(rec: &Value) -> String {
    joined_blocks(rec, "text", "text")
}

pub(crate) fn assistant_thinking(rec: &Value) -> String {
    joined_blocks(rec, "thinking", "thinking")
}

pub(crate) struct ToolUse<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub input: Value,
}

pub(crate) fn tool_uses(rec: &Value) -> Vec<ToolUse<'_>> {
    content_blocks(rec)
        .iter()
        .filter(|block| str_field(block, "type") == Some("tool_use"))
        .filter_map(tool_use)
        .collect()
}

fn tool_use(block: &Value) -> Option<ToolUse<'_>> {
    Some(ToolUse {
        id: str_field(block, "id")?,
        name: str_field(block, "name")?,
        input: block
            .get("input")
            .filter(|input| input.is_object())
            .cloned()
            .unwrap_or_else(|| Value::Object(Map::new())),
    })
}

pub(crate) struct ToolResult<'a> {
    pub tool_use_id: &'a str,
    pub is_error: bool,
    pub text: String,
}

pub(crate) fn tool_results(rec: &Value) -> Vec<ToolResult<'_>> {
    content_blocks(rec)
        .iter()
        .filter(|block| str_field(block, "type") == Some("tool_result"))
        .filter_map(|block| {
            Some(ToolResult {
                tool_use_id: str_field(block, "tool_use_id")?,
                is_error: block.get("is_error") == Some(&Value::Bool(true)),
                text: tool_result_text(block.get("content")),
            })
        })
        .collect()
}

fn tool_result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter_map(|block| match block {
                Value::String(text) => Some(text.as_str()),
                _ if str_field(block, "type") == Some("text") => {
                    block.get("text").and_then(Value::as_str)
                }
                _ => None,
            })
            .collect(),
        _ => String::new(),
    }
}

fn terminal_reason_error(reason: &str) -> Option<&'static str> {
    Some(match reason {
        "api_error" => "Claude gave up after repeated API errors.",
        "malformed_tool_use_exhausted" => "Claude gave up after repeated malformed tool calls.",
        "budget_exhausted" => "Claude stopped: the turn's token budget was exhausted.",
        "structured_output_retry_exhausted" => {
            "Claude could not produce the requested structured output."
        }
        "tool_deferred_unavailable" => {
            "Claude could not resume a deferred tool call: the tool is no longer available."
        }
        "turn_setup_failed" => "Claude could not start the turn.",
        "blocking_limit" => "Claude stopped: a usage limit blocked the request.",
        "rapid_refill_breaker" => {
            "Claude stopped: the context refilled too quickly after compaction."
        }
        "prompt_too_long" => "Claude stopped: the prompt exceeds the model's context window.",
        "image_error" => "Claude stopped: an image in the conversation could not be processed.",
        "model_error" => "Claude stopped: the model returned an error.",
        _ => return None,
    })
}

pub(crate) fn result_outcome(rec: &Value) -> TurnOutcome {
    const FALLBACK: &str = "Claude turn failed.";
    let status = rec.get("api_error_status").and_then(Value::as_i64);
    let unauthorized = status == Some(401);
    let failed = |message: String| {
        TurnOutcome::failed_as(message, unauthorized)
            .with_unavailable(status.and_then(status_unavailable))
    };
    let terminal = str_field(rec, "terminal_reason").unwrap_or_default();
    let aborted = matches!(terminal, "aborted_tools" | "aborted_streaming");
    let errors: Vec<&str> = rec
        .get("errors")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let error = errors
        .iter()
        .find(|item| !item.starts_with("[ede_diagnostic]"))
        .map(|item| (*item).to_owned());
    if subtype(rec) == Some("success") {
        if rec.get("is_error") != Some(&Value::Bool(true)) {
            return TurnOutcome::Completed;
        }
        if aborted {
            return TurnOutcome::Cancelled;
        }
        let message = error
            .or_else(|| str_field(rec, "result").map(|text| text.trim().to_owned()))
            .or_else(|| terminal_reason_error(terminal).map(String::from))
            .unwrap_or_else(|| FALLBACK.into());
        return failed(message);
    }
    let joined = errors.join(" ").to_lowercase();
    if aborted || joined.contains("interrupt") || joined.contains("cancel") {
        return TurnOutcome::Cancelled;
    }
    failed(error.unwrap_or_else(|| FALLBACK.into()))
}

pub(crate) fn assistant_unavailable(rec: &Value) -> Option<FallbackReason> {
    if account_block(rec).is_some() {
        return Some(FallbackReason::Billing);
    }
    match str_field(rec, "error")? {
        "overloaded" | "server_error" => Some(FallbackReason::Overloaded),
        "rate_limit" => Some(FallbackReason::RateLimited),
        "model_not_found" => Some(FallbackReason::ModelUnavailable),
        _ => None,
    }
}

pub(crate) fn account_block(rec: &Value) -> Option<UsageFailureReason> {
    matches!(
        str_field(rec, "error")?,
        "billing_error" | "account_on_hold" | "oauth_org_not_allowed" | "verification_required"
    )
    .then_some(UsageFailureReason::AccountRestricted)
}

fn status_unavailable(status: i64) -> Option<FallbackReason> {
    match status {
        429 => Some(FallbackReason::RateLimited),
        500..=599 => Some(FallbackReason::Overloaded),
        _ => None,
    }
}

pub(crate) fn is_authentication_error(rec: &Value) -> bool {
    str_field(rec, "error") == Some("authentication_failed")
}

pub(crate) fn is_synthetic(rec: &Value) -> bool {
    rec.pointer("/message/model").and_then(Value::as_str) == Some(SYNTHETIC_MODEL)
}

pub(crate) fn is_aborted(rec: &Value) -> bool {
    matches!(
        str_field(rec, "terminal_reason"),
        Some("aborted_tools" | "aborted_streaming")
    )
}

fn is_agent_task_type(task_type: Option<&str>) -> bool {
    matches!(
        task_type.map(str::to_lowercase).as_deref(),
        Some("local_agent" | "remote_agent")
    )
}

fn is_workflow_task_type(task_type: Option<&str>) -> bool {
    task_type.is_some_and(|kind| kind.eq_ignore_ascii_case("local_workflow"))
}

fn is_terminal_task_status(status: Option<&str>) -> bool {
    matches!(
        status.map(str::to_lowercase).as_deref(),
        Some("completed" | "failed" | "killed" | "stopped")
    )
}

const UNDESCRIBED_TASK: &str = "Subagent";

pub(crate) enum TaskEvent {
    Started {
        task_id: String,
        run_id: Option<String>,
        parent_task_id: Option<String>,
        tool_use_id: Option<String>,
        agent: bool,
        backgrounded: bool,
        workflow: bool,
        description: String,
        by_subagent: bool,
    },
    Progress {
        task_id: String,
        run_id: Option<String>,
        tool_use_id: Option<String>,
        description: String,
        subagent_type: Option<String>,
        last_tool_name: Option<String>,
        summary: Option<String>,
    },
    Updated {
        task_id: String,
        run_id: Option<String>,
        terminal: Option<String>,
        backgrounded: Option<bool>,
        description: Option<String>,
        error: Option<String>,
    },
    Notification {
        task_id: String,
        run_id: Option<String>,
        tool_use_id: Option<String>,
        status: String,
        summary: Option<String>,
    },
    Running(Vec<RunningTask>),
    Ambient,
}

pub(crate) struct RunningTask {
    pub run_id: Option<String>,
    pub parent_task_id: Option<String>,
    pub task_id: String,
    pub agent: bool,
    pub workflow: bool,
    pub description: String,
    pub by_subagent: bool,
}

fn launched_by_subagent(task: &Value) -> bool {
    task.get("owned_by_subagent") == Some(&Value::Bool(true))
        || str_field(task, "parent_task_id").is_some()
}

pub(crate) fn task_event(rec: &Value) -> Option<TaskEvent> {
    if kind(rec) != Some("system") {
        return None;
    }
    let ambient = rec.get("ambient") == Some(&Value::Bool(true));
    let task_id = || str_field(rec, "task_id").map(String::from);
    let owned = |value: Option<&str>| value.map(String::from);
    let description = |value: &Value| {
        str_field(value, "description")
            .unwrap_or(UNDESCRIBED_TASK)
            .to_owned()
    };
    let subtype = subtype(rec)?;
    if !matches!(
        subtype,
        "task_started"
            | "task_progress"
            | "task_updated"
            | "task_notification"
            | "background_tasks_changed"
    ) {
        return None;
    }
    if subtype == "background_tasks_changed" {
        let tasks = rec.get("tasks").and_then(Value::as_array);
        return Some(TaskEvent::Running(
            tasks
                .into_iter()
                .flatten()
                .filter(|row| row.get("ambient") != Some(&Value::Bool(true)))
                .filter_map(|row| {
                    Some(RunningTask {
                        run_id: owned(str_field(row, "run_id")),
                        parent_task_id: owned(str_field(row, "parent_task_id")),
                        task_id: str_field(row, "task_id")?.to_owned(),
                        agent: is_agent_task_type(str_field(row, "task_type")),
                        workflow: is_workflow_task_type(str_field(row, "task_type")),
                        description: description(row),
                        by_subagent: launched_by_subagent(row),
                    })
                })
                .collect(),
        ));
    }
    let Some(task_id) = task_id() else {
        return Some(TaskEvent::Ambient);
    };
    let run_id = owned(str_field(rec, "run_id"));
    Some(match subtype {
        "task_started" if ambient => TaskEvent::Ambient,
        "task_started" => TaskEvent::Started {
            task_id,
            run_id,
            parent_task_id: owned(str_field(rec, "parent_task_id")),
            tool_use_id: owned(str_field(rec, "tool_use_id")),
            agent: is_agent_task_type(str_field(rec, "task_type")),
            backgrounded: rec.get("is_backgrounded") == Some(&Value::Bool(true)),
            workflow: is_workflow_task_type(str_field(rec, "task_type")),
            description: description(rec),
            by_subagent: launched_by_subagent(rec),
        },
        "task_progress" => TaskEvent::Progress {
            task_id,
            run_id,
            tool_use_id: owned(str_field(rec, "tool_use_id")),
            description: description(rec),
            subagent_type: owned(str_field(rec, "subagent_type")),
            last_tool_name: owned(str_field(rec, "last_tool_name")),
            summary: owned(str_field(rec, "summary")),
        },
        "task_updated" => {
            let patch = rec.get("patch").unwrap_or(&Value::Null);
            let status = str_field(patch, "status");
            TaskEvent::Updated {
                task_id,
                run_id,
                terminal: is_terminal_task_status(status)
                    .then(|| owned(status))
                    .flatten(),
                backgrounded: patch.get("is_backgrounded").and_then(Value::as_bool),
                description: owned(str_field(patch, "description")),
                error: owned(str_field(patch, "error")),
            }
        }
        "task_notification" if ambient => TaskEvent::Ambient,
        _ => TaskEvent::Notification {
            task_id,
            run_id,
            tool_use_id: owned(str_field(rec, "tool_use_id")),
            status: str_field(rec, "status").unwrap_or("completed").to_owned(),
            summary: owned(str_field(rec, "summary")),
        },
    })
}

pub(crate) struct ToolProgress {
    pub tool_use_id: String,
    pub parent_tool_use_id: Option<String>,
    pub tool_name: Option<String>,
    pub subagent_type: Option<String>,
}

pub(crate) fn tool_progress(rec: &Value) -> Option<ToolProgress> {
    if kind(rec) != Some("tool_progress") {
        return None;
    }
    Some(ToolProgress {
        tool_use_id: str_field(rec, "tool_use_id")?.to_owned(),
        parent_tool_use_id: str_field(rec, "parent_tool_use_id").map(String::from),
        tool_name: str_field(rec, "tool_name").map(String::from),
        subagent_type: str_field(rec, "subagent_type").map(String::from),
    })
}

pub(crate) fn todo_items(input: &Value) -> Option<Vec<TaskItem>> {
    let todos = input.get("todos")?.as_array()?;
    Some(task_list::todo_items(todos))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod unavailable_tests {
    use serde_json::json;

    use super::{assistant_unavailable, result_outcome};
    use minicode_protocol::sessions::FallbackReason;

    #[test]
    fn unavailable_reads_the_assistant_code_and_the_result_status() {
        for (code, expected) in [
            ("overloaded", Some(FallbackReason::Overloaded)),
            ("server_error", Some(FallbackReason::Overloaded)),
            ("rate_limit", Some(FallbackReason::RateLimited)),
            ("model_not_found", Some(FallbackReason::ModelUnavailable)),
            ("billing_error", Some(FallbackReason::Billing)),
            ("account_on_hold", Some(FallbackReason::Billing)),
            ("oauth_org_not_allowed", Some(FallbackReason::Billing)),
            ("verification_required", Some(FallbackReason::Billing)),
            ("authentication_failed", None),
            ("invalid_request", None),
            ("max_output_tokens", None),
            ("unknown", None),
        ] {
            assert_eq!(
                assistant_unavailable(&json!({"type": "assistant", "error": code})),
                expected,
                "{code}"
            );
        }
        let result = |status: i64| {
            result_outcome(
                &json!({"type": "result", "subtype": "success", "is_error": true,
                "result": "API Error", "api_error_status": status}),
            )
        };
        assert_eq!(result(529).unavailable(), Some(FallbackReason::Overloaded));
        assert_eq!(result(503).unavailable(), Some(FallbackReason::Overloaded));
        assert_eq!(result(429).unavailable(), Some(FallbackReason::RateLimited));
        assert_eq!(result(401).unavailable(), Some(FallbackReason::SignIn));
        assert_eq!(result(400).unavailable(), None);
    }
}
