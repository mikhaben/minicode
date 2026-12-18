use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use minicode_harness::shared::attachments::{self, FolderMime};
use minicode_harness::shared::envelope::TAG;
use serde_json::{Map, Value, json};

use minicode_harness::api::stream_text::stream_text_delta;
use minicode_harness::api::{
    HarnessError, ModelInfo, ModelSetting, NativeCommand, SettingChoice, TurnAttachment,
};

use minicode_protocol::sessions::{ModelProvider, TurnMetrics};

use super::scope;

pub(crate) const THINKING_LEVELS: [&str; 7] =
    ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

const ISOLATE_FLAGS: [&str; 3] = ["--no-tools", "--no-skills", "--no-context-files"];

pub(crate) fn kind(frame: &Value) -> Option<&str> {
    str_field(frame, "type")
}

pub(crate) use minicode_harness::shared::json::str_field;

pub(crate) fn number_field(value: &Value, key: &str) -> Option<f64> {
    value
        .get(key)
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite())
}

pub(crate) fn count_field(value: &Value, key: &str) -> Option<u64> {
    number_field(value, key)
        .filter(|n| *n >= 0.0)
        .map(|n| n as u64)
}

pub(crate) fn is_thinking_level(level: &str) -> bool {
    THINKING_LEVELS.contains(&level)
}

pub(crate) fn thinking_level_changed(frame: &Value) -> Option<&str> {
    (kind(frame) == Some("thinking_level_changed"))
        .then(|| str_field(frame, "level"))
        .flatten()
        .filter(|level| is_thinking_level(level))
}

pub(crate) fn asks_sign_in(message: &str) -> bool {
    minicode_harness::api::is_auth_failure(message)
        || message.contains("No API key found for")
        || message.contains("Authentication failed for")
}

const USAGE_LIMIT_ERRORS: [&str; 2] = [
    "You have hit your ChatGPT usage limit",
    "subscription_sharing_usage_limit_exceeded",
];

pub(crate) fn names_usage_limit(message: &str) -> bool {
    USAGE_LIMIT_ERRORS
        .iter()
        .any(|error| message.contains(error))
}

pub(crate) fn model_ref(native: &str) -> Option<(&str, &str)> {
    let (provider, model) = native.trim().split_once('/')?;
    (!provider.is_empty() && !model.is_empty()).then_some((provider, model))
}

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct SpawnInput<'a> {
    pub(crate) app_instructions: Option<&'a str>,
    pub(crate) model: Option<&'a str>,
    pub(crate) resume: Option<&'a str>,
    pub(crate) no_session: bool,
    pub(crate) isolated: bool,
    pub(crate) permission_extension: Option<&'a Path>,
    pub(crate) checkpoint_extension: Option<&'a Path>,
}

