use minicode_protocol::accounts::UsageFailureReason;

use super::*;

const LIMIT_KINDS: [&str; 4] = [
    "provider.quota",
    "provider.go-limit",
    "provider.free-limit",
    "provider.chatgpt-limit",
];

const ACCOUNT_KINDS: [&str; 2] = ["provider.budget-limit", "provider.model-budget-limit"];

const ZEN_ACCOUNT_ERRORS: [&str; 3] = ["CreditsError", "MonthlyLimitError", "UserLimitError"];

const ZEN_ACCOUNT_MESSAGES: [(&str, UsageFailureReason); 5] = [
    ("Insufficient balance", UsageFailureReason::CreditsExhausted),
    ("No payment method", UsageFailureReason::CreditsExhausted),
    (
        "reached its monthly spending limit",
        UsageFailureReason::CreditsExhausted,
    ),
    (
        "reached your monthly spending limit",
        UsageFailureReason::CreditsExhausted,
    ),
    (
        "Request blocked by upstream provider",
        UsageFailureReason::AccountRestricted,
    ),
];

const OPENCODE_RETRY_AFTER_MAX_MS: i64 = 3_888_000_000;

const PAYMENT_REQUIRED: u64 = 402;

pub(super) fn ending(kind: Option<&str>, error: Option<&Value>, message: String) -> Ending {
    let response = error
        .and_then(|error| error.pointer("/response/body"))
        .and_then(Value::as_str)
        .and_then(|body| serde_json::from_str::<Value>(body).ok());
    let cause = response.as_ref().and_then(|body| {
        body.get("error")
            .or_else(|| body.pointer("/response/error"))
    });
    if kind.is_some_and(|kind| kind.starts_with("provider."))
        && cause
            .and_then(|cause| cause.get("code"))
            .and_then(Value::as_str)
            == Some("subscription_sharing_usage_limit_exceeded")
    {
        return Ending::QuotaExceeded(message, retry_after_ms(error));
    }
    match kind {
        Some("provider.auth") => match account_refusal(cause, &message) {
            Some(reason) => Ending::AccountBlocked(message, reason),
            None => Ending::Unauthorized(message),
        },
        Some(kind) if ACCOUNT_KINDS.contains(&kind) => {
            Ending::AccountBlocked(message, UsageFailureReason::CreditsExhausted)
        }
        Some("provider.quota") if status(error) == Some(PAYMENT_REQUIRED) => {
            Ending::AccountBlocked(message, UsageFailureReason::CreditsExhausted)
        }
        Some(kind) if LIMIT_KINDS.contains(&kind) => {
            Ending::QuotaExceeded(message, retry_after_ms(error))
        }
        Some(kind) => match unavailable(kind) {
            Some(reason) => Ending::Unavailable(message, reason),
            None => Ending::Failed(message),
        },
        None => Ending::Failed(message),
    }
}

fn status(error: Option<&Value>) -> Option<u64> {
    error?.get("status")?.as_u64()
}

fn retry_after_ms(error: Option<&Value>) -> Option<i64> {
    let ms = error?.get("retryAfterMs")?.as_i64()?;
    if (0..=OPENCODE_RETRY_AFTER_MAX_MS).contains(&ms) {
        return Some(ms);
    }
    tracing::warn!(
        event = "harness.opencode.retry_after_dropped",
        subsystem = "opencode",
        retry_after_ms = ms,
        "OpenCode sent a retryAfterMs outside 0..={OPENCODE_RETRY_AFTER_MAX_MS}, asked for {ms}; the limit is kept without a reset time"
    );
    None
}

fn account_refusal(cause: Option<&Value>, message: &str) -> Option<UsageFailureReason> {
    if cause
        .and_then(|cause| cause.get("type"))
        .and_then(Value::as_str)
        .is_some_and(|kind| ZEN_ACCOUNT_ERRORS.contains(&kind))
    {
        return Some(UsageFailureReason::CreditsExhausted);
    }
    ZEN_ACCOUNT_MESSAGES
        .iter()
        .find(|(text, _)| message.contains(text))
        .map(|(_, reason)| *reason)
}
