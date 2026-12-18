use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use minicode_harness::shared::attachments::{self, FolderMime, read_inline, vision_mime};
use serde_json::{Map, Value, json};

use minicode_display::paths::display_path;
use minicode_display::shell_intent::{format_shell_intent, infer_shell_intent};
use minicode_display::tool_title::{ToolTitle, compose_tool_title};
use minicode_harness::api::stream_text::stream_text_delta;
use minicode_harness::api::tool_preview::{extract_tool_preview, format_agent_type};
use minicode_harness::api::{
    GeneratedImage, HarnessError, HarnessEvent, TurnAttachment, is_auth_failure,
};

use minicode_harness::shared::task_list::task_status;
use minicode_protocol::accounts::{LimitWindowKind, UsageFailureReason};
use minicode_protocol::sessions::{
    AgentStepKind, FallbackReason, PreviewKind, RequestId, RuntimeMode, TaskItem, ToolPreview,
    TurnMetrics,
};

pub(crate) const EFFORT: &str = "reasoningEffort";
pub(crate) const SERVICE_TIER: &str = "serviceTier";

const INSTRUCTIONS_KEY: &str = "minicode";

const MISSING_THREAD: [&str; 6] = [
    "not found",
    "unknown thread",
    "no such thread",
    "does not exist",
    "missing thread",
    "thread id",
];

const TRANSPORT_FALLBACK: &str = "Falling back from WebSockets to HTTPS transport";

pub(crate) const TURN_FAILED: &str = "Codex turn failed.";

pub(crate) const UNAUTHORIZED: &str = "Codex isn't signed in, or its sign-in expired (HTTP 401).";

pub(crate) const GENERATED_IMAGE_NAME: &str = "generated-image";

const TERMINAL_AGENT_STATES: [&str; 14] = [
    "completed",
    "complete",
    "done",
    "finished",
    "errored",
    "error",
    "failed",
    "notfound",
    "not_found",
    "closed",
    "interrupted",
    "stopped",
    "cancelled",
    "canceled",
];
const FAILED_AGENT_STATES: [&str; 6] = [
    "errored",
    "error",
    "failed",
    "notfound",
    "not_found",
    "interrupted",
];

const BRIEF_CHARS: usize = 160;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ThreadConfig {
    pub approval_policy: &'static str,
    pub sandbox: &'static str,
    pub reviewer: &'static str,
    pub sandbox_policy: Value,
}

pub(crate) fn runtime_mode_config(mode: RuntimeMode, controls_agents: bool) -> ThreadConfig {
    with_network(base_config(mode), controls_agents)
}

fn base_config(mode: RuntimeMode) -> ThreadConfig {
    let config = |approval_policy, sandbox, reviewer, policy: &str| ThreadConfig {
        approval_policy,
        sandbox,
        reviewer,
        sandbox_policy: json!({"type": policy}),
    };
    match mode {
        RuntimeMode::Supervised | RuntimeMode::Unknown => {
            config("untrusted", "read-only", "user", "readOnly")
        }
        RuntimeMode::AutoAcceptEdits => {
            config("on-request", "workspace-write", "user", "workspaceWrite")
        }
        RuntimeMode::Auto => config(
            "on-request",
            "workspace-write",
            "auto_review",
            "workspaceWrite",
        ),
        RuntimeMode::FullAccess => config(
            "on-request",
            "danger-full-access",
            "user",
            "dangerFullAccess",
        ),
    }
}

fn with_network(mut config: ThreadConfig, controls_agents: bool) -> ThreadConfig {
    if controls_agents && config.sandbox_policy["type"] != "dangerFullAccess" {
        config.sandbox_policy["networkAccess"] = Value::Bool(true);
    }
    config
}

const OPTED_OUT_NOTIFICATIONS: [&str; 1] = ["turn/diff/updated"];

const NO_MULTI_AGENT: &str = "features.multi_agent=false";

pub(crate) fn app_server_args(disable_subagents: bool) -> Vec<&'static str> {
    if disable_subagents {
        vec!["-c", NO_MULTI_AGENT, "app-server"]
    } else {
        vec!["app-server"]
    }
}

