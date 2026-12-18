use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::LimitExceeded;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[schemars(
    description = "A closed set of codes, serialized as plain snake_case strings. A code from a newer peer\ndecodes as `unknown`."
)]
pub enum ErrorCode {
    BadRequest,
    Forbidden,
    NotFound,
    Conflict,
    Busy,
    LimitExceeded,
    Unsupported,
    Unavailable,
    Timeout,
    Cancelled,
    InteractionRequired,
    Internal,
    #[serde(other)]
    Unknown,
}

impl ErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            ErrorCode::BadRequest => "bad_request",
            ErrorCode::Forbidden => "forbidden",
            ErrorCode::NotFound => "not_found",
            ErrorCode::Conflict => "conflict",
            ErrorCode::Busy => "busy",
            ErrorCode::LimitExceeded => "limit_exceeded",
            ErrorCode::Unsupported => "unsupported",
            ErrorCode::Unavailable => "unavailable",
            ErrorCode::Timeout => "timeout",
            ErrorCode::Cancelled => "cancelled",
            ErrorCode::InteractionRequired => "interaction_required",
            ErrorCode::Internal => "internal",
            ErrorCode::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, thiserror::Error)]
#[serde(rename_all = "camelCase")]
#[schemars(
    rename = "WireError",
    description = "A failure with an explicit code, never derived from the message text.\n\n`reason` is an open snake_case string each method documents (`local_only`,\n`command_signature_mismatch`, …). `uncertain` is true only when an effect may have happened."
)]
#[error("{message}")]
pub struct BackendError {
    pub code: ErrorCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub message: String,
    pub retryable: bool,
    pub uncertain: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<Box<LimitInfo>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(
        description = "What the refused command found in place of what it expected, typed by the `reason` the\nmethod documents: `queued_message_changed` carries the queued message as the machine has it."
    )]
    pub current: Option<Box<serde_json::Value>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[schemars(
    description = "The limit a `limit_exceeded` error hit: its name, its maximum and what was asked for."
)]
pub struct LimitInfo {
    pub name: String,
    pub max: u64,
    pub actual: u64,
}

impl fmt::Display for LimitInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}={}, asked for {}", self.name, self.max, self.actual)
    }
}

impl From<LimitExceeded> for LimitInfo {
    fn from(exceeded: LimitExceeded) -> LimitInfo {
        LimitInfo {
            name: exceeded.name.to_owned(),
            max: exceeded.limit,
            actual: exceeded.actual,
        }
    }
}

impl BackendError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> BackendError {
        BackendError {
            code,
            reason: None,
            message: message.into(),
            retryable: false,
            uncertain: false,
            limit: None,
            current: None,
        }
    }

    #[must_use]
    pub fn with_reason(mut self, reason: &'static str) -> BackendError {
        self.reason = Some(reason.to_owned());
        self
    }

    #[must_use]
    pub fn with_current(mut self, current: serde_json::Value) -> BackendError {
        self.current = Some(Box::new(current));
        self
    }

    #[must_use]
    pub fn uncertain(mut self) -> BackendError {
        self.uncertain = true;
        self
    }

    #[must_use]
    pub fn retryable(mut self) -> BackendError {
        self.retryable = true;
        self
    }

    pub fn limit(exceeded: LimitExceeded, sentence: &str) -> BackendError {
        let limit = LimitInfo::from(exceeded);
        BackendError {
            message: format!("{sentence} {limit}"),
            limit: Some(Box::new(limit)),
            ..BackendError::new(ErrorCode::LimitExceeded, "")
        }
    }
}
