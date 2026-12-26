use super::*;
use crate::transcript::limits::limit_line;

const CODEX_LIMIT: &str = "You've hit your usage limit. Visit https://chatgpt.com/settings/usage to purchase more credits or try again at Dec 13th, 2026 7:27 PM.";

fn ended(turn: Value) -> HostSession {
    let mut host = session(json!([
        { "role": "user", "id": "u1", "text": "Go", "durationMs": 1000, "turn": turn },
        { "role": "assistant", "id": "a1", "text": "Done before the limit." },
        { "role": "system", "id": "e1", "text": CODEX_LIMIT, "notice": "error" }
    ]));
    host.session.usage_limit = Some(Default::default());
    host
}

#[gpui::test]
fn a_recorded_usage_limit_draws_its_card_in_place_of_the_harness_line_and_opens_accounts(
    cx: &mut TestAppContext,
) {
    let resets_at = crate::usage_limit::unix_ms() + 3_600_000;
    let mut transcript = Transcript::default();
    transcript.sync(&ended(
        json!({ "runId": "r1", "state": "settled", "dispatchedAt": 1,
        "quota": { "reason": "usageLimit", "resetsAt": resets_at } }),
    ));
    let (host, cx) = mount_host(transcript, cx);
    assert!(
        cx.debug_bounds("notice-agent:u1-0").is_none(),
        "the harness's limit line is not repeated as plain text"
    );
    assert!(
        cx.debug_bounds("reply-a1").is_some(),
        "the reply before the limit stays the turn's reply"
    );
    assert!(cx.debug_bounds("feed-limit-card-agent:u1-detail").is_some());
    let open = cx
        .debug_bounds("feed-limit-card-accounts-agent:u1")
        .expect("the limit card offers Accounts");
    cx.simulate_click(open.center(), Modifiers::none());
    assert_eq!(
        cx.read_entity(&host, |host, _| host.opened.clone()),
        vec!["accounts".to_owned()]
    );
}

#[gpui::test]
fn an_error_line_without_a_recorded_limit_stays_a_plain_notice(cx: &mut TestAppContext) {
    let (_, cx) = mount(
        &ended(json!({ "runId": "r1", "state": "settled", "dispatchedAt": 1 })),
        cx,
    );
    assert!(cx.debug_bounds("notice-agent:u1-0").is_some());
    assert!(cx.debug_bounds("feed-limit-card-agent:u1").is_none());
}

fn claude_ended(last: &str) -> HostSession {
    session(json!([
        { "role": "user", "id": "u1", "text": "Go", "durationMs": 1000,
          "turn": { "runId": "r1", "state": "settled", "dispatchedAt": 1,
                    "quota": { "reason": "usageLimit" } } },
        { "role": "assistant", "id": "a1", "text": "Done before the limit." },
        { "role": "assistant", "id": "c1", "text": last }
    ]))
}

#[gpui::test]
fn claudes_limit_reply_gives_way_to_the_card(cx: &mut TestAppContext) {
    let (_, cx) = mount(
        &claude_ended("You've hit your 5-hour limit · resets 3am (Europe/Sofia)"),
        cx,
    );
    assert!(cx.debug_bounds("reply-c1").is_none());
    assert!(cx.debug_bounds("reply-a1").is_some());
    assert!(cx.debug_bounds("feed-limit-card-agent:u1").is_some());
}

#[gpui::test]
fn a_real_final_answer_on_a_limited_turn_stays_beside_the_card(cx: &mut TestAppContext) {
    let (_, cx) = mount(&claude_ended("All tests pass; the fix is in place."), cx);
    assert!(
        cx.debug_bounds("reply-c1").is_some(),
        "the turn's real answer is never hidden"
    );
    assert!(cx.debug_bounds("feed-limit-card-agent:u1").is_some());
}

#[test]
fn the_limit_line_names_the_owner_and_words_the_reset_before_and_after_it_passes() {
    let clock = utc_clock();
    let now = 1_800_000_000_000;
    let line = |resets_at| limit_line("Blade 2".to_owned(), resets_at, now, &clock);
    let hour = 3_600_000;
    assert!(
        line(Some(now + hour)).starts_with("Blade 2 \u{2022} Resets ")
            && line(Some(now + hour)).contains("9:00"),
        "{}",
        line(Some(now + hour))
    );
    assert!(
        line(Some(now - hour)).starts_with("Blade 2 \u{2022} Reset at ")
            && line(Some(now - hour)).contains("7:00"),
        "{}",
        line(Some(now - hour))
    );
    assert!(
        line(Some(now - 48 * hour)).starts_with("Blade 2 \u{2022} Reset on "),
        "{}",
        line(Some(now - 48 * hour))
    );
    assert_eq!(line(None), "Blade 2");
}

