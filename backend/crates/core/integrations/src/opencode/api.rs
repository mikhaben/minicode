use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use super::protocol::{ModelSlug, PromptPart};
use minicode_harness::shared::http_sse::HttpError;

pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) const SUMMARIZE_TIMEOUT: Duration = Duration::from_secs(30 * 60);

pub(crate) const ABORT_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) const DIRECTORY_HEADER: &str = "x-opencode-directory";

pub(crate) const UNAUTHENTICATED: &str =
    "This OpenCode server accepted a request without its password. Update OpenCode.";

pub(crate) const STEER_ID_PREFIX: &str = "msg_minicode_steer_";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Generation {
    pub session: String,
    pub model: Option<ModelSlug>,
    pub agent: String,
    pub variant: Option<String>,
    pub prompt: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PromptBody {
    pub session: String,
    pub model: ModelSlug,
    pub agent: Option<String>,
    pub variant: Option<String>,
    pub parts: Vec<PromptPart>,
}

impl PromptBody {
    pub(crate) fn text(&self) -> String {
        let texts: Vec<&str> = self
            .parts
            .iter()
            .filter_map(|part| match part {
                PromptPart::Text(text) => Some(text.as_str()),
                PromptPart::File { .. } => None,
            })
            .collect();
        texts.join("\n")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RevertOutcome {
    Done,
    Uncertain { reason: String },
}

pub(crate) struct Reconciliation {
    pub status: Value,
    pub delivered: Vec<String>,
    pub active: Vec<String>,
    pub recovery: Recovery,
}

#[derive(Default)]
pub(crate) struct Recovery {
    pub child_starts: Vec<(String, Option<u64>)>,
    pub frames: Vec<Value>,
    pub outcome: Option<Value>,
    pub unmarked: Option<Value>,
    pub listed: HashSet<String>,
    pub complete: bool,
}

pub(crate) fn unwrap_data(value: Option<Value>) -> Value {
    match value {
        Some(Value::Object(mut map)) if map.contains_key("data") => {
            map.remove("data").unwrap_or(Value::Null)
        }
        Some(value) => value,
        None => Value::Null,
    }
}

pub(crate) fn listed_status(statuses: Value, id: &str, route: &str) -> Result<Value, HttpError> {
    let Value::Object(mut statuses) = statuses else {
        return Err(HttpError::Decode(format!(
            "OpenCode's {route} answer is not a map of sessions."
        )));
    };
    match statuses.remove(id) {
        None => Ok(json!({"type": "idle"})),
        Some(status) if status.get("type").and_then(Value::as_str).is_some() => Ok(status),
        Some(_) => Err(HttpError::Decode(format!(
            "OpenCode's {route} entry has no status type."
        ))),
    }
}

pub(crate) fn describe(error: &HttpError) -> String {
    let HttpError::Status { status, body } = error else {
        return error.to_string();
    };
    let parsed: Option<Value> = serde_json::from_str(body).ok();
    let message = parsed.as_ref().and_then(|value| {
        [
            value.get("message"),
            value.pointer("/error/message"),
            value.pointer("/data/message"),
        ]
        .into_iter()
        .flatten()
        .find_map(|m| m.as_str().map(str::trim).filter(|m| !m.is_empty()))
        .map(str::to_owned)
    });
    message
        .or_else(|| Some(body.trim().to_owned()).filter(|b| !b.is_empty()))
        .unwrap_or_else(|| format!("OpenCode HTTP {status}"))
}

pub(crate) fn is_not_found(error: &HttpError) -> bool {
    matches!(error, HttpError::Status { status: 404, .. })
        || matches!(error, HttpError::Status { body, .. } if body.contains("NotFoundError"))
}

pub(crate) fn is_unsupported(error: &HttpError) -> bool {
    matches!(error, HttpError::Decode(_))
        || matches!(error, HttpError::Status { status, .. } if (400..500).contains(status))
}

pub(crate) fn is_definite(error: &HttpError) -> bool {
    matches!(
        error,
        HttpError::Status { .. } | HttpError::NotLoopback { .. }
    )
}

pub(crate) fn session_id(session: &Value) -> Option<String> {
    session
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .map(str::to_owned)
}

pub(crate) fn session_directory(session: &Value) -> Option<String> {
    session
        .get("directory")
        .and_then(Value::as_str)
        .filter(|dir| !dir.trim().is_empty())
        .map(str::to_owned)
}

pub(crate) fn directory(cwd: &Path) -> String {
    cwd.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_show_their_message_and_not_found_is_recognized() {
        let error = HttpError::Status {
            status: 403,
            body: r#"{"message":"Policy refused"}"#.into(),
        };
        assert_eq!(describe(&error), "Policy refused");
        let plain = HttpError::Status {
            status: 500,
            body: "Permission reply failed".into(),
        };
        assert_eq!(describe(&plain), "Permission reply failed");
        assert!(!is_not_found(&plain));
        let empty = HttpError::Status {
            status: 502,
            body: String::new(),
        };
        assert_eq!(describe(&empty), "OpenCode HTTP 502");
        assert!(is_not_found(&HttpError::Status {
            status: 404,
            body: String::new()
        }));
        assert!(is_not_found(&HttpError::Status {
            status: 400,
            body: r#"{"name":"NotFoundError"}"#.into()
        }));
        assert!(is_definite(&plain));
        assert!(!is_definite(&HttpError::Timeout { limit_ms: 1 }));
    }

    #[test]
    fn a_listed_status_is_the_sessions_own_and_absent_is_idle() {
        let statuses = json!({"ses_other": {"type": "idle"}, "ses_1": {"type": "busy"}});
        assert_eq!(
            listed_status(statuses, "ses_1", "/session/status").expect("listed"),
            json!({"type": "busy"})
        );
        let active = json!({"ses_other": {"type": "running"}});
        assert_eq!(
            listed_status(active, "ses_1", "/api/session/active").expect("listed"),
            json!({"type": "idle"})
        );
        assert!(matches!(
            listed_status(json!({"ses_1": null}), "ses_1", "/session/status"),
            Err(HttpError::Decode(_))
        ));
        let error = listed_status(json!([]), "ses_1", "/session/status").expect_err("not a map");
        assert!(matches!(error, HttpError::Decode(_)), "{error:?}");
    }
}
