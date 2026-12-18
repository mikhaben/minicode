use super::*;

pub(super) struct ClaudeProbe {
    pub(super) status: u16,
    pub(super) unified: HashMap<String, String>,
    pub(super) restriction: Option<super::super::provider_error::Restriction>,
    pub(super) retry_at: Option<i64>,
}

pub(super) async fn claude_probe(
    env: &AccountsEnv,
    token: &str,
) -> Result<ClaudeProbe, (UsageFailureReason, String)> {
    let body = json!({
        "model": PROBE_MODEL,
        "max_tokens": 1,
        "system": PROBE_SYSTEM,
        "messages": [{ "role": "user", "content": "hi" }],
    })
    .to_string();
    let request = https(
        Method::POST,
        CLAUDE_MESSAGES_URL,
        vec![
            bearer(token),
            header("anthropic-beta", OAUTH_BETA),
            header("anthropic-version", ANTHROPIC_VERSION),
            header("Content-Type", "application/json"),
        ],
        Some(body),
        USAGE_TIMEOUT,
        RESPONSE_BYTES,
    );
    match send(env, request).await {
        Reply::Response {
            status,
            body,
            headers,
        } => {
            let restriction = super::super::provider_error::Restriction::parse(&body);
            let retry_at = retry_after(&headers, env.clock.now_ms());
            let unified = headers
                .into_iter()
                .filter_map(|(name, value)| {
                    let name = name.to_ascii_lowercase();
                    let key = name.strip_prefix(UNIFIED)?.to_owned();
                    Some((key, value.trim().to_owned()))
                })
                .collect();
            Ok(ClaudeProbe {
                status,
                unified,
                restriction,
                retry_at,
            })
        }
        Reply::TooLong(limit) => Err((
            UsageFailureReason::TooLarge,
            format!("Claude request failed: {limit}"),
        )),
        Reply::Failed(detail) if detail.is_empty() => Err((
            UsageFailureReason::Unreachable,
            "Claude request failed".to_owned(),
        )),
        Reply::Failed(detail) => Err((
            UsageFailureReason::Unreachable,
            format!("Claude request failed: {detail}"),
        )),
    }
}

pub(super) const OAUTH_USAGE_WITHOUT_RESETS_URL: &str = "https://api.anthropic.com/api/oauth/usage";

const MISSING_PROFILE_SCOPE: &str = "user:profile";

pub(super) async fn oauth_usage_reply(
    env: &AccountsEnv,
    access: &str,
    ask_inventory: bool,
) -> (Reply, ResetsRead) {
    let request = |url: &str| {
        get(
            url,
            vec![
                header("Authorization", format!("Bearer {access}")),
                header("anthropic-beta", OAUTH_BETA),
                header("User-Agent", CLAUDE_USER_AGENT),
            ],
            USAGE_TIMEOUT,
        )
    };
    if !ask_inventory {
        let reply = send(env, request(OAUTH_USAGE_WITHOUT_RESETS_URL)).await;
        return (reply, ResetsRead::NotAsked);
    }
    let reply = send(env, request(OAUTH_USAGE_URL)).await;
    let read = match &reply {
        Reply::Response { status, .. } if success(*status) => return (reply, ResetsRead::Answered),
        _ if refuses_reset_inventory(&reply) => ResetsRead::Refused,
        Reply::Response { status: 429, .. } => ResetsRead::Unanswered,
        _ => return (reply, ResetsRead::Unanswered),
    };
    let meters = send(env, request(OAUTH_USAGE_WITHOUT_RESETS_URL)).await;
    (meters, read)
}

const PAUSED_SUBSCRIPTION_STATUSES: [&str; 3] = ["past_due", "unpaid", "paused"];

pub(super) const SUBSCRIPTION_PAUSED: &str = "Subscription paused until its unpaid invoice is paid";

pub(super) const LIKELY_PAST_DUE: &str =
    "Claude refused this login, usually because a payment is past due";