pub(crate) fn spawn_args(input: &SpawnInput<'_>) -> Vec<String> {
    let mut args: Vec<String> = vec!["--mode".into(), "rpc".into()];
    if input.isolated || input.no_session {
        args.push("--no-session".into());
    }
    if input.isolated {
        args.push("--no-extensions".into());
    }
    for extension in [input.permission_extension, input.checkpoint_extension]
        .into_iter()
        .flatten()
        .filter(|_| !input.isolated)
    {
        args.extend([
            "--extension".into(),
            extension.to_string_lossy().into_owned(),
        ]);
    }
    if input.isolated {
        args.extend(ISOLATE_FLAGS.map(String::from));
    }
    if let Some(resume) = input.resume.map(str::trim).filter(|id| !id.is_empty()) {
        args.extend(["--session".into(), resume.to_owned()]);
    }
    if let Some(model) = input
        .model
        .map(str::trim)
        .filter(|model| model_ref(model).is_some())
    {
        args.extend(["--model".into(), model.to_owned()]);
    }
    if let Some(instructions) = input.app_instructions.filter(|text| !text.is_empty()) {
        args.extend(["--append-system-prompt".into(), instructions.to_owned()]);
    }
    args
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SessionState {
    pub(crate) session_id: Option<String>,
    pub(crate) session_file: Option<PathBuf>,
    pub(crate) model: Option<String>,
    pub(crate) context_window: Option<u64>,
    pub(crate) thinking: Option<String>,
    pub(crate) busy: bool,
}

pub(crate) fn positively_idle(data: &Value) -> bool {
    data.get("isStreaming") == Some(&Value::Bool(false))
        && data.get("isCompacting") == Some(&Value::Bool(false))
        && data.get("pendingMessageCount").and_then(Value::as_u64) == Some(0)
}

pub(crate) fn session_state(data: &Value) -> SessionState {
    let model = data.get("model").unwrap_or(&Value::Null);
    let session_id = str_field(data, "sessionId")
        .map(str::trim)
        .filter(|id| {
            id.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
        .map(str::to_owned);
    let pending = number_field(data, "pendingMessageCount").unwrap_or(0.0);
    SessionState {
        session_id,
        session_file: str_field(data, "sessionFile")
            .filter(|file| !file.trim().is_empty())
            .map(PathBuf::from),
        model: model_id(model),
        context_window: count_field(model, "contextWindow").filter(|n| *n > 0),
        thinking: str_field(data, "thinkingLevel")
            .filter(|level| is_thinking_level(level))
            .map(str::to_owned),
        busy: data.get("isStreaming") == Some(&Value::Bool(true))
            || data.get("isCompacting") == Some(&Value::Bool(true))
            || pending > 0.0,
    }
}

pub(crate) fn default_model_id(state: &Value) -> Option<String> {
    model_id(state.get("model")?)
}

pub(crate) fn model_id(model: &Value) -> Option<String> {
    Some(format!(
        "{}/{}",
        str_field(model, "provider")?,
        str_field(model, "id")?
    ))
}

fn usage(frame: &Value) -> Option<&Value> {
    let assistant = frame
        .get("message")
        .filter(|message| str_field(message, "role") == Some("assistant"))
        .and_then(|message| message.get("usage"));
    let partial = frame
        .get("assistantMessageEvent")
        .and_then(|event| event.get("partial"))
        .and_then(|partial| partial.get("usage"));
    [frame.get("usage"), assistant, partial]
        .into_iter()
        .flatten()
        .find(|usage| usage.is_object())
}

pub(crate) fn context_from_usage(
    frame: &Value,
    window: Option<u64>,
) -> Option<(Option<u64>, Option<u64>)> {
    let usage = usage(frame)?;
    let field = |key| number_field(usage, key).unwrap_or(0.0);
    let total = number_field(usage, "totalTokens").filter(|total| *total != 0.0);
    let used = total.unwrap_or_else(|| {
        field("input") + field("output") + field("cacheRead") + field("cacheWrite")
    });
    let window = window.filter(|window| *window > 0);
    if used == 0.0 {
        return window.map(|window| (None, Some(window)));
    }
    Some((Some(used as u64), window))
}

#[derive(Debug, Default)]
pub(crate) struct TurnSpent {
    done: [u64; 4],
    open: [u64; 4],
    cache_reported: bool,
}

impl TurnSpent {
    pub(crate) fn add(&mut self, frame: &Value) -> Option<TurnMetrics> {
        if kind(frame) == Some("turn_end") {
            return None;
        }
        let usage = usage(frame)?;
        let field = |key| count_field(usage, key).unwrap_or(0);
        let response = [
            field("input"),
            field("output"),
            field("cacheRead"),
            field("cacheWrite"),
        ];
        self.cache_reported |=
            usage.get("cacheRead").is_some() || usage.get("cacheWrite").is_some();
        if kind(frame) == Some("message_end") {
            for (done, spent) in self.done.iter_mut().zip(response) {
                *done += spent;
            }
            self.open = [0; 4];
        } else {
            self.open = response;
        }
        let [input, output, read, write] = std::array::from_fn(|i| self.done[i] + self.open[i]);
        minicode_harness::api::turn_metrics(input, output, read, write, self.cache_reported)
    }
}

pub(crate) fn context_from_session_stats(data: &Value) -> Option<(Option<u64>, Option<u64>)> {
    let usage = data.get("contextUsage").filter(|usage| usage.is_object())?;
    let used = count_field(usage, "tokens").filter(|n| *n > 0);
    let window = count_field(usage, "contextWindow").filter(|n| *n > 0);
    (used.is_some() || window.is_some()).then_some((used, window))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Delta<'a> {
    Text(&'a str),
    Thinking(&'a str),
}

pub(crate) fn assistant_delta(frame: &Value) -> Option<Delta<'_>> {
    let event = assistant_event(frame)?;
    let text = stream_text_delta(event.get("delta"));
    if text.is_empty() {
        return None;
    }
    match str_field(event, "type")? {
        "text_delta" => Some(Delta::Text(text)),
        "thinking_delta" => Some(Delta::Thinking(text)),
        _ => None,
    }
}

fn assistant_event(frame: &Value) -> Option<&Value> {
    (kind(frame) == Some("message_update"))
        .then(|| frame.get("assistantMessageEvent"))
        .flatten()
}

fn assistant_event_of<'a>(frame: &'a Value, event_type: &str) -> Option<&'a Value> {
    assistant_event(frame).filter(|event| str_field(event, "type") == Some(event_type))
}

pub(crate) fn tool_call_start(frame: &Value) -> Option<(&str, &str, i64)> {
    let event = assistant_event_of(frame, "toolcall_start")?;
    let id = str_field(event, "id")?;
    let name = str_field(event, "toolName").or_else(|| str_field(event, "name"))?;
    let index = event
        .get("contentIndex")
        .and_then(Value::as_f64)
        .map_or(-1, |n| n as i64);
    Some((id, name, index))
}

pub(crate) fn tool_call_delta(frame: &Value) -> Option<(i64, &str)> {
    let event = assistant_event_of(frame, "toolcall_delta")?;
    let delta = stream_text_delta(event.get("delta"));
    if delta.is_empty() {
        return None;
    }
    let index = event
        .get("contentIndex")
        .and_then(Value::as_f64)
        .map_or(-1, |n| n as i64);
    Some((index, delta))
}

pub(crate) fn tool_call_end(frame: &Value) -> Option<(&str, &str, Map<String, Value>)> {
    let event = assistant_event_of(frame, "toolcall_end")?;
    let call = event
        .get("toolCall")
        .filter(|call| call.is_object())
        .unwrap_or(event);
    let id = str_field(call, "id").or_else(|| str_field(event, "id"))?;
    let name = str_field(call, "name")
        .or_else(|| str_field(call, "toolName"))
        .or_else(|| str_field(event, "toolName"))?;
    let input = arg_bag(call.get("arguments"))
        .or_else(|| arg_bag(call.get("args")))
        .or_else(|| arg_bag(event.get("arguments")))
        .unwrap_or_else(|| tool_args(call));
    Some((id, name, input))
}

pub(crate) fn tool_execution_start(frame: &Value) -> Option<(&str, &str, Map<String, Value>)> {
    if kind(frame) != Some("tool_execution_start") {
        return None;
    }
    let id = str_field(frame, "toolCallId")?;
    Some((
        id,
        str_field(frame, "toolName").unwrap_or("tool"),
        tool_args(frame),
    ))
}

pub(crate) fn tool_execution_update(
    frame: &Value,
) -> Option<(&str, Option<String>, Map<String, Value>)> {
    if kind(frame) != Some("tool_execution_update") {
        return None;
    }
    let id = str_field(frame, "toolCallId")?;
    let output = content_text(frame.get("partialResult").and_then(|r| r.get("content")));
    Some((id, Some(output).filter(|o| !o.is_empty()), tool_args(frame)))
}

pub(crate) fn tool_execution_end(frame: &Value) -> Option<(&str, Option<String>, bool)> {
    if kind(frame) != Some("tool_execution_end") {
        return None;
    }
    let id = str_field(frame, "toolCallId")?;
    let output = unwrapped(content_text(
        frame.get("result").and_then(|r| r.get("content")),
    ));
    Some((
        id,
        Some(output).filter(|o| !o.is_empty()),
        frame.get("isError") == Some(&Value::Bool(true)),
    ))
}

fn unwrapped(text: String) -> String {
    let open = format!("<{TAG} kind=\"message\"");
    let close = format!("</{TAG}>");
    let body = text
        .trim()
        .strip_prefix(open.as_str())
        .and_then(|rest| rest.strip_suffix(close.as_str()))
        .and_then(|inner| inner.split_once('>'))
        .map(|(_, body)| body.trim().to_owned());
    body.unwrap_or(text)
}

fn tool_args(value: &Value) -> Map<String, Value> {
    ["args", "arguments", "input"]
        .iter()
        .find_map(|key| arg_bag(value.get(*key)))
        .unwrap_or_default()
}

fn arg_bag(value: Option<&Value>) -> Option<Map<String, Value>> {
    match value? {
        Value::Object(map) => Some(map.clone()),
        Value::String(text) if !text.trim().is_empty() => try_parse_json_record(text),
        _ => None,
    }
}

pub(crate) fn try_parse_json_record(text: &str) -> Option<Map<String, Value>> {
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}

pub(crate) fn merge_tool_input(current: &mut Map<String, Value>, next: &Map<String, Value>) {
    for (key, value) in next {
        current.insert(key.clone(), value.clone());
    }
}

pub(crate) fn turn_error(frame: &Value) -> Option<String> {
    if kind(frame) != Some("message_end") {
        return None;
    }
    let message = frame.get("message")?;
    if str_field(message, "role") != Some("assistant")
        || str_field(message, "stopReason") != Some("error")
    {
        return None;
    }
    Some(
        str_field(message, "errorMessage")
            .unwrap_or_default()
            .to_owned(),
    )
}

pub(crate) fn agent_end_will_retry(frame: &Value) -> Option<bool> {
    (kind(frame) == Some("agent_end")).then(|| frame.get("willRetry") == Some(&Value::Bool(true)))
}

pub(crate) fn status(frame: &Value) -> Option<String> {
    match kind(frame)? {
        "compaction_start" => Some("Compacting context…".into()),
        "compaction_end"
            if frame.get("result").is_some_and(|result| !result.is_null())
                && frame.get("aborted") != Some(&Value::Bool(true)) =>
        {
            Some("Compacted context".into())
        }
        "auto_retry_start" => Some(
            match (
                number_field(frame, "attempt").filter(|n| *n != 0.0),
                number_field(frame, "maxAttempts").filter(|n| *n != 0.0),
            ) {
                (Some(attempt), Some(max)) => format!("Retrying ({attempt}/{max})…"),
                _ => "Retrying…".into(),
            },
        ),
        "extension_error" => Some(
            str_field(frame, "error")
                .unwrap_or("Pi extension error")
                .to_owned(),
        ),
        _ => None,
    }
}

pub(crate) fn content_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                Value::String(text) => Some(text.as_str()),
                other => str_field(other, "text"),
            })
            .collect(),
        _ => String::new(),
    }
}