pub(crate) fn initialize_params() -> Value {
    json!({
        "clientInfo": {"name": "minicode", "title": "Minicode", "version": env!("CARGO_PKG_VERSION")},
        "capabilities": {
            "experimentalApi": true,
            "optOutNotificationMethods": OPTED_OUT_NOTIFICATIONS,
        },
    })
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ThreadStart<'a> {
    pub cwd: &'a Path,
    pub runtime_mode: RuntimeMode,
    pub controls_agents: bool,
    pub model: Option<&'a str>,
    pub service_tier: Option<&'a str>,
    pub ephemeral: bool,
}

pub(crate) fn thread_start_params(start: &ThreadStart<'_>) -> Value {
    let config = runtime_mode_config(start.runtime_mode, start.controls_agents);
    let mut params = Map::new();
    params.insert(
        "cwd".into(),
        Value::String(start.cwd.to_string_lossy().into_owned()),
    );
    params.insert("config".into(), json!({"tools.update_plan.enabled": true}));
    params.insert("approvalPolicy".into(), config.approval_policy.into());
    params.insert("sandbox".into(), config.sandbox.into());
    params.insert("sandboxPolicy".into(), config.sandbox_policy);
    params.insert("approvalsReviewer".into(), config.reviewer.into());
    if let Some(model) = present(start.model) {
        params.insert("model".into(), model.into());
    }
    if let Some(tier) = present(start.service_tier) {
        params.insert("serviceTier".into(), tier.into());
    }
    if start.ephemeral {
        params.insert("ephemeral".into(), Value::Bool(true));
    }
    Value::Object(params)
}

pub(crate) fn thread_resume_params(thread: &str, start: &ThreadStart<'_>) -> Value {
    let start = ThreadStart {
        ephemeral: false,
        ..*start
    };
    let mut params = Map::new();
    params.insert("threadId".into(), thread.into());
    if let Value::Object(rest) = thread_start_params(&start) {
        params.extend(rest);
    }
    params.insert("excludeTurns".into(), Value::Bool(true));
    Value::Object(params)
}

pub(crate) fn is_ephemeral_thread(result: &Value) -> bool {
    result
        .get("thread")
        .and_then(|thread| thread.get("ephemeral"))
        == Some(&Value::Bool(true))
}

pub(crate) fn inject_instructions_params(thread: &str, instructions: &str) -> Value {
    json!({
        "threadId": thread,
        "items": [{
            "type": "message",
            "role": "developer",
            "content": [{"type": "input_text", "text": instructions}],
        }],
    })
}

