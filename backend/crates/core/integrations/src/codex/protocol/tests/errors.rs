use super::*;

#[test]
pub(super) fn retries_are_one_replaceable_line() {
    for (params, message) in [
        (
            json!({"error": {"message": "Reconnecting... 1/5"}, "willRetry": true}),
            "Reconnecting... 1/5",
        ),
        (
            json!({"message": "Temporary service interruption", "willRetry": true}),
            "Temporary service interruption",
        ),
    ] {
        assert_eq!(
            map_notification("error", &params),
            Mapped {
                diagnostic: Some(message.into()),
                retry: Some(message.into()),
                ..Mapped::default()
            }
        );
    }
}

#[test]
pub(super) fn errors_stay_visible_unless_codex_retries() {
    for will_retry in [json!(false), Value::Null, json!("true")] {
        for message in [
            "Reconnecting... 5/5",
            "Falling back from WebSockets to HTTPS transport. Connection failed",
            "Unauthorized",
            "quota exceeded",
        ] {
            let mut params = json!({"error": {"message": message}});
            if !will_retry.is_null() {
                params["willRetry"] = will_retry.clone();
            }
            assert_eq!(
                map_notification("error", &params),
                Mapped::events(vec![HarnessEvent::Error {
                    message: message.into(),
                    continues: false,
                    auth_required: false,
                    unavailable: None,
                }]),
                "{params}"
            );
        }
    }
}

#[test]
pub(super) fn only_the_transport_fallback_warning_is_log_only() {
    for message in [
        "Falling back from WebSockets to HTTPS transport",
        "Falling back from WebSockets to HTTPS transport. unexpected status 404 Not Found",
        "Falling back from WebSockets to HTTPS transport: connection closed",
    ] {
        assert_eq!(
            map_notification("warning", &json!({"message": message})),
            Mapped {
                diagnostic: Some(message.into()),
                ..Mapped::default()
            }
        );
    }
    let status = |text: &str| Mapped::events(vec![HarnessEvent::Status { text: text.into() }]);
    for message in [
        "Reconnecting to the MCP server failed",
        "Proxy error: Falling back from WebSockets to HTTPS transport failed",
        "Falling back from WebSockets to HTTPS transport is disabled",
        "An unrelated runtime warning",
    ] {
        assert_eq!(
            map_notification("warning", &json!({"message": message})),
            status(message)
        );
    }
    let message = "Falling back from WebSockets to HTTPS transport.";
    for field in ["summary", "message", "details"] {
        assert_eq!(
            map_notification("configWarning", &json!({field: message})),
            status(message),
            "{field}"
        );
    }
}

#[test]
pub(super) fn unavailable_reads_codex_error_info() {
    use FallbackReason::*;
    let cases = [
        (json!("serverOverloaded"), Some(Overloaded)),
        (json!("internalServerError"), Some(Overloaded)),
        (json!("flexUnavailable"), Some(Overloaded)),
        (
            json!({"responseTooManyFailedAttempts": {"httpStatusCode": 503}}),
            Some(Overloaded),
        ),
        (
            json!({"httpConnectionFailed": {"httpStatusCode": null}}),
            Some(Unreachable),
        ),
        (
            json!({"responseStreamConnectionFailed": {}}),
            Some(Unreachable),
        ),
        (
            json!({"httpConnectionFailed": {"httpStatusCode": 502}}),
            Some(Overloaded),
        ),
        (
            json!({"httpConnectionFailed": {"httpStatusCode": 429}}),
            Some(RateLimited),
        ),
        (
            json!({"httpConnectionFailed": {"httpStatusCode": 400}}),
            None,
        ),
        (json!("rateLimitExceeded"), Some(RateLimited)),
        (json!("usageLimitExceeded"), Some(UsageLimit)),
        (json!("modelNotFound"), Some(ModelUnavailable)),
        (json!("contextWindowExceeded"), None),
        (json!("badRequest"), None),
        (json!("cyberPolicy"), None),
        (json!("sandboxError"), None),
        (json!("other"), None),
    ];
    for (info, expected) in cases {
        assert_eq!(
            unavailable(&json!({ "codexErrorInfo": info })),
            expected,
            "{info}"
        );
    }
    let ended = |info: Value| {
        map_notification(
            "turn/completed",
            &json!({"turn": {"id": "t", "status": "failed",
                    "error": {"message": "failed", "codexErrorInfo": info}}}),
        )
        .turn_completed
        .expect("turn end")
    };
    assert_eq!(
        ended(json!("serverOverloaded")).unavailable,
        Some(Overloaded)
    );
    let signed_out = ended(json!({"httpConnectionFailed": {"httpStatusCode": 401}}));
    assert!(signed_out.unauthorized);
    assert_eq!(signed_out.unavailable, None);
}