pub(crate) fn last_fork_entry(data: &Value) -> Option<String> {
    data.get("messages")?
        .as_array()?
        .iter()
        .filter_map(|message| str_field(message, "entryId"))
        .next_back()
        .map(str::to_owned)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UiRequest {
    Confirm {
        id: String,
        title: String,
        message: String,
    },
    Select {
        id: String,
        title: String,
        options: Vec<String>,
    },
    Text {
        id: String,
        title: String,
    },
    Show {
        title: Option<String>,
    },
}

pub(crate) fn parse_ui_request(frame: &Value) -> Option<UiRequest> {
    if kind(frame) != Some("extension_ui_request") {
        return None;
    }
    let id = str_field(frame, "id")?.to_owned();
    let title = |fallback: &str| str_field(frame, "title").unwrap_or(fallback).to_owned();
    match str_field(frame, "method")? {
        "select" => Some(UiRequest::Select {
            title: title("Choose an option"),
            options: frame
                .get("options")
                .and_then(Value::as_array)
                .map(|options| {
                    options
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default(),
            id,
        }),
        "confirm" => Some(UiRequest::Confirm {
            title: title("Confirm"),
            message: str_field(frame, "message").unwrap_or_default().to_owned(),
            id,
        }),
        method @ ("input" | "editor") => Some(UiRequest::Text {
            title: title(method),
            id,
        }),
        "notify" => Some(UiRequest::Show {
            title: str_field(frame, "message").map(str::to_owned),
        }),
        _ => None,
    }
}

pub(crate) fn dialog_timeout(frame: &Value) -> Option<Duration> {
    count_field(frame, "timeout")
        .filter(|ms| *ms > 0)
        .map(Duration::from_millis)
}

impl UiRequest {
    pub(crate) fn reply_id(&self) -> Option<&str> {
        match self {
            Self::Confirm { id, .. } | Self::Select { id, .. } | Self::Text { id, .. } => Some(id),
            Self::Show { .. } => None,
        }
    }

    pub(crate) fn title(&self) -> String {
        let text = match self {
            Self::Confirm { title, message, .. } => [title.as_str(), message.as_str()]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" — "),
            Self::Select { title, .. } | Self::Text { title, .. } => title.clone(),
            Self::Show { title } => title.clone().unwrap_or_else(|| "Pi extension".into()),
        };
        strip_ansi(&text)
    }

    pub(crate) fn response(&self, allow: bool, value: Option<&str>) -> Value {
        let id = match self {
            Self::Confirm { id, .. } => {
                return json!({"type": "extension_ui_response", "id": id, "confirmed": allow});
            }
            Self::Select { id, .. } | Self::Text { id, .. } => id.as_str(),
            Self::Show { .. } => "",
        };
        match value {
            Some(value) if allow => {
                json!({"type": "extension_ui_response", "id": id, "value": value})
            }
            _ => json!({"type": "extension_ui_response", "id": id, "cancelled": true}),
        }
    }
}

pub(crate) fn strip_ansi(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        let next = chars.get(at + 1).copied();
        if c == '\u{9d}' || (c == '\x1b' && next == Some(']')) {
            let body = if c == '\x1b' { at + 2 } else { at + 1 };
            if let Some(end) = osc_end(&chars, body) {
                at = end;
                continue;
            }
        }
        if c == '\u{9b}' || (c == '\x1b' && next == Some('[')) {
            let mut end = if c == '\x1b' { at + 2 } else { at + 1 };
            while chars.get(end).is_some_and(|c| ('0'..='?').contains(c)) {
                end += 1;
            }
            while chars.get(end).is_some_and(|c| (' '..='/').contains(c)) {
                end += 1;
            }
            if chars.get(end).is_some_and(|c| ('@'..='~').contains(c)) {
                at = end + 1;
                continue;
            }
        }
        out.push(c);
        at += 1;
    }
    out
}

fn osc_end(chars: &[char], from: usize) -> Option<usize> {
    let mut at = from;
    loop {
        match chars.get(at)? {
            '\x07' | '\u{9c}' => return Some(at + 1),
            '\x1b' => return (chars.get(at + 1) == Some(&'\\')).then_some(at + 2),
            _ => at += 1,
        }
    }
}

pub(crate) fn prompt_content(
    text: &str,
    attachments: &[TurnAttachment],
) -> Result<Map<String, Value>, HarnessError> {
    let text = attachments::prompt_text(text, attachments);
    let mut parts = Vec::new();
    if !text.is_empty() {
        parts.push(text.to_owned());
    }
    let mut images = Vec::new();
    for attachment in attachments {
        match attachment_part(attachment)? {
            Part::Image(image) => images.push(image),
            Part::Text(line) => parts.push(line),
        }
    }
    let mut content = Map::new();
    content.insert("message".into(), Value::String(parts.join("\n\n")));
    if !images.is_empty() {
        content.insert("images".into(), Value::Array(images));
    }
    Ok(content)
}

pub(crate) fn is_empty_content(content: &Map<String, Value>) -> bool {
    content
        .get("message")
        .and_then(Value::as_str)
        .is_none_or(str::is_empty)
        && !content.contains_key("images")
}

enum Part {
    Image(Value),
    Text(String),
}

fn attachment_part(attachment: &TurnAttachment) -> Result<Part, HarnessError> {
    attachments::local_path(attachment, false)?;
    if let Some((mime, bytes)) = attachments::inline_image(attachment)? {
        return Ok(Part::Image(json!({
            "type": "image",
            "data": STANDARD.encode(bytes),
            "mimeType": mime,
        })));
    }
    Ok(Part::Text(attachments::path_text(
        attachment,
        FolderMime::Exact,
    )))
}

pub(crate) fn models_from_rpc_data(data: &Value, enabled: Option<&[String]>) -> Vec<ModelInfo> {
    let list = data
        .get("models")
        .and_then(Value::as_array)
        .or_else(|| data.as_array());
    let mut seen = HashSet::new();
    let mut models: Vec<ModelInfo> = list
        .into_iter()
        .flatten()
        .filter_map(|model| {
            let id = model_id(model)?;
            if !seen.insert(id.clone()) {
                return None;
            }
            let reasons = model.get("reasoning") == Some(&Value::Bool(true));
            let provider = str_field(model, "provider").unwrap_or_default();
            Some(ModelInfo {
                name: str_field(model, "name")
                    .or_else(|| str_field(model, "id"))
                    .unwrap_or_default()
                    .to_owned(),
                description: None,
                provider: Some(ModelProvider {
                    id: provider.to_owned(),
                    name: provider_name(provider),
                }),
                hidden: false,
                default: false,
                context_window: count_field(model, "contextWindow").filter(|n| *n > 0),
                settings: reasons
                    .then(|| thinking_setting(model))
                    .into_iter()
                    .collect(),
                id,
            })
        })
        .collect();
    if let Some(patterns) = enabled {
        scope::hide_unscoped(patterns, &mut models);
    }
    models.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
    });
    models
}

