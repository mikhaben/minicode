use super::*;
use minicode_kernel::ManualClock;
use minicode_testkit::http::FakeHttp;

const NOW: i64 = 1_791_000_000_000;

fn answer(status: u16, body: &str) -> HttpOutcome {
    HttpOutcome::Response {
        status,
        body: Bytes::from(body.to_owned()),
        headers: Vec::new(),
    }
}

fn wham(extra: Value) -> Value {
    let mut usage = json!({
        "plan_type": "plus",
        "rate_limit": {
            "allowed": true,
            "limit_reached": false,
            "primary_window": {"used_percent": 40, "limit_window_seconds": 18_000, "reset_at": 1_791_003_600},
            "secondary_window": {"used_percent": 12, "limit_window_seconds": 604_800, "reset_at": 1_791_400_000},
        },
    });
    if let (Some(usage), Some(extra)) = (usage.as_object_mut(), extra.as_object()) {
        usage.extend(extra.clone());
    }
    usage
}

fn standing(raw: Value) -> Option<(UsageFailureReason, String)> {
    meters::codex_standing(&raw).map(|standing| (standing.reason, standing.message))
}

fn failure(read: &Read) -> (UsageFailureReason, String) {
    let failure = read.usage.failure.clone().expect("a failure");
    (failure.reason, failure.message)
}

#[test]
fn codex_credits_spend_caps_and_plans_read_as_the_account_states_codex_names() {
    assert!(standing(wham(json!({}))).is_none());
    assert_eq!(
        standing(wham(json!({"spend_control": {"reached": true}}))).map(|(reason, _)| reason),
        Some(UsageFailureReason::CreditsExhausted)
    );
    assert_eq!(
        standing(wham(
            json!({"rate_limit_reached_type": {"type": "workspace_member_credits_depleted"}})
        )),
        Some((
            UsageFailureReason::CreditsExhausted,
            "Your workspace is out of credits. Ask your workspace owner to refill it.".to_owned()
        ))
    );
    assert_eq!(
        standing(json!({"plan_type": "free", "rate_limit": null})).map(|(reason, _)| reason),
        Some(UsageFailureReason::NoSubscription)
    );
    let capped = json!({"rate_limit": {"allowed": false, "limit_reached": true}});
    assert_eq!(
        standing(wham(capped.clone())).map(|(reason, _)| reason),
        Some(UsageFailureReason::UsageLimited)
    );
    let mut with_credits = wham(capped);
    with_credits["credits"] = json!({"has_credits": true, "unlimited": false, "balance": "4.20"});
    assert!(standing(with_credits).is_none());
}

#[test]
fn a_codex_read_with_a_spent_window_is_a_plain_limit_without_a_standing() {
    let spent = json!({"rate_limit": {"allowed": false, "limit_reached": true,
        "primary_window": {"used_percent": 100, "limit_window_seconds": 18_000, "reset_at": 1_791_003_600}}});
    assert_eq!(standing(wham(spent)), None);
    let probe = json!({"ordinaryUsageAllowed": false, "rateLimits": {"limitId": "codex",
        "primary": {"usedPercent": 100, "windowDurationMins": 300, "resetsAt": 1_791_003_600}}});
    assert_eq!(standing(probe), None);
}

#[test]
fn the_codex_app_server_read_names_the_same_states() {
    let probe = |rate_limits: Value, allowed: Value| json!({"ordinaryUsageAllowed": allowed, "rateLimits": rate_limits});
    let window = json!({"usedPercent": 30, "windowDurationMins": 300, "resetsAt": 1_791_003_600});
    assert!(
        standing(probe(
            json!({"limitId": "codex", "primary": window}),
            json!(true)
        ))
        .is_none()
    );
    assert_eq!(
        standing(probe(
            json!({"limitId": "codex", "primary": window, "rateLimitReachedType": "workspace_owner_usage_limit_reached"}),
            json!(false)
        )),
        Some((
            UsageFailureReason::CreditsExhausted,
            "You hit the spend cap set in your workspace. Increase it to continue.".to_owned()
        ))
    );
    assert_eq!(
        standing(probe(
            json!({"limitId": "codex", "planType": "go"}),
            json!(null)
        ))
        .map(|(reason, _)| reason),
        Some(UsageFailureReason::NoSubscription)
    );
    assert_eq!(
        standing(probe(
            json!({"limitId": "codex", "primary": window}),
            json!(false)
        ))
        .map(|(reason, _)| reason),
        Some(UsageFailureReason::UsageLimited)
    );
}