pub(crate) fn is_compaction(method: &str, params: &Value) -> bool {
    method == "thread/compacted"
        || (method == "item/completed"
            && params.get("item").and_then(|item| str_field(item, "type"))
                == Some("contextCompaction"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Terminal {
    pub thread: String,
    pub item: String,
    pub process: String,
    pub command: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TerminalChange {
    Started(Terminal),
    Ended { thread: String, item: String },
}

pub(crate) fn terminal_change(method: &str, params: &Value, root: &str) -> Option<TerminalChange> {
    let item = params.get("item")?;
    if str_field(item, "type") != Some("commandExecution") {
        return None;
    }
    let thread = str_field(params, "threadId").unwrap_or(root).to_owned();
    let item_id = str_field(item, "id")?.to_owned();
    match method {
        "item/started" if str_field(item, "status").is_none_or(|status| status == "inProgress") => {
            let process = str_field(item, "processId")?.to_owned();
            Some(TerminalChange::Started(Terminal {
                thread,
                item: item_id,
                process,
                command: command_text(item),
            }))
        }
        "item/completed" => Some(TerminalChange::Ended {
            thread,
            item: item_id,
        }),
        _ => None,
    }
}

const NEWS_COMMAND_CHARS: usize = 200;

const NEWS_OUTPUT_CHARS: usize = 1_000;

pub(crate) fn background_news(params: &Value, command: Option<&str>) -> String {
    let item = params.get("item").unwrap_or(&Value::Null);
    let command = command_text(item)
        .or_else(|| command.map(str::to_owned))
        .unwrap_or_default();
    let command = match command.char_indices().nth(NEWS_COMMAND_CHARS) {
        Some((at, _)) => format!("{}...", &command[..at]),
        None => command,
    };
    let code = item.get("exitCode").and_then(Value::as_i64);
    let ended = match str_field(item, "status") {
        Some("failed" | "declined") => "failed",
        Some("completed") => "completed",
        _ if code.is_some_and(|code| code != 0) => "failed",
        _ => "completed",
    };
    let exit = code.map_or_else(String::new, |code| format!(" (exit {code})"));
    let output = str_field(item, "aggregatedOutput")
        .unwrap_or_default()
        .trim_end();
    let chars = output.chars().count();
    let tail = if chars > NEWS_OUTPUT_CHARS {
        let at = output
            .char_indices()
            .nth(chars - NEWS_OUTPUT_CHARS)
            .map_or(0, |(at, _)| at);
        format!("...{}", &output[at..])
    } else {
        output.to_owned()
    };
    let header = format!("Background command {ended}{exit}: {command}");
    if tail.is_empty() {
        header
    } else {
        format!("{header}\n\nOutput tail:\n{tail}")
    }
}

pub(crate) fn terminal_terminated(result: &Value) -> bool {
    result.get("terminated") == Some(&Value::Bool(true))
}

pub(crate) fn terminal_page<'a>(page: &'a Value, process: &str) -> (bool, Option<&'a str>) {
    let running = page
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .any(|terminal| str_field(terminal, "processId") == Some(process));
    (running, str_field(page, "nextCursor"))
}

pub(crate) fn is_archived_resume_error(message: &str) -> bool {
    let message = message.to_lowercase();
    let words: Vec<&str> = message.split_whitespace().collect();
    let ends_word = |word: &str, wanted: &str| {
        word.strip_suffix(wanted)
            .is_some_and(|before| before.chars().last().is_none_or(|c| !is_word_char(c)))
    };
    let starts_word = |word: &str, wanted: &str| {
        word.strip_prefix(wanted)
            .is_some_and(|after| after.chars().next().is_none_or(|c| !is_word_char(c)))
    };
    let archived = words
        .windows(4)
        .any(|w| ends_word(w[0], "session") && w[2] == "is" && starts_word(w[3], "archived"));
    let hinted = words
        .windows(2)
        .any(|w| ends_word(w[0], "codex") && starts_word(w[1], "unarchive"));
    archived || hinted
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

#[derive(Debug, Clone)]
pub(crate) struct TurnStart<'a> {
    pub thread: &'a str,
    pub runtime_mode: RuntimeMode,
    pub controls_agents: bool,
    pub input: Vec<Value>,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub service_tier: Option<&'a str>,
    pub instructions: Option<&'a str>,
}

pub(crate) fn turn_start_params(turn: TurnStart<'_>) -> Value {
    let config = runtime_mode_config(turn.runtime_mode, turn.controls_agents);
    let model = present(turn.model);
    let effort = present(turn.effort);
    let mut params = Map::new();
    params.insert("threadId".into(), turn.thread.into());
    params.insert("input".into(), Value::Array(turn.input));
    params.insert("approvalPolicy".into(), config.approval_policy.into());
    params.insert("summary".into(), "detailed".into());
    if let Some(instructions) = present(turn.instructions) {
        params.insert(
            "additionalContext".into(),
            json!({INSTRUCTIONS_KEY: {"kind": "application", "value": instructions}}),
        );
    }
    params.insert("approvalsReviewer".into(), config.reviewer.into());
    params.insert("sandboxPolicy".into(), config.sandbox_policy);
    if let Some(model) = model {
        params.insert(
            "collaborationMode".into(),
            json!({
                "mode": "default",
                "settings": {
                    "model": model,
                    "reasoning_effort": effort,
                    "developer_instructions": null,
                },
            }),
        );
        params.insert("model".into(), model.into());
    }
    if let Some(effort) = effort {
        params.insert("effort".into(), effort.into());
    }
    if let Some(tier) = present(turn.service_tier) {
        params.insert("serviceTier".into(), tier.into());
    }
    Value::Object(params)
}

pub(crate) fn turn_steer_params(
    thread: &str,
    expected_turn: &str,
    input: Vec<Value>,
    instructions: Option<&str>,
) -> Value {
    let mut params = json!({"threadId": thread, "expectedTurnId": expected_turn, "input": input});
    if let Some(instructions) = present(instructions) {
        params["additionalContext"] =
            json!({INSTRUCTIONS_KEY: {"kind":"application", "value":instructions}});
    }
    params
}

fn present(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.trim().is_empty())
}

pub(crate) fn input_items(
    text: &str,
    attachments: &[TurnAttachment],
) -> Result<Vec<Value>, HarnessError> {
    let body = attachments::prompt_text(text, attachments);
    let mut items = Vec::with_capacity(attachments.len() + 1);
    if !body.is_empty() {
        items.push(json!({"type": "text", "text": body}));
    }
    for attachment in attachments {
        items.push(attachment_item(attachment)?);
    }
    Ok(items)
}

fn attachment_item(attachment: &TurnAttachment) -> Result<Value, HarnessError> {
    let path = attachments::local_path(attachment, true)?;
    let folder = attachments::is_folder(attachment, FolderMime::Normalized);
    if !folder && let Some(mime) = vision_mime(&attachment.mime_type) {
        let bytes =
            read_inline(&attachment.path).map_err(|error| error.harness(&attachment.name))?;
        return Ok(match bytes {
            Some(bytes) => json!({
                "type": "image",
                "url": format!("data:{mime};base64,{}", STANDARD.encode(bytes)),
            }),
            None => json!({"type": "localImage", "path": path}),
        });
    }
    let text = attachments::path_text(attachment, FolderMime::Normalized);
    Ok(json!({"type": "text", "text": text}))
}

pub(crate) fn is_recoverable_resume_error(message: &str) -> bool {
    let message = message.to_lowercase();
    message.contains("thread")
        && MISSING_THREAD
            .iter()
            .any(|snippet| message.contains(snippet))
}

pub(crate) use minicode_harness::shared::json::str_field;

fn number_field(value: &Value, key: &str) -> f64 {
    value
        .get(key)
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite())
        .unwrap_or(0.0)
}

pub(crate) fn thread_of<'a>(method: &str, params: &'a Value) -> Option<&'a str> {
    str_field(params, "threadId").or_else(|| {
        (method == "thread/started")
            .then(|| params.get("thread").and_then(|t| str_field(t, "id")))
            .flatten()
    })
}

