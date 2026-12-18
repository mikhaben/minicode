use super::*;

const GO_KEY_RETIRED: &str = "api_key_expired";

pub(super) fn usage_error(brand: Brand, status: u16) -> Read {
    provider_failure(brand, status, &[])
}

pub(super) fn provider_failure(brand: Brand, status: u16, body: &[u8]) -> Read {
    let said = provider_said(body);
    let detail = if said.is_empty() {
        format!("({status})")
    } else {
        format!("({status} {said})")
    };
    if matches!(brand, Brand::OpencodeGo) {
        match status {
            403 => {
                return missed(
                    Miss::NoUsage,
                    UsageFailureReason::NoSubscription,
                    "No OpenCode Go subscription",
                );
            }
            401 if said.contains(GO_KEY_RETIRED) => {
                return missed(
                    Miss::NoUsage,
                    UsageFailureReason::SignInExpired,
                    "OpenCode retired this API key. Create a new key in the OpenCode console and replace it.",
                );
            }
            401 => {
                return missed(
                    Miss::NoUsage,
                    UsageFailureReason::SignInExpired,
                    &format!(
                        "OpenCode Go rejected this key, or its workspace has no Go plan {detail}"
                    ),
                );
            }
            _ => {}
        }
    }
    let name = brand.name();
    let (reason, message) = match status {
        401 => (
            UsageFailureReason::SignInExpired,
            format!("{name} refused the current access token {detail}"),
        ),
        403 => (
            UsageFailureReason::Forbidden,
            format!("{name} usage is unavailable for this account {detail}"),
        ),
        _ => (
            UsageFailureReason::ProviderError,
            format!("{name} usage request failed {detail}"),
        ),
    };
    missed(Miss::Failed, reason, &message)
}

fn provider_said(body: &[u8]) -> String {
    let Ok(error) = serde_json::from_slice::<Value>(body) else {
        return String::new();
    };
    let mut said: Vec<&str> = Vec::new();
    for pointer in [
        "/error/code",
        "/error/type",
        "/error/message",
        "/detail/code",
        "/detail/message",
        "/detail",
        "/message",
    ] {
        if let Some(text) = error
            .pointer(pointer)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty() && !said.contains(text))
        {
            said.push(text);
        }
    }
    said.join(": ")
}

pub(super) fn unanswered(brand: Brand, reply: Reply) -> Read {
    let name = brand.name();
    match reply {
        Reply::TooLong(limit) => missed(
            Miss::Failed,
            UsageFailureReason::TooLarge,
            &format!("{name} usage request failed: {limit}"),
        ),
        _ => missed(
            Miss::Failed,
            UsageFailureReason::Unreachable,
            &format!("{name} usage request failed"),
        ),
    }
}
