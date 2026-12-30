const NOTICE_LEADS: [&str; 3] = [
    "Individual quota reached",
    "You have exhausted your quota on this model",
    "You have exhausted your capacity on this model",
];

const EXECUTOR_LEAD: &str = "agent executor error:";
const CONSTRUCT_EXECUTOR_LEAD: &str = "failed to construct executor:";
const NETWORK_ISSUE_NOTICE: &str =
    "There was a network issue connecting to the server, please try again.";
const INVALID_OUTPUT_NOTICE: &str = "Model produced invalid output.";
const POISONED_MARKERS: [&str; 3] = [
    "mediaresolve: request inline media budget exceeded",
    "corrupted thought signature",
    "failed to rebuild agent:",
];

const WARNING_SIGN: char = '\u{26a0}';

const MAX_NOTICE_CHARS: usize = 2_048;

const QUOTA_WORDS: [&str; 7] = [
    "individual quota reached",
    "exhausted your quota on this model",
    "exhausted your capacity on this model",
    "resource_exhausted",
    "exceeded your current quota",
    "quota exceeded for",
    "usage limit reached",
];

const RESET_LEADS: [&str; 4] = ["resets in ", "reset in ", "reset after ", "retry in "];

const MAX_WAIT_PARTS: usize = 6;

pub(crate) fn is_notice(text: &str) -> bool {
    warning_body(text).is_some_and(|rest| {
        NOTICE_LEADS.iter().any(|lead| {
            rest.strip_prefix(lead)
                .is_some_and(|after| !after.starts_with(|c: char| c.is_alphanumeric()))
        }) || (rest.starts_with(EXECUTOR_LEAD) && names_quota(rest))
    })
}

pub(super) fn executor_warning(text: &str) -> bool {
    warning_body(text).is_some_and(|rest| {
        rest.starts_with(EXECUTOR_LEAD) || rest.starts_with(CONSTRUCT_EXECUTOR_LEAD)
    })
}

pub(super) fn is_retry_notice(text: &str) -> bool {
    warning_body(text).is_some_and(|rest| rest == INVALID_OUTPUT_NOTICE)
}

pub(super) fn names_validation_required(text: &str) -> bool {
    text.contains("VALIDATION_REQUIRED")
}

pub(super) fn names_poisoned_conversation(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    POISONED_MARKERS.iter().any(|marker| lower.contains(marker))
}

pub(super) fn terminal_error(text: &str) -> Option<&str> {
    let body = warning_body(text)?;
    if parse_google_rpc_status(body).is_some()
        || parse_request_failed(body)
        || body == NETWORK_ISSUE_NOTICE
        || starts_with_validation_required(body)
        || starts_with_poisoned_conversation(body)
    {
        return Some(body);
    }
    body.strip_prefix(EXECUTOR_LEAD)
        .or_else(|| body.strip_prefix(CONSTRUCT_EXECUTOR_LEAD))
        .is_some_and(|rest| !rest.trim().is_empty())
        .then_some(body)
}

fn parse_request_failed(body: &str) -> bool {
    let Some(rest) = body.strip_prefix("request failed (code ") else {
        return false;
    };
    let Some((code, tail)) = rest.split_once(')') else {
        return false;
    };
    let Ok(code) = code.parse::<u16>() else {
        return false;
    };
    (400..=599).contains(&code)
        && (tail.is_empty() || tail.strip_prefix(':').is_some_and(|d| !d.trim().is_empty()))
}

fn starts_with_validation_required(body: &str) -> bool {
    let Some(rest) = body.strip_prefix("VALIDATION_REQUIRED") else {
        return false;
    };
    rest.is_empty() || rest.starts_with(':') || rest.starts_with(" (")
}

fn starts_with_poisoned_conversation(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    lower.starts_with("mediaresolve: request inline media budget exceeded")
        || lower.starts_with("corrupted thought signature")
        || lower
            .strip_prefix("failed to rebuild agent:")
            .is_some_and(|rest| !rest.trim().is_empty())
}

fn parse_google_rpc_status(body: &str) -> Option<(&str, u16, &str)> {
    let (status, rest) = body.split_once(" (code ")?;
    let (code, detail) = rest.split_once("): ")?;
    let code: u16 = code.parse().ok()?;
    let detail = detail.trim();
    if detail.is_empty() {
        return None;
    }
    google_rpc_http_matches(status, code).then_some((status, code, detail))
}