pub(crate) fn turn_id(value: &Value) -> Option<&str> {
    value.get("turn").and_then(|turn| str_field(turn, "id"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TurnStatus {
    Completed,
    Failed,
    Interrupted,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TurnEnd {
    pub status: TurnStatus,
    pub error: Option<String>,
    pub unauthorized: bool,
    pub unavailable: Option<FallbackReason>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Mapped {
    pub events: Vec<HarnessEvent>,
    pub diagnostic: Option<String>,
    pub turn_completed: Option<TurnEnd>,
    pub active_turn_id: Option<Option<String>>,
    pub usage_limited: bool,
    pub account_block: Option<UsageFailureReason>,
    pub rate_limits: Option<Value>,
    pub retry: Option<String>,
}

impl Mapped {
    fn events(events: Vec<HarnessEvent>) -> Mapped {
        Mapped {
            events,
            ..Mapped::default()
        }
    }
}

pub(crate) fn turn_error(
    message: &str,
    unauthorized: bool,
    unavailable: Option<FallbackReason>,
) -> HarnessEvent {
    HarnessEvent::Error {
        message: message.to_owned(),
        continues: false,
        auth_required: unauthorized || is_auth_failure(message),
        unavailable,
    }
}

pub(crate) fn map_notification(method: &str, params: &Value) -> Mapped {
    if !params.is_object() {
        return Mapped::default();
    }
    match method {
        "item/agentMessage/delta" => {
            let delta = stream_text_delta(params.get("delta"));
            text_event(delta, |text| HarnessEvent::MessageDelta { text })
        }
        "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
            let delta = stream_text_delta(params.get("delta"));
            text_event(delta, |text| HarnessEvent::ReasoningDelta { text })
        }
        "item/reasoning/summaryPartAdded"
            if params.get("summaryIndex").and_then(Value::as_u64) > Some(0) =>
        {
            text_event("\n", |text| HarnessEvent::ReasoningDelta { text })
        }
        "turn/plan/updated" => plan_updated(params),
        "item/started" | "item/completed" => map_item_lifecycle(method, params),
        "item/commandExecution/outputDelta" => {
            let item = str_field(params, "itemId").unwrap_or_default();
            let delta = stream_text_delta(params.get("delta"));
            if item.is_empty() || delta.is_empty() {
                return Mapped::default();
            }
            Mapped::events(vec![HarnessEvent::ToolUpdated {
                call_id: item.to_owned(),
                title: None,
                kind: Some("execute".into()),
                status: Some("in_progress".into()),
                detail: Some(delta.to_owned()),
                preview: None,
                paths: Vec::new(),
                agent_model: None,
            }])
        }
        "item/fileChange/patchUpdated" => file_change_patch(params),
        "thread/tokenUsage/updated" => token_usage(params),
        "turn/started" => Mapped {
            active_turn_id: turn_id(params).map(|id| Some(id.to_owned())),
            ..Mapped::default()
        },
        "turn/completed" | "turn/aborted" => turn_terminal(method, params),
        "error" => error_notification(params),
        "account/rateLimits/updated" => Mapped {
            rate_limits: params.get("rateLimits").filter(|r| r.is_object()).cloned(),
            ..Mapped::default()
        },
        "configWarning" | "warning" => warning(method, params),
        _ => Mapped::default(),
    }
}

fn text_event(delta: &str, event: impl FnOnce(String) -> HarnessEvent) -> Mapped {
    if delta.is_empty() {
        return Mapped::default();
    }
    Mapped::events(vec![event(delta.to_owned())])
}

fn plan_updated(params: &Value) -> Mapped {
    let Some(plan) = params.get("plan").and_then(Value::as_array) else {
        return Mapped::default();
    };
    let items = plan
        .iter()
        .filter_map(|step| {
            let text = str_field(step, "step")?;
            Some(TaskItem {
                id: None,
                text: text.to_owned(),
                status: task_status(step.get("status")),
            })
        })
        .collect();
    Mapped::events(vec![HarnessEvent::TasksUpdated {
        key: str_field(params, "turnId").map(str::to_owned),
        explanation: str_field(params, "explanation").map(str::to_owned),
        merge: false,
        authoritative: false,
        provider_session_id: None,
        items,
    }])
}

fn token_usage(params: &Value) -> Mapped {
    let Some(usage) = params.get("tokenUsage") else {
        return Mapped::default();
    };
    let Some(last) = usage.get("last").filter(|last| last.is_object()) else {
        return Mapped::default();
    };
    let used = whole(number_field(last, "totalTokens"));
    let window = whole(number_field(usage, "modelContextWindow"));
    if used.is_none() && window.is_none() {
        return Mapped::default();
    }
    Mapped::events(vec![HarnessEvent::Context { used, window }])
}

#[derive(Debug, Default)]
pub(crate) struct TurnUsage {
    input: f64,
    cache_read: f64,
    cache_write: f64,
    output: f64,
    cache_reported: bool,
}

impl TurnUsage {
    pub(crate) fn add(
        &mut self,
        thread_total: &mut Option<f64>,
        params: &Value,
    ) -> Option<TurnMetrics> {
        let usage = params.get("tokenUsage")?;
        let last = usage.get("last").filter(|last| last.is_object())?;
        let total = usage
            .get("total")
            .map(|total| number_field(total, "totalTokens"))
            .filter(|total| *total > 0.0);
        if total.is_some() && total == *thread_total {
            return None;
        }
        *thread_total = total;
        self.input += number_field(last, "inputTokens");
        self.cache_read += number_field(last, "cachedInputTokens");
        self.cache_write += number_field(last, "cacheWriteInputTokens");
        self.output += number_field(last, "outputTokens");
        self.cache_reported |=
            last.get("cachedInputTokens").is_some() || last.get("cacheWriteInputTokens").is_some();
        let metrics = TurnMetrics {
            input_tokens: whole(self.input - self.cache_read),
            output_tokens: whole(self.output),
            cache_read_tokens: whole(self.cache_read),
            cache_write_tokens: whole(self.cache_write),
            cache_hit_percent: (self.cache_reported && self.input > 0.0)
                .then(|| self.cache_read / (self.input + self.cache_write) * 100.0),
        };
        (metrics != TurnMetrics::default()).then_some(metrics)
    }
}

fn whole(count: f64) -> Option<u64> {
    (count >= 1.0).then_some(count as u64)
}

fn turn_terminal(method: &str, params: &Value) -> Mapped {
    let turn = params.get("turn").unwrap_or(&Value::Null);
    let fallback = if method == "turn/aborted" {
        "interrupted"
    } else {
        "completed"
    };
    let error = turn.get("error").unwrap_or(&Value::Null);
    let message = str_field(error, "message");
    let status = match str_field(turn, "status").unwrap_or(fallback) {
        "failed" => TurnStatus::Failed,
        "interrupted" => TurnStatus::Interrupted,
        "cancelled" => TurnStatus::Cancelled,
        _ => TurnStatus::Completed,
    };
    let mut events = vec![
        HarnessEvent::MessageCompleted,
        HarnessEvent::ReasoningCompleted,
    ];
    let failed = status == TurnStatus::Failed;
    let unauthorized = failed && is_unauthorized(error_info(turn));
    let reason = if failed && !unauthorized {
        unavailable(error_info(turn))
    } else {
        None
    };
    let error = failed.then(|| match message {
        _ if unauthorized => signed_out(message),
        Some(message) => readable(message),
        None => TURN_FAILED.to_owned(),
    });
    if let Some(error) = &error {
        events.push(turn_error(error, unauthorized, reason));
    }
    Mapped {
        events,
        turn_completed: Some(TurnEnd {
            status,
            error,
            unauthorized,
            unavailable: reason,
        }),
        active_turn_id: Some(None),
        usage_limited: failed
            && is_usage_limit(error_info(turn))
            && account_block(error_info(turn)).is_none(),
        account_block: account_block(error_info(turn)).filter(|_| failed),
        ..Mapped::default()
    }
}

fn error_notification(params: &Value) -> Mapped {
    let error = params.get("error").unwrap_or(&Value::Null);
    let message = readable(
        str_field(error, "message")
            .or_else(|| str_field(params, "message"))
            .unwrap_or("Codex error"),
    );
    if params.get("willRetry") == Some(&Value::Bool(true)) {
        let details = str_field(error, "additionalDetails").map(str::trim);
        let retry = match details {
            Some(details) if details != message => format!("{message} · {details}"),
            _ => message.clone(),
        };
        return Mapped {
            diagnostic: Some(message),
            retry: Some(retry),
            ..Mapped::default()
        };
    }
    if is_unauthorized(error) {
        return Mapped {
            events: vec![turn_error(&signed_out(Some(&message)), true, None)],
            diagnostic: Some(message),
            ..Mapped::default()
        };
    }
    Mapped {
        events: vec![turn_error(&message, false, unavailable(error))],
        usage_limited: is_usage_limit(error) && account_block(error).is_none(),
        account_block: account_block(error),
        ..Mapped::default()
    }
}

fn warning(method: &str, params: &Value) -> Mapped {
    let Some(message) = ["summary", "message", "details"]
        .iter()
        .find_map(|key| str_field(params, key))
    else {
        return Mapped::default();
    };
    let rest = message.trim_start();
    let fallback = method == "warning"
        && rest
            .strip_prefix(TRANSPORT_FALLBACK)
            .is_some_and(|after| after.is_empty() || after.starts_with(['.', ':']));
    if fallback {
        return Mapped {
            diagnostic: Some(message.to_owned()),
            ..Mapped::default()
        };
    }
    Mapped::events(vec![HarnessEvent::Status {
        text: message.to_owned(),
    }])
}

const SILENT_ITEM_TYPES: [&str; 3] = ["userMessage", "contextCompaction", "enteredReviewMode"];

const PARSED_COMMAND_KEYS: [&str; 3] = ["commandActions", "parsed_cmd", "parsedCmd"];
const PARSED_COMMAND_FIELDS: [&str; 2] = ["command", "cmd"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ApprovalKind {
    Command,
    FileChange,
    Permissions,
}

pub(crate) fn map_approval_request(
    method: &str,
    params: &Value,
    request_id: &RequestId,
) -> Option<(ApprovalKind, HarnessEvent)> {
    if !params.is_object() {
        return None;
    }
    let call_id = str_field(params, "itemId").map(str::to_owned);
    let reason = str_field(params, "reason");
    let requested = |title: String, kind: &str, preview| HarnessEvent::ApprovalRequested {
        request_id: request_id.clone(),
        title,
        kind: Some(kind.to_owned()),
        call_id: call_id.clone(),
        preview,
    };
    match method {
        "item/commandExecution/requestApproval" => {
            let command = command_text(params).unwrap_or_else(|| "Shell".into());
            let (presented, preview) = command_presentation(params, &command);
            let preview = minicode_harness::api::tool_preview::approval_preview(
                Some(preview),
                params
                    .get("command")
                    .and_then(Value::as_str)
                    .filter(|command| !command.trim().is_empty())
                    .map(str::to_owned)
                    .or_else(|| command_text(params)),
            );
            let title = match reason {
                _ if presented != command => presented,
                Some(reason) => format!("{command} — {reason}"),
                None => command,
            };
            Some((ApprovalKind::Command, requested(title, "execute", preview)))
        }
        "item/fileChange/requestApproval" => Some((
            ApprovalKind::FileChange,
            requested(
                reason.unwrap_or("Approve file changes").to_owned(),
                "edit",
                None,
            ),
        )),
        "item/permissions/requestApproval" => Some((
            ApprovalKind::Permissions,
            requested(
                reason.unwrap_or("Approve permissions").to_owned(),
                "other",
                None,
            ),
        )),
        _ => None,
    }
}

pub(crate) fn approval_decision(allow: bool) -> &'static str {
    if allow { "accept" } else { "decline" }
}

pub(crate) fn exhausted_window<'a>(
    windows: impl Iterator<Item = &'a Value>,
) -> (Option<i64>, Option<LimitWindowKind>) {
    windows
        .filter(|window| used_percent(window).is_some_and(|used| used >= 100.0))
        .map(|window| {
            let resets_at = window.get("resetsAt").or_else(|| window.get("resets_at"));
            (resets_at.and_then(reset_ms), window_kind(window))
        })
        .max_by_key(|(resets_at, _)| *resets_at)
        .unwrap_or_default()
}

fn window_kind(window: &Value) -> Option<LimitWindowKind> {
    let minutes = window
        .get("windowDurationMins")
        .or_else(|| window.get("window_duration_mins"))?;
    match minutes.as_f64()?.round() as u64 {
        299..=301 => Some(LimitWindowKind::Session),
        10_079..=10_081 => Some(LimitWindowKind::Weekly),
        43_199..=43_201 => Some(LimitWindowKind::Monthly),
        _ => None,
    }
}

fn used_percent(window: &Value) -> Option<f64> {
    ["usedPercent", "used_percent", "used_percentage"]
        .iter()
        .find_map(|key| match window.get(*key)? {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.trim().parse().ok(),
            _ => None,
        })
}

fn reset_ms(value: &Value) -> Option<i64> {
    let raw = match value {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => s.trim().parse().ok()?,
        _ => return None,
    };
    if !raw.is_finite() || raw <= 0.0 {
        return None;
    }
    let ms = if raw > 10_000_000_000.0 {
        raw
    } else {
        raw * 1000.0
    };
    (ms < i64::MAX as f64).then_some(ms as i64)
}

mod refusals;
pub(crate) use refusals::*;

mod items;
pub(crate) use items::*;

mod agents;
pub(crate) use agents::*;

#[cfg(test)]
mod tests;