fn provider_name(id: &str) -> String {
    let known = match id {
        "amazon-bedrock" => "Amazon Bedrock",
        "ant-ling" => "Ant Ling",
        "cloudflare-ai-gateway" => "Cloudflare AI Gateway",
        "cloudflare-workers-ai" => "Cloudflare Workers AI",
        "deepseek" => "DeepSeek",
        "github-copilot" => "GitHub Copilot",
        "google-vertex" => "Google Vertex AI",
        "huggingface" => "Hugging Face",
        "kimi-coding" => "Kimi For Coding",
        "minimax" => "MiniMax",
        "minimax-cn" => "MiniMax CN",
        "moonshotai" => "Moonshot AI",
        "moonshotai-cn" => "Moonshot AI CN",
        "nvidia" => "NVIDIA",
        "openai" => "OpenAI",
        "openai-codex" => "OpenAI Codex",
        "opencode" => "OpenCode Zen",
        "opencode-go" => "OpenCode Go",
        "openrouter" => "OpenRouter",
        "qwen-token-plan-cn" => "Qwen Token Plan CN",
        "typesafe" => "TypeSafe",
        "vercel-ai-gateway" => "Vercel AI Gateway",
        "xai" => "xAI",
        "xiaomi-token-plan-ams" => "Xiaomi Token Plan AMS",
        "xiaomi-token-plan-cn" => "Xiaomi Token Plan CN",
        "xiaomi-token-plan-sgp" => "Xiaomi Token Plan SGP",
        "zai" => "Z.AI",
        "zai-coding-cn" => "Z.AI Coding CN",
        other => {
            return other
                .split(['-', '_'])
                .filter(|word| !word.is_empty())
                .map(|word| {
                    let mut chars = word.chars();
                    chars.next().map_or_else(String::new, |first| {
                        first.to_uppercase().collect::<String>() + chars.as_str()
                    })
                })
                .collect::<Vec<_>>()
                .join(" ");
        }
    };
    known.to_owned()
}