pub(super) fn paused_subscription(message: &str, refused: &Read) -> Read {
    let mut paused = missed(
        Miss::NoUsage,
        UsageFailureReason::SubscriptionPaused,
        message,
    );
    paused.usage.retry_at = refused.usage.retry_at;
    paused
}

pub(super) fn may_be_paused(read: &Read) -> bool {
    read.failed
        || (read.usage.failure.is_none()
            && !read.usage.windows.is_empty()
            && read
                .usage
                .windows
                .iter()
                .all(|window| window.used_percent == 0.0))
}

pub(super) fn personal_plan(credential: &Credential) -> bool {
    let Credential::ClaudeOauth { oauth_account, .. } = credential else {
        return false;
    };
    serde_json::from_str::<Value>(oauth_account)
        .ok()
        .and_then(|account| {
            account
                .get("organizationType")
                .and_then(Value::as_str)
                .map(|plan| plan.contains("claude_max") || plan.contains("claude_pro"))
        })
        .unwrap_or(false)
}

pub(super) async fn subscription_paused(env: &AccountsEnv, access: &str) -> bool {
    match send(env, claude_profile(access, USAGE_TIMEOUT)).await {
        Reply::Response { status, body, .. } if success(status) => {
            profile_subscription_paused(&body)
        }
        _ => false,
    }
}

pub(super) fn profile_subscription_paused(body: &[u8]) -> bool {
    serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|profile| {
            profile
                .pointer("/organization/subscription_status")
                .and_then(Value::as_str)
                .map(|status| PAUSED_SUBSCRIPTION_STATUSES.contains(&status))
        })
        .unwrap_or(false)
}

