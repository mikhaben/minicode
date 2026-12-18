use serde_json::json;

use super::*;

const NOW: i64 = 1_794_000_000_000;
const HOUR: i64 = 3_600_000;

fn report(value: serde_json::Value) -> UsageReport {
    serde_json::from_value(value).expect("synthetic usage report")
}

fn failed(read_at: Option<i64>) -> FailedRead {
    FailedRead {
        error: "Claude usage request failed (429)".to_owned(),
        read_at,
        retry_at: Some(NOW + 47 * 60_000),
    }
}

#[test]
fn a_paused_subscription_is_blocked_even_beside_old_windows() {
    let paused = report(json!({
        "windows": [{"kind": "session", "label": "5-hour", "usedPercent": 0, "windowMinutes": 300}],
        "resets": [],
        "fetchedAt": NOW,
        "failure": {"reason": "subscriptionPaused",
            "message": "Subscription paused until its unpaid invoice is paid"},
    }));
    assert_eq!(
        login_usage(Some(&paused)),
        LoginUsage::Blocked {
            message: "Subscription paused until its unpaid invoice is paid".to_owned(),
            reason: UsageFailureReason::SubscriptionPaused,
        }
    );
    assert_eq!(
        account_action("claude", UsageFailureReason::SubscriptionPaused),
        Some(AccountAction {
            label: "Open billing",
            url: "https://claude.ai/settings/billing"
        })
    );
    assert_eq!(
        account_action("codex", UsageFailureReason::SubscriptionPaused),
        None
    );
}

#[test]
fn exhausted_credits_and_a_plan_without_the_product_block_the_card_with_one_action() {
    let blocked = |reason: &str, message: &str| {
        login_usage(Some(&report(json!({
            "windows": [{"kind": "weekly", "label": "Weekly", "usedPercent": 40, "windowMinutes": 10080}],
            "resets": [],
            "fetchedAt": NOW,
            "failure": {"reason": reason, "message": message},
        }))))
    };
    assert_eq!(
        blocked(
            "creditsExhausted",
            "Your workspace is out of credits. Add credits to continue."
        ),
        LoginUsage::Blocked {
            message: "Your workspace is out of credits. Add credits to continue.".to_owned(),
            reason: UsageFailureReason::CreditsExhausted,
        }
    );
    assert!(matches!(
        blocked("noSubscription", "No OpenCode Go subscription"),
        LoginUsage::Blocked { .. }
    ));
    assert_eq!(
        account_action("codex", UsageFailureReason::CreditsExhausted).map(|action| action.url),
        Some("https://chatgpt.com/settings/usage")
    );
    assert_eq!(
        account_action("opencode", UsageFailureReason::NoSubscription).map(|action| action.url),
        Some("https://opencode.ai/go")
    );
    let refused = blocked(
        "signInExpired",
        "Codex refused the current access token (401 token_expired)",
    );
    let LoginUsage::Windows {
        failed_read: Some(failed),
        ..
    } = refused
    else {
        panic!("a refused token keeps the last numbers beside its reason");
    };
    assert_eq!(
        failed.error,
        "Codex refused the current access token (401 token_expired)"
    );
}

#[test]
fn numbers_older_than_the_five_hour_session_window_are_stale() {
    assert!(!is_stale_read(&failed(Some(NOW - 5 * HOUR + 1)), NOW));
    assert!(is_stale_read(&failed(Some(NOW - 5 * HOUR)), NOW));
    assert!(is_stale_read(
        &failed(Some(NOW - 8 * HOUR - 32 * 60_000)),
        NOW
    ));
    assert!(!is_stale_read(&failed(None), NOW));
}

#[test]
fn a_bare_403_keeps_the_last_meters_and_only_a_named_restriction_blocks() {
    let refused = |reason: &str| {
        report(json!({
            "windows": [{"kind": "session", "label": "5-hour", "usedPercent": 40, "windowMinutes": 300}],
            "resets": [],
            "fetchedAt": NOW - HOUR,
            "failure": {"reason": reason,
                "message": "Claude usage is unavailable for this account (403 permission_error: scope user:profile missing)"},
        }))
    };
    let LoginUsage::Windows {
        windows,
        failed_read: Some(failed),
    } = login_usage(Some(&refused("forbidden")))
    else {
        panic!("a bare 403 is a failed read beside the last meters");
    };
    assert_eq!(windows.len(), 1);
    assert_eq!(failed.read_at, Some(NOW - HOUR));
    assert!(matches!(
        login_usage(Some(&refused("accountRestricted"))),
        LoginUsage::Blocked {
            reason: UsageFailureReason::AccountRestricted,
            ..
        }
    ));
}
