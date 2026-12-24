use minicode_harness::api::{HarnessError, is_auth_failure};
use minicode_protocol::accounts::UsageFailureReason;
use minicode_protocol::sessions::FallbackReason;
use serde_json::Value;

use super::{UNAUTHORIZED, str_field};

pub(crate) const REFRESH_TOKEN_REUSED: &str = "Another process already refreshed this Codex login, so this session's copy of its refresh token was spent.";

const CODEX_REFRESH_FAILED: &str = "Your access token could not be refreshed";

const ACCOUNT_REFUSALS: [(&str, UsageFailureReason); 4] = [
    (
        "Quota exceeded. Check your plan and billing details.",
        UsageFailureReason::CreditsExhausted,
    ),
    (
        "To use Codex with your ChatGPT plan, upgrade to Plus",
        UsageFailureReason::NoSubscription,
    ),
    (
        "Your workspace is out of credits.",
        UsageFailureReason::CreditsExhausted,
    ),
    (
        "You hit your spend cap",
        UsageFailureReason::CreditsExhausted,
    ),
];

const ROUTING_TIMED_OUT: &str = "workspace routing discovery timed out";

pub(crate) fn routing_timed_out(error: &Value) -> bool {
    str_field(error, "codexErrorInfo") == Some("other")
        && str_field(error, "message") == Some(ROUTING_TIMED_OUT)
}

pub(crate) fn unavailable(error: &Value) -> Option<FallbackReason> {
    if routing_timed_out(error) {
        return Some(FallbackReason::Unreachable);
    }
    let (variant, status) = match error.get("codexErrorInfo")? {
        Value::String(info) => (info.as_str(), None),
        Value::Object(info) => {
            let (variant, fields) = info.iter().next()?;
            let status = fields.get("httpStatusCode").and_then(Value::as_u64);
            (variant.as_str(), status)
        }
        _ => return None,
    };
    let by_status = |unreachable: FallbackReason| match status {
        None => Some(unreachable),
        Some(429) => Some(FallbackReason::RateLimited),
        Some(500..=599) => Some(FallbackReason::Overloaded),
        Some(_) => None,
    };
    match variant {
        "serverOverloaded"
        | "internalServerError"
        | "flexUnavailable"
        | "policyCapacityUnavailable" => Some(FallbackReason::Overloaded),
        "rateLimitExceeded" => Some(FallbackReason::RateLimited),
        "usageLimitExceeded" if account_block(error).is_some() => Some(FallbackReason::Billing),
        "usageLimitExceeded" => Some(FallbackReason::UsageLimit),
        "modelNotFound" => Some(FallbackReason::ModelUnavailable),
        "httpConnectionFailed" | "responseStreamConnectionFailed" => {
            by_status(FallbackReason::Unreachable)
        }
        "responseTooManyFailedAttempts" => by_status(FallbackReason::Overloaded),
        _ => None,
    }
}

pub(super) fn error_info(turn: &Value) -> &Value {
    turn.get("error").unwrap_or(&Value::Null)
}

pub(super) fn is_usage_limit(error: &Value) -> bool {
    match error.get("codexErrorInfo") {
        Some(Value::String(info)) => info == "usageLimitExceeded",
        Some(Value::Object(info)) => info.contains_key("usageLimitExceeded"),
        _ => false,
    }
}

pub(super) fn account_block(error: &Value) -> Option<UsageFailureReason> {
    if !is_usage_limit(error) {
        return None;
    }
    let message = readable(str_field(error, "message")?);
    ACCOUNT_REFUSALS
        .iter()
        .find(|(text, _)| message.contains(text))
        .map(|(_, reason)| *reason)
}

pub(super) fn signed_out(message: Option<&str>) -> String {
    match message.map(readable) {
        Some(text) if text.contains("refresh token was already used") => {
            REFRESH_TOKEN_REUSED.to_owned()
        }
        Some(text) if text.contains(CODEX_REFRESH_FAILED) => text,
        _ => UNAUTHORIZED.to_owned(),
    }
}

pub(super) fn is_unauthorized(error: &Value) -> bool {
    match error.get("codexErrorInfo") {
        Some(Value::String(info)) => info == "unauthorized",
        Some(Value::Object(info)) => {
            info.contains_key("unauthorized")
                || info.values().any(|variant| {
                    variant.get("httpStatusCode").and_then(Value::as_u64) == Some(401)
                })
        }
        _ => false,
    }
}

pub(super) fn readable(message: &str) -> String {
    serde_json::from_str::<Value>(message)
        .ok()
        .as_ref()
        .and_then(|body| body.get("error"))
        .and_then(|error| str_field(error, "message"))
        .filter(|inner| !inner.trim().is_empty())
        .unwrap_or(message)
        .to_owned()
}

pub(crate) fn remote_refusal(message: String, data: Option<&Value>) -> HarnessError {
    let unauthorized = data.is_some_and(|data| {
        is_unauthorized(data) || data.get("error").is_some_and(is_unauthorized)
    });
    if unauthorized || is_auth_failure(&message) {
        HarnessError::NotAuthenticated { hint: message }
    } else {
        HarnessError::Failed { message }
    }
}