#[test]
fn an_exhausted_account_drops_its_windows_and_a_limit_keeps_them_with_their_read_time() {
    let healthy = || answered(meters::chatgpt(&wham(json!({})), &Value::Null, NOW), "none");
    let blocked = codex::with_standing(
        healthy(),
        &wham(json!({"spend_control": {"reached": true}})),
    );
    assert!(blocked.usage.windows.is_empty());
    assert!(!blocked.failed);
    assert_eq!(failure(&blocked).0, UsageFailureReason::CreditsExhausted);
    let limited = codex::with_standing(
        healthy(),
        &wham(
            json!({"rate_limit": {"allowed": false, "limit_reached": true,
            "primary_window": {"used_percent": 70, "limit_window_seconds": 18_000, "reset_at": 1_791_003_600}}}),
        ),
    );
    let settled = settle(None, limited, NOW);
    assert_eq!(settled.windows.len(), 2);
    assert_eq!(settled.fetched_at, Some(NOW));
    assert_eq!(
        settled.failure.map(|failure| failure.reason),
        Some(UsageFailureReason::UsageLimited)
    );
}

#[test]
fn a_failed_usage_read_keeps_what_the_provider_said() {
    let codex = provider_failure(
        Brand::Codex,
        401,
        br#"{"error":{"code":"token_expired","message":"Provided authentication token is expired."}}"#,
    );
    assert_eq!(
        failure(&codex),
        (
            UsageFailureReason::SignInExpired,
            "Codex refused the current access token (401 token_expired: Provided authentication token is expired.)".to_owned()
        )
    );
    let denied = provider_failure(
        Brand::Codex,
        403,
        br#"{"detail":"Workspace is deactivated"}"#,
    );
    assert_eq!(
        failure(&denied),
        (
            UsageFailureReason::Forbidden,
            "Codex usage is unavailable for this account (403 Workspace is deactivated)".to_owned()
        )
    );
    let go = provider_failure(
        Brand::OpencodeGo,
        500,
        br#"{"type":"error","error":{"type":"InternalError","message":"upstream down"}}"#,
    );
    assert_eq!(
        failure(&go).1,
        "OpenCode Go usage request failed (500 InternalError: upstream down)"
    );
}

#[test]
fn a_go_key_refused_with_401_says_key_or_plan_and_a_retired_key_needs_a_new_one() {
    let refused = provider_failure(
        Brand::OpencodeGo,
        401,
        br#"{"type":"error","error":{"type":"AuthError","message":"Invalid API key."}}"#,
    );
    assert!(!refused.failed);
    assert!(refused.usage.windows.is_empty());
    assert_eq!(
        failure(&refused),
        (
            UsageFailureReason::SignInExpired,
            "OpenCode Go rejected this key, or its workspace has no Go plan (401 AuthError: Invalid API key.)".to_owned()
        )
    );
    let retired = provider_failure(
        Brand::OpencodeGo,
        401,
        br#"{"error":{"code":"api_key_expired","message":"API key expired"}}"#,
    );
    assert_eq!(
        failure(&retired).1,
        "OpenCode retired this API key. Create a new key in the OpenCode console and replace it."
    );
}

#[test]
fn a_codex_read_whose_spend_cap_is_reached_shows_it_instead_of_healthy_meters() {
    if !crate::tests::rooted(
        "usage::standing_tests::a_codex_read_whose_spend_cap_is_reached_shows_it_instead_of_healthy_meters",
    ) {
        return;
    }
    crate::tests::runtime().block_on(async {
        let http = Arc::new(FakeHttp::default());
        http.script(
            Method::GET,
            CODEX_USAGE_URL,
            Ok(answer(
                200,
                &wham(json!({"spend_control": {"reached": true}})).to_string(),
            )),
        );
        let clock = ManualClock::new(NOW);
        let fixture = crate::tests::fixture_on(Vec::new(), http, None, clock.clock());
        let read = codex_usage(&fixture.env, "synthetic-access", None).await;
        assert!(read.usage.windows.is_empty());
        assert_eq!(
            failure(&read),
            (
                UsageFailureReason::CreditsExhausted,
                "You hit your Codex spend cap. Increase it to continue.".to_owned()
            )
        );
    });
}
