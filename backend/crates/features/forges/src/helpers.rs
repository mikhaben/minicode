use std::cmp::Ordering;
use std::fmt::Write;

use serde_json::Value;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::ForgeId;
use minicode_protocol::inbox::{InboxComment, InboxItem, InboxKind};

const MAX_SAFE_INTEGER: i64 = (1 << 53) - 1;

pub(crate) fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

pub(crate) fn at<'a>(value: &'a Value, path: &[&str]) -> Option<&'a Value> {
    path.iter()
        .try_fold(value, |node, key| node.as_object()?.get(*key))
}

pub(crate) fn text(value: &Value, path: &[&str]) -> String {
    at(value, path)
        .and_then(Value::as_str)
        .map(|found| found.trim().to_owned())
        .unwrap_or_default()
}

pub(crate) fn number(value: &Value, path: &[&str]) -> i64 {
    at(value, path).and_then(safe_integer).unwrap_or(0)
}

pub(crate) fn is_number(value: &Value, path: &[&str]) -> bool {
    at(value, path).is_some_and(Value::is_number)
}

fn safe_integer(value: &Value) -> Option<i64> {
    if let Some(integer) = value.as_i64() {
        return (-MAX_SAFE_INTEGER..=MAX_SAFE_INTEGER)
            .contains(&integer)
            .then_some(integer);
    }
    let float = value.as_f64()?;
    (float.fract() == 0.0 && float.abs() <= MAX_SAFE_INTEGER as f64).then_some(float as i64)
}

pub(crate) fn array<'a>(value: &'a Value, path: &[&str]) -> &'a [Value] {
    at(value, path)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

pub(crate) fn rows<'a>(
    value: &'a Value,
    path: &[&str],
    message: &str,
) -> Result<&'a [Value], BackendError> {
    at(value, path)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .ok_or_else(|| BackendError::new(ErrorCode::Unavailable, message))
}

pub(crate) fn redact_value(value: Value, secrets: &[String]) -> Value {
    match value {
        Value::String(text) => Value::String(redact(&text, secrets)),
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|item| redact_value(item, secrets))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, item)| (key, redact_value(item, secrets)))
                .collect(),
        ),
        other => other,
    }
}

pub(crate) fn redact(text: &str, secrets: &[String]) -> String {
    secrets
        .iter()
        .filter(|secret| !secret.is_empty())
        .fold(text.to_owned(), |redacted, secret| {
            redacted.replace(secret.as_str(), "[redacted]")
        })
}

pub(crate) fn encode_component(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

pub fn normalize_project_path(path: &str) -> String {
    let bytes = path.as_bytes();
    let drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    let windows = drive || path.starts_with("\\\\") || path.starts_with("//");
    let slashed = if windows {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    };
    match slashed.trim_end_matches('/') {
        "" => "/".to_owned(),
        trimmed => trimmed.to_owned(),
    }
}

pub fn locale_cmp(a: &str, b: &str) -> Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| a.cmp(b))
}

pub fn timestamp_ms(raw: &str) -> i64 {
    parse_timestamp_ms(raw).unwrap_or(0)
}

pub fn parse_timestamp_ms(raw: &str) -> Option<i64> {
    raw.trim()
        .parse::<jiff::Timestamp>()
        .ok()
        .map(|at| at.as_millisecond())
}

pub(crate) fn blank_item(provider: ForgeId, kind: InboxKind) -> InboxItem {
    InboxItem {
        provider,
        kind,
        number: 0,
        title: String::new(),
        url: String::new(),
        state: String::new(),
        updated_at: String::new(),
        labels: Vec::new(),
        assignees: Vec::new(),
        draft: false,
        repo: String::new(),
        project_path: String::new(),
        state_reason: None,
        created_at: None,
        attention_reason: None,
        unread: None,
        notification_id: None,
        author: None,
        author_bot: None,
    }
}

pub(crate) fn plain_comment(
    id: String,
    author: String,
    author_avatar_url: String,
    body: String,
    created_at: String,
    url: String,
) -> InboxComment {
    InboxComment {
        id,
        kind: "comment".to_owned(),
        author,
        author_avatar_url,
        body,
        created_at,
        url,
        state: String::new(),
        path: String::new(),
        line: None,
        resolved: false,
        thread_id: String::new(),
        replies: Vec::new(),
    }
}
