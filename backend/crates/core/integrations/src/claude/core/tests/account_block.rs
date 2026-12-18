use super::*;
use minicode_protocol::accounts::UsageFailureReason;

fn settle_after(code: &str, cancel: bool) -> Vec<HarnessSignal> {
    let mut core = running("sess_1");
    let now = Instant::now();
    let mut fx = Effects::default();
    core.line(
        &json!({"type":"assistant","error":code,"session_id":"sess_1",
            "message":{"id":"m1","role":"assistant","content":[{"type":"text","text":"API Error"}]}}),
        now,
        &mut fx,
    );
    core.cancelled = cancel;
    core.line(
        &json!({"type":"result","subtype":"success","is_error":true,"result":"API Error",
            "session_id":"sess_1"}),
        now,
        &mut fx,
    );
    fx.signals
}

fn blocks(signals: &[HarnessSignal]) -> Vec<UsageFailureReason> {
    signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::AccountBlocked { reason }) => Some(*reason),
            _ => None,
        })
        .collect()
}

#[test]
fn an_account_restriction_blocks_the_account_once_before_the_turn_settles() {
    for code in [
        "billing_error",
        "account_on_hold",
        "oauth_org_not_allowed",
        "verification_required",
    ] {
        let signals = settle_after(code, false);
        assert_eq!(
            blocks(&signals),
            [UsageFailureReason::AccountRestricted],
            "{code}: {signals:?}"
        );
        let blocked = signals.iter().position(|signal| {
            matches!(
                signal,
                HarnessSignal::Event(HarnessEvent::AccountBlocked { .. })
            )
        });
        let settled = signals
            .iter()
            .position(|signal| matches!(signal, HarnessSignal::TurnSettled { .. }));
        assert!(blocked < settled, "{code}: {signals:?}");
        let outcome = signals.iter().find_map(|signal| match signal {
            HarnessSignal::TurnSettled { outcome } => outcome.unavailable(),
            _ => None,
        });
        assert_eq!(outcome, Some(FallbackReason::Billing), "{code}");
        assert!(
            !signals.iter().any(|signal| matches!(
                signal,
                HarnessSignal::Event(HarnessEvent::UsageLimited { .. })
            )),
            "{code}: {signals:?}"
        );
    }
}

#[test]
fn capacity_auth_and_a_stopped_turn_never_block_the_account() {
    for code in [
        "overloaded",
        "rate_limit",
        "authentication_failed",
        "invalid_request",
    ] {
        let signals = settle_after(code, false);
        assert!(blocks(&signals).is_empty(), "{code}: {signals:?}");
    }
    let signals = settle_after("billing_error", true);
    assert!(blocks(&signals).is_empty(), "{signals:?}");
}