fn limited(resets_in: i64, waiting: bool) -> HostSession {
    let mut host = ended(json!({
        "runId": "r1", "state": "settled", "dispatchedAt": 1,
        "quota": { "reason": "usageLimit", "accountId": "a-1",
                   "resetsAt": crate::usage_limit::unix_ms() + resets_in }
    }));
    host.session.usage_limit = waiting.then(Default::default);
    host
}

#[gpui::test]
fn antigravity_can_continue_after_the_live_limit_clears_without_resending(cx: &mut TestAppContext) {
    let mut value = limited(3_600_000, false);
    value.session.harness = HarnessId::new("antigravity");
    let (seen, cx) = mount(&value, cx);
    let button = cx
        .debug_bounds("continue-agent:u1")
        .expect("Continue on the last limit");
    cx.simulate_click(button.center(), Modifiers::none());
    assert_eq!(*seen.continued.borrow(), [None]);
    assert!(cx.debug_bounds("feed-limit-card-agent:u1-detail").is_none());
    let toggle = cx
        .debug_bounds("feed-limit-card-toggle-agent:u1")
        .expect("the card still expands separately");
    cx.simulate_click(toggle.center(), Modifiers::none());
    assert!(cx.debug_bounds("feed-limit-card-agent:u1-detail").is_some());
    assert!(cx.debug_bounds("continue-agent:u1").is_some());
}

#[gpui::test]
fn an_active_antigravity_limit_keeps_continue_beside_account_recovery(cx: &mut TestAppContext) {
    let mut value = limited(3_600_000, true);
    value.session.harness = HarnessId::new("antigravity");
    value
        .session
        .usage_limit
        .as_mut()
        .expect("the session has a live limit")
        .resets_at = Some(crate::usage_limit::unix_ms() + 3_600_000);
    let (seen, cx) = mount(&value, cx);
    assert!(
        cx.debug_bounds("feed-limit-card-accounts-agent:u1")
            .is_some()
    );
    let button = cx
        .debug_bounds("continue-agent:u1")
        .expect("Continue while waiting");
    cx.simulate_click(button.center(), Modifiers::none());
    assert_eq!(*seen.continued.borrow(), [None]);
}

#[gpui::test]
fn quota_recorded_before_any_output_still_offers_continue_after_recovery(cx: &mut TestAppContext) {
    let value = session(json!([
        { "role":"user","id":"u1","text":"Go","turn":{"runId":"r1","state":"settled",
          "dispatchedAt":1,"quota":{"reason":"usageLimit"}} }
    ]));
    let (_, cx) = mount(&value, cx);
    assert!(cx.debug_bounds("feed-limit-card-agent:u1").is_some());
    assert!(cx.debug_bounds("continue-agent:u1").is_some());
}

