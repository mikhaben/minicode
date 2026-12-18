use super::*;

#[test]
fn chatgpt_allowance_errors_in_http_and_stream_responses_are_usage_limits() {
    let error = json!({"code": "subscription_sharing_usage_limit_exceeded"});
    for body in [json!({"error":error}), json!({"response":{"error":error}})] {
        let (events, _) = session_error(json!({"type":"provider.unknown",
            "message":"Request failed", "response":{"body":body.to_string()}}));
        assert_eq!(events, [LIMITED]);
    }
}

#[test]
fn opencode_limit_kinds_mark_a_usage_limit_with_its_reset_time() {
    for kind in [
        "provider.go-limit",
        "provider.free-limit",
        "provider.chatgpt-limit",
        "provider.quota",
    ] {
        let before = minicode_kernel::now_ms();
        let (events, outcomes) = session_error(json!({"type": kind,
            "message": "OpenCode Go 5 hour usage limit reached.", "retryAfterMs": 7_500_000}));
        let after = minicode_kernel::now_ms();
        let [
            HarnessEvent::UsageLimited {
                resets_at: Some(resets_at),
                window: None,
            },
        ] = events.as_slice()
        else {
            panic!("{kind} marks no usage limit with a reset: {events:?}");
        };
        assert!(
            (before + 7_500_000..=after + 7_500_000).contains(resets_at),
            "{kind}"
        );
        assert!(matches!(
            outcomes.as_slice(),
            [TurnOutcome::Failed {
                auth_required: false,
                ..
            }]
        ));
    }
}