fn google_rpc_http_matches(status: &str, code: u16) -> bool {
    matches!(
        (status, code),
        (
            "INVALID_ARGUMENT" | "FAILED_PRECONDITION" | "OUT_OF_RANGE",
            400
        ) | ("UNAUTHENTICATED", 401)
            | ("PERMISSION_DENIED", 403)
            | ("NOT_FOUND", 404)
            | ("ALREADY_EXISTS" | "ABORTED", 409)
            | ("RESOURCE_EXHAUSTED", 429)
            | ("INTERNAL" | "UNKNOWN" | "DATA_LOSS", 500)
            | ("UNIMPLEMENTED", 501)
            | ("UNAVAILABLE", 503)
            | ("DEADLINE_EXCEEDED", 504)
    )
}

fn warning_body(text: &str) -> Option<&str> {
    if text.chars().count() > MAX_NOTICE_CHARS {
        return None;
    }
    let line = text.trim();
    if line.contains('\n') {
        return None;
    }
    let rest = line.strip_prefix(WARNING_SIGN)?;
    let rest = rest.strip_prefix('\u{fe0f}').unwrap_or(rest);
    Some(rest.trim_start())
}

const GOOGLE_STATUS_ONLY: &str = "resource_exhausted";

const CAPACITY_REASON: &str = "model_capacity_exhausted";

const QUOTA_REASON: &str = "quota_exhausted";

pub(crate) fn names_quota(text: &str) -> bool {
    let lower = text.to_lowercase();
    !names_server_capacity(&lower) && QUOTA_WORDS.iter().any(|words| lower.contains(words))
}

pub(crate) fn names_capacity(text: &str) -> bool {
    names_server_capacity(&text.to_lowercase())
}

fn names_server_capacity(lower: &str) -> bool {
    lower.contains(CAPACITY_REASON)
        && !lower.contains(QUOTA_REASON)
        && !QUOTA_WORDS
            .iter()
            .filter(|words| **words != GOOGLE_STATUS_ONLY)
            .any(|words| lower.contains(words))
}

pub(crate) fn resets_at(text: &str, observed_at: i64) -> Option<i64> {
    let wait = reset_wait_ms(text)?;
    Some(observed_at.saturating_add(wait))
}

pub(crate) fn reset_wait_ms(text: &str) -> Option<i64> {
    let lower = text.to_lowercase();
    let start = RESET_LEADS
        .iter()
        .filter_map(|lead| lower.find(lead).map(|at| at + lead.len()))
        .min()?;
    let mut rest = lower[start..].trim_start();
    let mut total: f64 = 0.0;
    let mut parts = 0;
    while parts < MAX_WAIT_PARTS {
        let Some((amount, unit_ms, after)) = part(rest) else {
            break;
        };
        total += amount * unit_ms;
        parts += 1;
        rest = after;
    }
    (parts > 0 && total.is_finite() && total > 0.0 && total < i64::MAX as f64)
        .then(|| total.round() as i64)
}

fn part(text: &str) -> Option<(f64, f64, &str)> {
    let digits = text
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(text.len());
    if digits == 0 {
        return None;
    }
    let amount: f64 = text[..digits].parse().ok()?;
    let after_number = text[digits..].trim_start();
    let letters = after_number
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(after_number.len());
    let unit_ms = unit_ms(&after_number[..letters])?;
    let mut rest = after_number[letters..].trim_start();
    rest = rest.strip_prefix(',').unwrap_or(rest).trim_start();
    rest = rest.strip_prefix("and ").unwrap_or(rest).trim_start();
    Some((amount, unit_ms, rest))
}