fn thinking_setting(model: &Value) -> ModelSetting {
    let map = model.get("thinkingLevelMap");
    let supported: Vec<&str> = THINKING_LEVELS
        .iter()
        .copied()
        .filter(|level| match map.and_then(|map| map.get(*level)) {
            Some(Value::Null) => false,
            None => !matches!(*level, "xhigh" | "max"),
            Some(_) => true,
        })
        .collect();
    let medium = THINKING_LEVELS
        .iter()
        .position(|level| *level == "medium")
        .unwrap_or_default();
    let default = THINKING_LEVELS[medium..]
        .iter()
        .chain(THINKING_LEVELS[..medium].iter().rev())
        .find(|level| supported.contains(level))
        .copied()
        .unwrap_or("off");
    let options = supported
        .iter()
        .map(|level| SettingChoice::new(*level, thinking_label(level)))
        .collect();
    ModelSetting::select("thinking", "Thinking", default.into(), options)
}

fn thinking_label(level: &str) -> String {
    match level {
        "xhigh" => "Extra High".into(),
        other => {
            let mut chars = other.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        }
    }
}

pub(crate) fn skills_from_rpc_data(data: &Value) -> Result<Vec<NativeCommand>, String> {
    let commands = data
        .get("commands")
        .and_then(Value::as_array)
        .ok_or_else(|| "Pi get_commands returned no commands array".to_owned())?;
    let mut seen = HashSet::new();
    Ok(commands
        .iter()
        .filter(|command| command.get("source").and_then(Value::as_str) == Some("skill"))
        .filter_map(|command| {
            let invocation = command.get("name")?.as_str()?;
            let name = invocation.strip_prefix("skill:")?;
            if name.is_empty() || !seen.insert(invocation.to_owned()) {
                return None;
            }
            Some(NativeCommand {
                name: invocation.to_owned(),
                description: command
                    .get("description")
                    .and_then(Value::as_str)
                    .filter(|text| !text.is_empty())
                    .map(str::to_owned),
                hint: None,
            })
        })
        .collect())
}

#[cfg(test)]
mod tests;
