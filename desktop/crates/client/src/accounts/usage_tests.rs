use super::*;

fn window(used: f64) -> LimitWindow {
    serde_json::from_value(serde_json::json!({"kind": "session", "label": "5h", "usedPercent": used, "windowMinutes": 300}))
        .expect("a synthetic window")
}

#[test]
fn a_meter_fill_is_rounded_and_at_least_one_percent_above_zero() {
    assert_eq!(meter_fill(0.), 0.);
    assert_eq!(meter_fill(0.2), 1.);
    assert_eq!(meter_fill(41.5), 42.);
    assert_eq!(meter_fill(140.), 100.);
    assert_eq!(meter_fill(f64::NAN), 0.);
}

#[test]
fn a_remaining_row_fills_with_what_is_left_but_keeps_the_used_tone() {
    let row = quota_row(&window(96.), true);
    assert_eq!(row.shown, 4.);
    assert_eq!(row.fill, 0.04);
    assert_eq!(row.tone, rules::usage_tone(96.));
}

#[test]
fn a_stale_failed_read_replaces_the_meters() {
    let failed = FailedRead {
        error: "synthetic".into(),
        read_at: Some(0),
        retry_at: None,
    };
    let usage = LoginUsage::Windows {
        windows: vec![window(10.)],
        failed_read: Some(failed.clone()),
    };
    assert_eq!(
        usage_state(&usage, "claude", rules::STALE_READ_AFTER_MS, false),
        UsageState::Stale(failed.clone())
    );
    assert!(matches!(
        usage_state(&usage, "claude", rules::STALE_READ_AFTER_MS - 1, false),
        UsageState::Windows {
            failed: Some(_),
            ..
        }
    ));
}

#[test]
fn a_blocked_login_carries_its_providers_one_action() {
    let usage = LoginUsage::Blocked {
        message: "Out of credits".into(),
        reason: UsageFailureReason::CreditsExhausted,
    };
    let UsageState::Blocked { action, .. } = usage_state(&usage, "codex", 0, false) else {
        panic!("a blocked state");
    };
    assert_eq!(
        action,
        rules::account_action("codex", UsageFailureReason::CreditsExhausted)
    );
}
