use super::*;

pub(super) async fn opencode_go_key(pool: &Pool) -> Result<Option<String>, AccountsError> {
    for record in pool.records(Provider::Opencode).await? {
        if active_here(&record)
            && let Some(Credential::Token { token, .. }) =
                pool.parked(Provider::Opencode, &record.id).await?
        {
            return Ok(Some(token));
        }
    }
    Ok(None)
}

pub(super) async fn opencode_go_usage(pool: &Pool) -> Result<Read, AccountsError> {
    let Some(key) = opencode_go_key(pool).await? else {
        return Ok(missed(
            Miss::NoUsage,
            UsageFailureReason::NotSignedIn,
            "OpenCode Go not connected",
        ));
    };
    let mut result = go_usage(&pool.env, &key).await;
    result.usage.identity_key = Some(format!("token:{}", token_digest(&key)));
    Ok(result)
}

pub(super) async fn go_usage(env: &AccountsEnv, key: &str) -> Read {
    let request = get(
        OPENCODE_GO_USAGE_URL,
        vec![header("Authorization", format!("Bearer {key}"))],
        USAGE_TIMEOUT,
    );
    match send(env, request).await {
        Reply::Response { status, body, .. } if success(status) => answered(
            meters::opencode_go(&body_text(&body)),
            "OpenCode Go usage response was unexpected",
        ),
        Reply::Response {
            status,
            headers,
            body,
        } => retry_from(
            provider_failure(Brand::OpencodeGo, status, &body),
            env,
            &headers,
        ),
        reply => unanswered(Brand::OpencodeGo, reply),
    }
}
