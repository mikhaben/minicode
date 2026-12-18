use super::*;

#[test]
fn profile_generic_tier_serves_the_plan_word() {
    let profile = serde_json::json!({
        "account": { "uuid": "acc" },
        "organization": {
            "uuid": "org",
            "rateLimitTier": "default_claude_ai",
            "organizationType": "claude_pro",
        },
    });
    let (_, identity) = parse_claude_profile(profile.to_string().as_bytes()).unwrap();
    assert_eq!(identity.plan.as_deref(), Some("Pro"));
}

fn answer(status: u16, body: &str) -> HttpOutcome {
    HttpOutcome::Response {
        status,
        body: body.as_bytes().to_vec().into(),
        headers: Vec::new(),
    }
}

#[test]
fn only_revoked_chain_codes_end_a_login() {
    let now = 1_000;
    assert!(matches!(
        classify(answer(400, r#"{"error":"invalid_request"}"#), now),
        Classified::Rejected(None)
    ));
    assert!(matches!(
        classify(answer(401, r#"{"error":"unauthorized_client"}"#), now),
        Classified::Rejected(None)
    ));
    assert!(matches!(
        classify(answer(400, r#"{"error":"invalid_grant"}"#), now),
        Classified::Final
    ));
    assert!(matches!(
        classify(
            answer(401, r#"{"error":{"code":"refresh_token_reused"}}"#),
            now
        ),
        Classified::Final
    ));
}