#[test]
pub(super) fn a_failed_turn_says_why() {
    let failed = map_notification(
        "turn/completed",
        &json!({"turn": {"id": "turn_1", "status": "failed", "error": {"message": "quota exceeded"}}}),
    );
    assert_eq!(
        failed.turn_completed,
        Some(TurnEnd {
            status: TurnStatus::Failed,
            error: Some("quota exceeded".into()),
            unauthorized: false,
            unavailable: None,
        })
    );
    assert!(
        failed
            .events
            .contains(&turn_error("quota exceeded", false, None))
    );
    let silent = map_notification(
        "turn/completed",
        &json!({"turn": {"id": "turn_1", "status": "failed"}}),
    );
    assert!(
        silent
            .events
            .contains(&turn_error("Codex turn failed.", false, None))
    );
}

#[test]
pub(super) fn a_401_in_any_error_variant_asks_for_sign_in() {
    let message = "unexpected status 401 Unauthorized: Missing bearer or basic authentication in header, url: https://api.openai.com/v1/responses, cf-ray: a4b20c23d9a5cce9-WAW, request id: req_6077bc2dc3974b8a97ab8ae4c167ddaf";
    let info = json!({"httpConnectionFailed": {"httpStatusCode": 401}});
    let error = map_notification(
        "error",
        &json!({"error": {"message": message, "codexErrorInfo": info,
                "additionalDetails": null}, "willRetry": false}),
    );
    assert_eq!(error.events, [turn_error(UNAUTHORIZED, true, None)]);
    assert!(matches!(
        &error.events[0],
        HarnessEvent::Error {
            auth_required: true,
            ..
        }
    ));
    assert_eq!(error.diagnostic.as_deref(), Some(message));
    let failed = map_notification(
        "turn/completed",
        &json!({"turn": {"id": "turn_1", "status": "failed",
                "error": {"message": message, "codexErrorInfo": info}}}),
    );
    assert_eq!(
        failed.events.last(),
        Some(&turn_error(UNAUTHORIZED, true, None))
    );
    let ended = failed.turn_completed.expect("ended");
    assert!(ended.unauthorized);
    assert_eq!(ended.error.as_deref(), Some(UNAUTHORIZED));
    assert!(matches!(
        remote_refusal("refused".into(), Some(&json!({"codexErrorInfo": info}))),
        HarnessError::NotAuthenticated { .. }
    ));
    for other in [
        json!({"httpConnectionFailed": {"httpStatusCode": 500}}),
        json!({"responseStreamDisconnected": {"httpStatusCode": null}}),
        json!("other"),
    ] {
        let failed = map_notification(
            "turn/completed",
            &json!({"turn": {"id": "turn_1", "status": "failed",
                    "error": {"message": "stream failed", "codexErrorInfo": other}}}),
        );
        assert!(
            !failed.turn_completed.expect("ended").unauthorized,
            "{other}"
        );
    }
}

#[test]
pub(super) fn a_provider_error_body_reads_as_its_message() {
    let body = r#"{"type":"error","status":400,"error":{"type":"invalid_request_error","message":"The 'gpt-nonexistent-luna' model is not supported when using Codex with a ChatGPT account."}}"#;
    let said = "The 'gpt-nonexistent-luna' model is not supported when using Codex with a ChatGPT account.";
    let error = map_notification(
        "error",
        &json!({"error": {"message": body, "codexErrorInfo": "other"}, "willRetry": false}),
    );
    assert_eq!(error.events, [turn_error(said, false, None)]);
    let failed = map_notification(
        "turn/completed",
        &json!({"turn": {"id": "turn_1", "status": "failed",
                "error": {"message": body, "codexErrorInfo": "other"}}}),
    );
    assert_eq!(
        failed.turn_completed.expect("ended").error.as_deref(),
        Some(said)
    );
    for kept in [
        r#"{"error":{"message":""}}"#,
        r#"{"detail":"x"}"#,
        "[1]",
        "plain",
    ] {
        assert_eq!(readable(kept), kept);
    }
}

#[test]
pub(super) fn a_later_summary_part_starts_a_line() {
    let part = |index: u64| {
        map_notification(
            "item/reasoning/summaryPartAdded",
            &json!({"threadId": "t", "turnId": "u", "itemId": "rs_1", "summaryIndex": index}),
        )
    };
    assert_eq!(part(0), Mapped::default());
    assert_eq!(
        part(1).events,
        [HarnessEvent::ReasoningDelta { text: "\n".into() }]
    );
}