fn refuses_reset_inventory(reply: &Reply) -> bool {
    match reply {
        Reply::Response {
            status: 400, body, ..
        } => super::super::provider_error::Restriction::parse(body).is_none(),
        Reply::Response {
            status: 403, body, ..
        } => {
            super::super::provider_error::Restriction::parse(body).is_none()
                && !String::from_utf8_lossy(body).contains(MISSING_PROFILE_SCOPE)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::super::*;
    use super::{OAUTH_USAGE_WITHOUT_RESETS_URL, profile_subscription_paused};
    use crate::http::CLAUDE_PROFILE_URL;

    const MAX_USAGE: &str = r#"{
        "five_hour": {"utilization": 10.0, "resets_at": "2099-01-01T05:00:00+00:00"},
        "seven_day": {"utilization": 40.0, "resets_at": "2099-01-05T17:00:00+00:00"},
        "seven_day_opus": null,
        "seven_day_sonnet": null,
        "limits": [{"kind": "weekly_scoped", "group": "weekly", "percent": 19,
            "resets_at": "2099-01-05T17:00:00+00:00",
            "scope": {"model": {"id": "claude-fable", "display_name": "Fable"}}}],
        "extra_usage": {"is_enabled": false, "monthly_limit": null, "used_credits": null,
            "utilization": null},
        "cedar_ember": {"eligible": true, "grants": [
            {"id": "grant-max-1", "label": "New model launch: one Fable reset for Max",
             "resets_left": 1, "resets_total": 1, "paused": false,
             "ends_at": "2099-03-09T16:59:00+00:00"},
            {"id": "grant-max-2", "label": "New model launch: one more Fable reset",
             "resets_left": 1, "resets_total": 1, "paused": false,
             "ends_at": "2099-03-09T16:59:00+00:00"}]}
    }"#;

    const TEAM_USAGE: &str = r#"{
        "five_hour": {"utilization": 0.0, "resets_at": null},
        "seven_day": {"utilization": 3.0, "resets_at": "2099-01-06T20:00:00+00:00"},
        "seven_day_oauth_apps": null,
        "seven_day_opus": null,
        "seven_day_sonnet": null,
        "limits": [{"kind": "weekly_scoped", "group": "weekly", "percent": 0,
            "resets_at": "2099-01-06T20:00:00+00:00",
            "scope": {"model": {"id": "claude-fable", "display_name": "Fable"}}}],
        "extra_usage": {"is_enabled": true, "monthly_limit": 10000, "used_credits": 2500,
            "utilization": 25.0, "currency": "USD"}
    }"#;

    const RESETS_REFUSED: &str = r#"{"type": "error", "error": {"type": "permission_error",
        "message": "Limit resets are not available for this organization"}}"#;

    const PROFILE_SCOPE_MISSING: &str = r#"{"type": "error", "error": {"type":
        "permission_error", "message": "OAuth token does not meet scope requirement user:profile"}}"#;

    const ACTIVE_PROFILE: &str = r#"{"account": {"uuid": "acct-x"}, "organization": {
        "uuid": "org-x", "organization_type": "claude_max", "subscription_status": "active",
        "payment_auth_hosted_invoice_url": null}}"#;

    const RATE_LIMITED: &str = r#"{"type": "error", "error": {"type": "rate_limit_error",
        "message": "Rate limited. Please try again later."}}"#;

    const IDLE_USAGE: &str = r#"{
        "five_hour": {"utilization": 0.0, "resets_at": null},
        "seven_day": {"utilization": 0.0, "resets_at": "2099-01-05T17:00:00+00:00"}
    }"#;

    const ORG_NOT_ALLOWED: &str = r#"{"type": "error", "error": {"type": "permission_error",
        "message": "OAuth authentication is currently not allowed for this organization."}}"#;

    const PAUSED_PROFILE: &str = r#"{"account": {"uuid": "acct-p"}, "organization": {
        "uuid": "org-p", "organization_type": "claude_max", "subscription_status": "past_due",
        "payment_auth_hosted_invoice_url": "https://invoice.example.test/synthetic"}}"#;

    #[derive(Default)]
    struct Anthropic {
        requests: std::sync::Mutex<Vec<String>>,
    }

    impl Anthropic {
        fn requests(&self) -> Vec<String> {
            self.requests.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl minicode_platform::http::HttpClient for Anthropic {
        async fn send(&self, request: HttpRequest) -> Result<HttpOutcome, HttpReadLimit> {
            assert_eq!(request.method, Method::GET);
            let bearer = request
                .headers
                .iter()
                .find(|(name, _)| name == "Authorization")
                .map(|(_, value)| value.clone())
                .unwrap_or_default();
            self.requests
                .lock()
                .unwrap()
                .push(format!("{bearer} {}", request.url));
            let (status, body) = match (bearer.as_str(), request.url.as_str()) {
                ("Bearer paused-access", CLAUDE_PROFILE_URL) => (200, PAUSED_PROFILE),
                (_, CLAUDE_PROFILE_URL) => (200, ACTIVE_PROFILE),
                ("Bearer max-access", OAUTH_USAGE_URL) => (200, MAX_USAGE),
                ("Bearer max-access", OAUTH_USAGE_WITHOUT_RESETS_URL) => (200, TEAM_USAGE),
                ("Bearer limited-access", OAUTH_USAGE_URL) => (429, RATE_LIMITED),
                ("Bearer limited-access", OAUTH_USAGE_WITHOUT_RESETS_URL) => (200, TEAM_USAGE),
                ("Bearer team-access", OAUTH_USAGE_URL) => (403, RESETS_REFUSED),
                ("Bearer team-access", OAUTH_USAGE_WITHOUT_RESETS_URL) => (200, TEAM_USAGE),
                ("Bearer scopeless-access", OAUTH_USAGE_URL) => (403, PROFILE_SCOPE_MISSING),
                ("Bearer paused-access", OAUTH_USAGE_URL) => (200, IDLE_USAGE),
                ("Bearer org-off-access", OAUTH_USAGE_URL) => (403, ORG_NOT_ALLOWED),
                ("Bearer held-access", OAUTH_USAGE_URL) => {
                    (403, r#"{"error":{"code":"account_on_hold"}}"#)
                }
                other => panic!("an unexpected Claude request {other:?}"),
            };
            let headers = if bearer == "Bearer org-off-access" {
                vec![("Retry-After".to_owned(), "600".to_owned())]
            } else {
                Vec::new()
            };
            Ok(HttpOutcome::Response {
                status,
                body: Bytes::from_static(body.as_bytes()),
                headers,
            })
        }
    }

    fn login(access: &str, account: &str, organization: &str, plan: &str) -> Credential {
        Credential::ClaudeOauth {
            blob: json!({"claudeAiOauth": {
                "accessToken": access,
                "refreshToken": format!("{access}-refresh"),
                "expiresAt": 4_102_444_800_000_i64,
            }})
            .to_string(),
            oauth_account: json!({
                "accountUuid": account,
                "organizationUuid": organization,
                "organizationType": plan,
            })
            .to_string(),
        }
    }

    fn meters_of(read: &Read) -> Vec<(String, f64)> {
        read.usage
            .windows
            .iter()
            .map(|window| (window.label.clone(), window.used_percent))
            .collect()
    }

    fn reset_titles(read: &Read) -> Vec<String> {
        read.usage
            .resets
            .iter()
            .map(|reset| reset.title.clone())
            .collect()
    }

    #[test]
    fn a_max_login_then_a_team_login_each_read_their_own_meters_and_resets() {
        if !crate::tests::rooted(
            "usage::claude::tests::a_max_login_then_a_team_login_each_read_their_own_meters_and_resets",
        ) {
            return;
        }
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let anthropic = Arc::new(Anthropic::default());
                let (usage, _, manager, env) = crate::tests::usage_fixture_with(
                    anthropic.clone(),
                    minicode_kernel::Clock::system(),
                )
                .await;
                let main = login("max-access", "acct-main", "org-main", "claude_max");
                let blade = login("team-access", "acct-blade", "org-blade", "claude_team");
                let main_read = credential_usage(&env, Provider::Claude, &main, None, true)
                    .await
                    .unwrap();
                let blade_read = credential_usage(&env, Provider::Claude, &blade, None, true)
                    .await
                    .unwrap();
                assert!(!main_read.failed && !blade_read.failed);
                assert_eq!(
                    meters_of(&main_read),
                    vec![
                        ("5-hour".to_owned(), 10.0),
                        ("Weekly".to_owned(), 40.0),
                        ("Fable weekly".to_owned(), 19.0),
                    ]
                );
                assert_eq!(
                    reset_titles(&main_read),
                    vec![
                        "New model launch: one Fable reset for Max".to_owned(),
                        "New model launch: one more Fable reset".to_owned(),
                    ]
                );
                assert_eq!(
                    meters_of(&blade_read),
                    vec![
                        ("5-hour".to_owned(), 0.0),
                        ("Weekly".to_owned(), 3.0),
                        ("Fable weekly".to_owned(), 0.0),
                    ]
                );
                assert!(blade_read.usage.resets.is_empty());
                assert_eq!(main_read.resets_read, ResetsRead::Answered);
                assert_eq!(blade_read.resets_read, ResetsRead::Refused);
                assert_eq!(
                    anthropic.requests(),
                    vec![
                        format!("Bearer max-access {OAUTH_USAGE_URL}"),
                        format!("Bearer team-access {OAUTH_USAGE_URL}"),
                        format!("Bearer team-access {OAUTH_USAGE_WITHOUT_RESETS_URL}"),
                    ]
                );
                usage.stop().await;
                manager.stop().await;
            });
    }

    #[test]
    fn a_403_for_the_missing_profile_scope_is_not_retried_without_resets() {
        if !crate::tests::rooted(
            "usage::claude::tests::a_403_for_the_missing_profile_scope_is_not_retried_without_resets",
        ) {
            return;
        }
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let anthropic = Arc::new(Anthropic::default());
                let (usage, _, manager, env) = crate::tests::usage_fixture_with(
                    anthropic.clone(),
                    minicode_kernel::Clock::system(),
                )
                .await;
                let scopeless = login("scopeless-access", "acct-s", "org-s", "claude_team");
                let read = credential_usage(&env, Provider::Claude, &scopeless, None, true)
                    .await
                    .unwrap();
                assert!(read.failed);
                assert_eq!(
                    read.usage.failure.map(|failure| failure.reason),
                    Some(UsageFailureReason::Forbidden)
                );
                assert_eq!(
                    anthropic.requests(),
                    vec![
                        format!("Bearer scopeless-access {OAUTH_USAGE_URL}"),
                        format!("Bearer scopeless-access {CLAUDE_PROFILE_URL}"),
                    ]
                );
                usage.stop().await;
                manager.stop().await;
            });
    }

    #[test]
    fn an_account_hold_is_reported_without_retrying_the_usage_variant() {
        if !crate::tests::rooted(
            "usage::claude::tests::an_account_hold_is_reported_without_retrying_the_usage_variant",
        ) {
            return;
        }
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let anthropic = Arc::new(Anthropic::default());
                let (usage, _, manager, env) = crate::tests::usage_fixture_with(
                    anthropic.clone(),
                    minicode_kernel::Clock::system(),
                )
                .await;
                let held = login("held-access", "acct-h", "org-h", "claude_pro");
                let read = credential_usage(&env, Provider::Claude, &held, None, true)
                    .await
                    .unwrap();
                let failure = read.usage.failure.unwrap();
                assert_eq!(failure.reason, UsageFailureReason::AccountRestricted);
                assert_eq!(
                    failure.message,
                    crate::provider_error::Restriction::OnHold.message()
                );
                assert_eq!(
                    anthropic.requests(),
                    vec![
                        format!("Bearer held-access {OAUTH_USAGE_URL}"),
                        format!("Bearer held-access {CLAUDE_PROFILE_URL}"),
                    ]
                );
                usage.stop().await;
                manager.stop().await;
            });
    }

    #[test]
    fn a_claude_403_does_not_call_a_token_invalid() {
        if !crate::tests::rooted("usage::claude::tests::a_claude_403_does_not_call_a_token_invalid")
        {
            return;
        }
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let http = Arc::new(minicode_testkit::http::FakeHttp::default());
                for body in [
                    r#"{"error":{"type":"permission_error"}}"#,
                    r#"{"error":{"code":"account_on_hold"}}"#,
                ] {
                    http.script(
                        Method::POST,
                        CLAUDE_MESSAGES_URL,
                        Ok(HttpOutcome::Response {
                            status: 403,
                            body: Bytes::from(body),
                            headers: Vec::new(),
                        }),
                    );
                }
                let (usage, _, manager, env) = crate::tests::usage_fixture_with(
                    http.clone(),
                    minicode_kernel::Clock::system(),
                )
                .await;
                let probe = ProviderTokenProbe::new(env);
                for reason in ["token_forbidden", "account_on_hold"] {
                    let error = probe
                        .probe(Provider::Claude, "synthetic-token")
                        .await
                        .err()
                        .unwrap();
                    let error = BackendError::from(error);
                    assert_eq!(error.code, ErrorCode::Forbidden);
                    assert_eq!(error.reason.as_deref(), Some(reason));
                }
                usage.stop().await;
                manager.stop().await;
            });
    }

    #[test]
    fn max_and_team_profiles_name_their_own_account_plan_and_organization() {
        let max = json!({
            "account": {"uuid": "acct-main", "email": "main@max.test", "display_name": "Main"},
            "organization": {"uuid": "org-main", "name": "main@max.test's Organization",
                "organization_type": "claude_max", "rate_limit_tier": "default_claude_max_20x"},
        });
        let team = json!({
            "account": {"uuid": "acct-blade", "email": "blade@team.test", "display_name": "Blade"},
            "organization": {"uuid": "org-blade", "name": "Blade Labs",
                "organization_type": "claude_team", "rate_limit_tier": "default_claude_team"},
        });
        let (max_key, max) =
            crate::oauth::parse_claude_profile(max.to_string().as_bytes()).unwrap();
        let (team_key, team) =
            crate::oauth::parse_claude_profile(team.to_string().as_bytes()).unwrap();
        assert_eq!(max_key, "acct-main/org-main");
        assert_eq!(team_key, "acct-blade/org-blade");
        assert_eq!(max.plan.as_deref(), Some("Default_claude_max_20x"));
        assert_eq!(team.plan.as_deref(), Some("Team"));
        assert_eq!(max.email.as_deref(), Some("main@max.test"));
        assert_eq!(team.email.as_deref(), Some("blade@team.test"));
        assert_eq!(team.organization.as_deref(), Some("Blade Labs"));
        assert_eq!(
            max.organization.as_deref(),
            Some("main@max.test's Organization")
        );
    }

    #[test]
    fn only_a_past_due_unpaid_or_paused_subscription_reads_as_paused() {
        let profile = |status: &str| {
            format!(r#"{{"organization": {{"uuid": "org", "subscription_status": {status}}}}}"#)
        };
        for status in [r#""past_due""#, r#""unpaid""#, r#""paused""#] {
            assert!(
                profile_subscription_paused(profile(status).as_bytes()),
                "{status}"
            );
        }
        for status in [r#""active""#, r#""trialing""#, r#""canceled""#, "null", "3"] {
            assert!(
                !profile_subscription_paused(profile(status).as_bytes()),
                "{status}"
            );
        }
        for body in [
            "",
            "nope",
            r#"{"organization": {}}"#,
            r#"{"subscription_status": "past_due"}"#,
        ] {
            assert!(!profile_subscription_paused(body.as_bytes()), "{body}");
        }
    }

    #[test]
    fn a_paused_profile_turns_an_all_zero_reading_into_its_own_state() {
        if !crate::tests::rooted(
            "usage::claude::tests::a_paused_profile_turns_an_all_zero_reading_into_its_own_state",
        ) {
            return;
        }
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let anthropic = Arc::new(Anthropic::default());
                let (usage, _, manager, env) = crate::tests::usage_fixture_with(
                    anthropic.clone(),
                    minicode_kernel::Clock::system(),
                )
                .await;
                let main = login("paused-access", "acct-p", "org-p", "claude_max");
                let read = credential_usage(&env, Provider::Claude, &main, None, true)
                    .await
                    .unwrap();
                assert!(
                    !read.failed,
                    "a pause is the account's state, not a failed read"
                );
                assert!(read.usage.windows.is_empty() && read.usage.resets.is_empty());
                assert_eq!(
                    read.usage.failure.map(|failure| failure.reason),
                    Some(UsageFailureReason::SubscriptionPaused)
                );
                assert_eq!(
                    anthropic.requests(),
                    vec![
                        format!("Bearer paused-access {OAUTH_USAGE_URL}"),
                        format!("Bearer paused-access {CLAUDE_PROFILE_URL}"),
                    ]
                );
                usage.stop().await;
                manager.stop().await;
            });
    }

    #[test]
    fn claudes_org_not_allowed_answer_is_a_paused_personal_plan_and_a_restricted_team() {
        if !crate::tests::rooted(
            "usage::claude::tests::claudes_org_not_allowed_answer_is_a_paused_personal_plan_and_a_restricted_team",
        ) {
            return;
        }
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let anthropic = Arc::new(Anthropic::default());
                let (usage, _, manager, env) = crate::tests::usage_fixture_with(
                    anthropic.clone(),
                    minicode_kernel::Clock::system(),
                )
                .await;
                let reason =
                    |read: &Read| read.usage.failure.as_ref().map(|failure| failure.reason);
                let max = login("org-off-access", "acct-m", "org-m", "claude_max");
                let read = credential_usage(&env, Provider::Claude, &max, None, true)
                    .await
                    .unwrap();
                assert_eq!(reason(&read), Some(UsageFailureReason::SubscriptionPaused));
                assert!(read.usage.windows.is_empty());
                assert_eq!(
                    read.usage
                        .failure
                        .as_ref()
                        .map(|failure| failure.message.as_str()),
                    Some("Claude refused this login, usually because a payment is past due"),
                    "Claude Code hedges this signal; so does the card"
                );
                assert!(
                    read.usage
                        .retry_at
                        .is_some_and(|at| at > env.clock.now_ms() + 500_000),
                    "the provider's Retry-After survives the pause"
                );
                let team = login("org-off-access", "acct-t", "org-t", "claude_team");
                let read = credential_usage(&env, Provider::Claude, &team, None, true)
                    .await
                    .unwrap();
                assert_eq!(reason(&read), Some(UsageFailureReason::AccountRestricted));
                assert_eq!(
                    read.restriction,
                    Some(crate::provider_error::Restriction::Organization)
                );
                assert!(
                    !anthropic
                        .requests()
                        .iter()
                        .any(|request| request.ends_with(OAUTH_USAGE_WITHOUT_RESETS_URL)),
                    "an explicit refusal is not retried without resets"
                );
                usage.stop().await;
                manager.stop().await;
            });
    }

    #[test]
    fn a_poll_between_inventory_reads_asks_only_for_meters_and_a_limited_inventory_still_reads_them()
     {
        if !crate::tests::rooted(
            "usage::claude::tests::a_poll_between_inventory_reads_asks_only_for_meters_and_a_limited_inventory_still_reads_them",
        ) {
            return;
        }
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let anthropic = Arc::new(Anthropic::default());
                let (usage, _, manager, env) = crate::tests::usage_fixture_with(
                    anthropic.clone(),
                    minicode_kernel::Clock::system(),
                )
                .await;
                let main = login("max-access", "acct-main", "org-main", "claude_max");
                let read = credential_usage(&env, Provider::Claude, &main, None, false)
                    .await
                    .unwrap();
                assert!(!read.failed && !read.usage.windows.is_empty());
                assert_eq!(read.resets_read, ResetsRead::NotAsked);
                let limited = login("limited-access", "acct-l", "org-l", "claude_max");
                let read = credential_usage(&env, Provider::Claude, &limited, None, true)
                    .await
                    .unwrap();
                assert!(
                    !read.failed,
                    "a 429 on the inventory variant still reads the meters"
                );
                assert_eq!(meters_of(&read)[1], ("Weekly".to_owned(), 3.0),);
                assert_eq!(read.resets_read, ResetsRead::Unanswered);
                assert_eq!(
                    anthropic.requests(),
                    vec![
                        format!("Bearer max-access {OAUTH_USAGE_WITHOUT_RESETS_URL}"),
                        format!("Bearer limited-access {OAUTH_USAGE_URL}"),
                        format!("Bearer limited-access {OAUTH_USAGE_WITHOUT_RESETS_URL}"),
                    ]
                );
                usage.stop().await;
                manager.stop().await;
            });
    }

    #[test]
    fn a_provider_failure_keeps_claudes_error_type_and_message() {
        let read = provider_failure(Brand::Claude, 429, RATE_LIMITED.as_bytes());
        assert_eq!(
            read.usage.failure.map(|failure| failure.message),
            Some(
                "Claude usage request failed (429 rate_limit_error: Rate limited. Please try again later.)"
                    .to_owned()
            )
        );
        let read = provider_failure(Brand::Claude, 502, b"<html>bad gateway</html>");
        assert_eq!(
            read.usage.failure.map(|failure| failure.message),
            Some("Claude usage request failed (502)".to_owned())
        );
    }
}
