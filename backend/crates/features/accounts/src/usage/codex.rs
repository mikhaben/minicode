use super::*;

pub(super) async fn codex_usage(env: &AccountsEnv, access: &str, account_id: Option<&str>) -> Read {
    let mut headers = vec![
        header("Authorization", format!("Bearer {access}")),
        header("Accept", "application/json"),
        header("User-Agent", APP_USER_AGENT),
    ];
    if let Some(account) = account_id.filter(|account| !account.is_empty()) {
        headers.push(header("ChatGPT-Account-Id", account));
    }
    let (status, body, answer_headers) =
        match send(env, get(CODEX_USAGE_URL, headers.clone(), USAGE_TIMEOUT)).await {
            Reply::Response {
                status,
                body,
                headers,
            } => (status, body, headers),
            reply => return unanswered(Brand::Codex, reply),
        };
    if !success(status) {
        return retry_from(
            provider_failure(Brand::Codex, status, &body),
            env,
            &answer_headers,
        );
    }
    let Ok(usage) = serde_json::from_slice::<Value>(&body) else {
        return missed(
            Miss::Failed,
            UsageFailureReason::UnexpectedResponse,
            "Codex usage response was unreadable",
        );
    };
    let available = object(usage.get("rate_limit_reset_credits"))
        .and_then(|credits| credits.get("available_count"));
    let mut credits = Value::Null;
    if available.is_some_and(positive_integer) {
        let request = get(CODEX_CREDITS_URL, headers, CREDITS_TIMEOUT);
        if let Reply::Response { status, body, .. } = send(env, request).await
            && success(status)
            && let Ok(listing) = serde_json::from_slice::<Value>(&body)
        {
            credits = listing;
        }
    }
    with_standing(
        answered(
            meters::chatgpt(&usage, &credits, env.clock.now_ms()),
            "Codex reported no usage",
        ),
        &usage,
    )
}

pub(super) fn with_standing(mut read: Read, raw: &Value) -> Read {
    let Some(standing) = meters::codex_standing(raw) else {
        return read;
    };
    let failure = UsageFailure {
        reason: standing.reason,
        message: standing.message,
    };
    if failure.reason == UsageFailureReason::UsageLimited {
        read.usage.failure = Some(failure);
        return read;
    }
    missed(Miss::NoUsage, failure.reason, &failure.message)
}

fn positive_integer(value: &Value) -> bool {
    if let Some(n) = value.as_u64() {
        return n > 0;
    }
    if value.as_i64().is_some() {
        return false;
    }
    value
        .as_f64()
        .is_some_and(|n| n.is_finite() && n.fract() == 0.0 && n > 0.0)
}