fn unit_ms(unit: &str) -> Option<f64> {
    Some(match unit {
        "ms" | "millisecond" | "milliseconds" => 1.0,
        "s" | "sec" | "secs" | "second" | "seconds" => 1_000.0,
        "m" | "min" | "mins" | "minute" | "minutes" => 60_000.0,
        "h" | "hr" | "hrs" | "hour" | "hours" => 3_600_000.0,
        "d" | "day" | "days" => 86_400_000.0,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTICE: &str = "\u{26a0} Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 2h30m0s.";

    #[test]
    fn agy_notice_lines_are_notices_and_model_prose_is_not() {
        assert!(is_notice(NOTICE));
        assert!(is_notice(
            "\u{26a0} You have exhausted your quota on this model."
        ));
        assert!(!is_notice("Individual quota reached. Resets in 1h."));
        assert!(!is_notice(
            "\u{26a0} Individual quota reached.\nHere is the rest of my answer."
        ));
        assert!(!is_notice(
            "\u{26a0} Individual quota reachedness is a made-up word."
        ));
        assert!(!is_notice(&format!("{NOTICE}{}", " x".repeat(1_100))));
    }

    #[test]
    fn a_relative_reset_counts_from_the_observation_time() {
        assert_eq!(reset_wait_ms(NOTICE), Some(9_000_000));
        assert_eq!(resets_at(NOTICE, 1_000), Some(9_001_000));
        assert_eq!(
            reset_wait_ms("Please retry in 3 hours, and 5 minutes."),
            Some(11_100_000)
        );
        assert_eq!(reset_wait_ms("Resets in 45s"), Some(45_000));
    }

    #[test]
    fn no_reset_is_inferred_when_the_notice_names_none() {
        assert_eq!(
            reset_wait_ms("\u{26a0} You have exhausted your quota on this model."),
            None
        );
        assert_eq!(reset_wait_ms("Resets in soon"), None);
        assert_eq!(resets_at("Resets in 0s", 5), None);
    }

    #[test]
    fn quota_words_are_read_in_failure_text_but_disk_quota_is_not() {
        assert!(names_quota(
            "429 RESOURCE_EXHAUSTED: Quota exceeded for model"
        ));
        assert!(names_quota("Individual quota reached."));
        assert!(!names_quota("write failed: disc quota exceeded"));
    }

    const CAPACITY: &str = r#"Cloud Code Assist API error (429): {"error":{"code":429,"status":"RESOURCE_EXHAUSTED","details":[{"@type":"type.googleapis.com/google.rpc.ErrorInfo","reason":"MODEL_CAPACITY_EXHAUSTED"},{"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"15s"}]}}"#;

    #[test]
    fn model_capacity_exhausted_is_server_capacity_not_the_accounts_quota() {
        assert!(names_capacity(CAPACITY));
        assert!(!names_quota(CAPACITY));
        assert!(names_capacity(
            r#"[{"error":{"code":429,"status":"UNAVAILABLE","details":[{"reason":"MODEL_CAPACITY_EXHAUSTED"}]}}]"#
        ));
    }

    #[test]
    fn any_quota_reason_beside_capacity_keeps_it_a_quota() {
        let both = CAPACITY.replace(
            r#"{"@type":"type.googleapis.com/google.rpc.RetryInfo""#,
            r#"{"reason":"QUOTA_EXHAUSTED"},{"@type":"type.googleapis.com/google.rpc.RetryInfo""#,
        );
        assert!(!names_capacity(&both));
        assert!(names_quota(&both));
        let worded = format!("Individual quota reached. {CAPACITY}");
        assert!(!names_capacity(&worded));
        assert!(names_quota(&worded));
        assert!(!names_capacity(
            "\u{26a0} You have exhausted your capacity on this model."
        ));
        assert!(names_quota("429 RESOURCE_EXHAUSTED"));
    }

    #[test]
    fn google_rpc_and_executor_warning_lines_match_terminal_errors_only() {
        assert_eq!(
            terminal_error("\u{26a0} NOT_FOUND (code 404): Requested entity was not found."),
            Some("NOT_FOUND (code 404): Requested entity was not found.")
        );
        assert_eq!(
            terminal_error(
                "\u{26a0}\u{fe0f} UNAVAILABLE (code 503): The service is currently unavailable."
            ),
            Some("UNAVAILABLE (code 503): The service is currently unavailable.")
        );
        assert_eq!(
            terminal_error(
                "\u{26a0} agent executor error: generating and executing: Error 404, Status: NOT_FOUND"
            ),
            Some("agent executor error: generating and executing: Error 404, Status: NOT_FOUND")
        );
        for non_error in [
            "NOT_FOUND (code 404): Requested entity was not found.",
            "\u{26a0} NOT_FOUND (code 200): mismatched status code",
            "\u{26a0} NOT_FOUND (code 404):   ",
            "\u{26a0} OK (code 200): success",
            "\u{26a0} CANCELLED (code 499): cancelled",
            "\u{26a0} Your app returned NOT_FOUND (code 404): Requested entity was not found.",
            "\u{26a0} NOT_FOUND (code 404): Requested entity was not found.\nExplanation.",
            "\u{26a0} agent executor error:   ",
        ] {
            assert_eq!(terminal_error(non_error), None, "{non_error}");
        }
    }
}