#[test]
pub(super) fn a_spent_usage_limit_is_recognized_in_both_forms() {
    let failed = |info: Value| {
        map_notification(
            "turn/completed",
            &json!({"turn": {"id": "turn_1", "status": "failed",
                    "error": {"message": "limit", "codexErrorInfo": info}}}),
        )
        .usage_limited
    };
    assert!(failed(json!("usageLimitExceeded")));
    assert!(!failed(json!("serverOverloaded")));
    assert!(failed(json!({"usageLimitExceeded": {}})));
    let dropped = json!({"willRetry": false, "error": {"message": "drop",
            "codexErrorInfo": {"responseStreamDisconnected": {"httpStatusCode": null}}}});
    assert!(!map_notification("error", &dropped).usage_limited);
}

#[test]
pub(super) fn rate_limit_snapshots_pass_through() {
    let rate_limits = json!({"limitId": "codex",
            "primary": {"usedPercent": 100, "windowDurationMins": 300, "resetsAt": 1_900}, "secondary": null});
    assert_eq!(
        map_notification(
            "account/rateLimits/updated",
            &json!({"rateLimits": rate_limits})
        ),
        Mapped {
            rate_limits: Some(rate_limits),
            ..Mapped::default()
        }
    );
}

#[test]
pub(super) fn the_reset_comes_from_the_spent_window() {
    let windows = [
        json!({"usedPercent": 40, "resetsAt": 1_700_000_000}),
        json!({"usedPercent": 100, "windowDurationMins": 10_080, "resetsAt": 1_800_000_000}),
        json!({"usedPercent": 100, "windowDurationMins": 300, "resetsAt": 1_750_000_000}),
    ];
    assert_eq!(
        exhausted_window(windows.iter()),
        (Some(1_800_000_000_000), Some(LimitWindowKind::Weekly))
    );
    assert_eq!(
        exhausted_window(windows[2..].iter()),
        (Some(1_750_000_000_000), Some(LimitWindowKind::Session))
    );
    assert_eq!(exhausted_window(windows[..1].iter()), (None, None));
}

#[test]
pub(super) fn an_account_that_must_pay_or_upgrade_is_blocked_not_waiting_for_a_reset() {
    let ended = |message: &str| {
        map_notification(
            "turn/completed",
            &json!({"turn": {"id": "turn_1", "status": "failed",
                    "error": {"message": message, "codexErrorInfo": "usageLimitExceeded"}}}),
        )
    };
    use minicode_protocol::accounts::UsageFailureReason::{CreditsExhausted, NoSubscription};
    for (message, reason) in [
        (
            "Quota exceeded. Check your plan and billing details.",
            CreditsExhausted,
        ),
        (
            "To use Codex with your ChatGPT plan, upgrade to Plus: https://chatgpt.com/explore/plus.",
            NoSubscription,
        ),
        (
            "Your workspace is out of credits. Add credits to continue.",
            CreditsExhausted,
        ),
        (
            "You hit your spend cap set by the owner of your workspace. Ask an owner to increase your spend cap to continue.",
            CreditsExhausted,
        ),
    ] {
        let mapped = ended(message);
        assert_eq!(mapped.account_block, Some(reason), "{message}");
        assert!(!mapped.usage_limited, "{message}");
        let end = mapped.turn_completed.expect("ended");
        assert_eq!(end.unavailable, Some(FallbackReason::Billing), "{message}");
        assert_eq!(end.error.as_deref(), Some(message));
    }
    let limited = ended("You've hit your usage limit. Try again at 3:15 PM.");
    assert!(limited.usage_limited && limited.account_block.is_none());
    assert_eq!(
        limited.turn_completed.expect("ended").unavailable,
        Some(FallbackReason::UsageLimit)
    );
}

#[test]
pub(super) fn a_refused_refresh_keeps_codexs_reason_and_a_reused_token_names_the_other_process() {
    let info = json!("unauthorized");
    let ended = |message: &str| {
        map_notification(
            "turn/completed",
            &json!({"turn": {"id": "turn_1", "status": "failed",
                    "error": {"message": message, "codexErrorInfo": info}}}),
        )
        .turn_completed
        .expect("ended")
    };
    let reused = ended(
        "Your access token could not be refreshed because your refresh token was already used. Please log out and sign in again.",
    );
    assert!(reused.unauthorized);
    assert_eq!(reused.error.as_deref(), Some(REFRESH_TOKEN_REUSED));
    let switched = "Your access token could not be refreshed because you have since logged out or signed in to another account. Please sign in again.";
    assert_eq!(ended(switched).error.as_deref(), Some(switched));
    let notice = map_notification(
        "error",
        &json!({"error": {"message": switched, "codexErrorInfo": info}, "willRetry": false}),
    );
    assert_eq!(notice.events, [turn_error(switched, true, None)]);
}