#[gpui::test]
fn immediate_resume_and_billing_never_get_a_second_retry(cx: &mut TestAppContext) {
    let value = limited(1, true);
    let mut transcript = Transcript::default();
    transcript.sync(&value);
    let (host, cx) = mount_host(transcript, cx);
    assert!(cx.debug_bounds("feed-limit-card-agent:u1").is_some());
    assert!(cx.debug_bounds("continue-agent:u1").is_none());
    let mut blocked = value;
    blocked.session.usage_limit = Some(
        serde_json::from_value(json!({
            "accountBlock":"creditsExhausted", "resetsAt":crate::usage_limit::unix_ms() + 3_600_000
        }))
        .expect("a credit refusal with a future reset"),
    );
    host.update(cx, |host, cx| {
        host.transcript.sync(&blocked);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("continue-agent:u1").is_none());
}

#[gpui::test]
fn historical_quota_does_not_offer_continue(cx: &mut TestAppContext) {
    let value = session(json!([
        { "role":"user","id":"u1","text":"Go","turn":{"runId":"r1","state":"settled",
          "quota":{"reason":"usageLimit"}} },
        { "role":"assistant","id":"a1","text":"Working" },
        { "role":"user","id":"u2","text":"Next","turn":{"runId":"r2","state":"settled","dispatchedAt":2} },
        { "role":"assistant","id":"a2","text":"Done" }
    ]));
    let (_, cx) = mount(&value, cx);
    assert!(cx.debug_bounds("feed-limit-card-agent:u1").is_some());
    assert!(cx.debug_bounds("continue-agent:u1").is_none());
}

const WARNING: &str = "Checkpoint: src/main.rs, folder with spaces/file.txt edited without its gate, so it can't be undone";

#[gpui::test]
fn a_checkpoint_warning_folds_the_paths_without_failing_the_reply(cx: &mut TestAppContext) {
    let value = session(json!([
        { "role":"user","id":"u1","text":"Go","turn":{"runId":"r1","state":"settled"} },
        { "role":"assistant","id":"a1","text":"Completed edits." },
        { "role":"system","id":"cp","notice":"error","text":WARNING }
    ]));
    let (_, cx) = mount(&value, cx);
    assert!(cx.debug_bounds("reply-a1").is_some());
    assert!(cx.debug_bounds("feed-failure-card-agent:u1").is_none());
    let toggle = cx
        .debug_bounds("checkpoint-toggle-cp")
        .expect("compact Undo warning");
    assert!(cx.debug_bounds("checkpoint-cp-detail").is_none());
    cx.simulate_click(toggle.center(), Modifiers::none());
    assert!(cx.debug_bounds("checkpoint-cp-detail").is_some());
    assert!(cx.debug_bounds("continue-agent:u1").is_none());
}

#[gpui::test]
fn a_trailing_checkpoint_keeps_the_provider_failure_in_the_failure_card(cx: &mut TestAppContext) {
    let value = session(json!([
        { "role":"user","id":"u1","text":"Go","turn":{"runId":"r1","state":"failed",
          "dispatchedAt":1,"error":"The turn failed"} },
        { "role":"system","id":"e1","notice":"error","text":"The provider disconnected" },
        { "role":"system","id":"cp","notice":"error","text":WARNING }
    ]));
    let (_, cx) = mount(&value, cx);
    assert!(
        cx.debug_bounds("feed-failure-card-agent:u1-detail")
            .is_some()
    );
    assert!(cx.debug_bounds("checkpoint-cp").is_some());
    assert!(cx.debug_bounds("notice-agent:u1-0").is_none());
}

#[gpui::test]
fn a_trailing_checkpoint_does_not_replace_the_quota_error(cx: &mut TestAppContext) {
    let value = session(json!([
        { "role":"user","id":"u1","text":"Go","turn":{"runId":"r1","state":"settled",
          "quota":{"reason":"usageLimit"}} },
        { "role":"system","id":"e1","notice":"error","text":CODEX_LIMIT },
        { "role":"system","id":"cp","notice":"error","text":WARNING }
    ]));
    let (_, cx) = mount(&value, cx);
    assert!(cx.debug_bounds("feed-limit-card-agent:u1").is_some());
    assert!(cx.debug_bounds("checkpoint-cp").is_some());
    assert!(cx.debug_bounds("notice-agent:u1-0").is_none());
}

fn signed_in(account: &str) -> LimitAccounts {
    LimitAccounts {
        names: [("a-1".to_owned(), "Blade 2".to_owned())].into(),
        signed_in: ["claude", "codex"]
            .map(|harness| (HarnessId::new(harness), account.to_owned()))
            .into(),
    }
}

#[gpui::test]
fn a_live_limit_is_open_and_folds_itself_once_it_no_longer_holds_the_session(
    cx: &mut TestAppContext,
) {
    const CARD: &str = "feed-limit-card-agent:u1";
    const DETAIL: &str = "feed-limit-card-agent:u1-detail";
    const TOGGLE: &str = "feed-limit-card-toggle-agent:u1";
    const ACCOUNTS: &str = "feed-limit-card-accounts-agent:u1";
    let hour = 3_600_000;
    let mut transcript = Transcript::default();
    transcript.sync(&limited(hour, true));
    transcript.set_limit_accounts(signed_in("a-1"));
    let (host, cx) = mount_host(transcript, cx);
    assert!(
        cx.debug_bounds(DETAIL).is_some(),
        "a live limit starts open"
    );
    let open = cx.debug_bounds(CARD).expect("the card").size.height;

    for (why, resets_in, waiting, account) in [
        ("another account is signed in", hour, true, "a-2"),
        ("the limit was lifted", hour, false, "a-1"),
        ("the reset passed", -hour, true, "a-1"),
    ] {
        host.update(cx, |host, cx| {
            host.transcript.sync(&limited(resets_in, waiting));
            host.transcript.set_limit_accounts(signed_in(account));
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds(DETAIL).is_none(), "{why}: the card folds");
        assert!(
            cx.debug_bounds(CARD).expect("the card stays").size.height < open,
            "{why}: the card is one row"
        );
    }

    let toggle = cx.debug_bounds(TOGGLE).expect("the fold button");
    cx.simulate_click(toggle.center(), Modifiers::none());
    assert!(
        cx.debug_bounds(DETAIL).is_some(),
        "history opens on a click"
    );
    assert!(
        cx.debug_bounds(ACCOUNTS).is_none(),
        "history offers no account action"
    );
}

#[gpui::test]
fn a_recorded_usage_limit_card_uses_amber_needs_styling_while_a_failure_card_stays_red(
    cx: &mut TestAppContext,
) {
    let resets_at = crate::usage_limit::unix_ms() + 3_600_000;
    let mut transcript = Transcript::default();
    transcript.sync(&ended(json!({
        "runId": "r1",
        "state": "settled",
        "dispatchedAt": 1,
        "quota": { "reason": "usageLimit", "resetsAt": resets_at }
    })));
    let (host, cx) = mount_host(transcript, cx);
    let card_bounds = cx
        .debug_bounds("feed-limit-card-agent:u1")
        .expect("limit card bounds");
    let (has_amber_fill, has_amber_border, has_red_fill) = cx.update(|window, cx| {
        let theme = minicode_ui::theme(cx);
        let scale = window.scale_factor();
        let in_card = |quad: &gpui::Quad| {
            let center = quad.bounds.center();
            card_bounds.contains(&gpui::point(
                gpui::px(center.x.0 / scale),
                gpui::px(center.y.0 / scale),
            ))
        };
        let quads = window.painted_quads();
        (
            quads.iter().any(|quad| {
                in_card(quad)
                    && quad.background.as_solid()
                        == Some(theme.needs.opacity(status_card::FILL_ALPHA))
            }),
            quads.iter().any(|quad| {
                in_card(quad) && quad.border_color == theme.needs.opacity(status_card::BORDER_ALPHA)
            }),
            quads.iter().any(|quad| {
                in_card(quad)
                    && quad.background.as_solid()
                        == Some(theme.failed.opacity(status_card::FILL_ALPHA))
            }),
        )
    });
    assert!(
        has_amber_fill && has_amber_border,
        "limit card should use amber needs fill and border"
    );
    assert!(!has_red_fill, "limit card must not use red failure styling");

    let failed = session(json!([
        {
            "role": "user",
            "id": "u1",
            "text": "Go",
            "durationMs": 1000,
            "turn": {
                "runId": "r1",
                "state": "failed",
                "dispatchedAt": 1,
                "error": "Process crashed"
            }
        }
    ]));
    host.update(cx, |host, cx| {
        host.transcript.sync(&failed);
        cx.notify();
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let fail_bounds = cx
        .debug_bounds("feed-failure-card-agent:u1")
        .expect("failure card bounds");
    let (has_red_fill, has_red_border, has_amber_fail) = cx.update(|window, cx| {
        let theme = minicode_ui::theme(cx);
        let scale = window.scale_factor();
        let in_card = |quad: &gpui::Quad| {
            let center = quad.bounds.center();
            fail_bounds.contains(&gpui::point(
                gpui::px(center.x.0 / scale),
                gpui::px(center.y.0 / scale),
            ))
        };
        let quads = window.painted_quads();
        (
            quads.iter().any(|quad| {
                in_card(quad)
                    && quad.background.as_solid()
                        == Some(theme.failed.opacity(status_card::FILL_ALPHA))
            }),
            quads.iter().any(|quad| {
                in_card(quad)
                    && quad.border_color == theme.failed.opacity(status_card::BORDER_ALPHA)
            }),
            quads.iter().any(|quad| {
                in_card(quad)
                    && quad.background.as_solid()
                        == Some(theme.needs.opacity(status_card::FILL_ALPHA))
            }),
        )
    });
    assert!(
        has_red_fill && has_red_border && !has_amber_fail,
        "true failure cards must keep red failure styling"
    );
}
