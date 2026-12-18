use gpui::{KeyUpEvent, Keystroke};
use minicode_ui::a11y::Tree;

use super::*;

fn focused(cx: &mut VisualTestContext) -> Option<String> {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.update(|window, _| Tree::read(window))
        .and_then(|tree| tree.focused())
        .map(|control| control.name)
}

fn tab_to(cx: &mut VisualTestContext, name: &str) {
    tab_to_start(cx, name, true);
}

fn tab_to_start(cx: &mut VisualTestContext, name: &str, whole: bool) {
    cx.simulate_a11y_activation();
    let mut passed = Vec::new();
    for _ in 0..60 {
        cx.update(|window, cx| window.focus_next(cx));
        let now = focused(cx);
        let reached = now.as_deref().is_some_and(|now| {
            if whole {
                now == name
            } else {
                now.starts_with(name)
            }
        });
        if reached {
            return;
        }
        passed.push(now);
    }
    panic!("Tab never reaches {name:?}; it passed {passed:?}");
}

fn press(cx: &mut VisualTestContext, key: &str) {
    cx.simulate_keystrokes(key);
    cx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse(key).expect("a key"),
    });
    cx.run_until_parked();
}

fn mounted_with_focus(
    transcript: Transcript,
    cx: &mut TestAppContext,
) -> (Entity<Host>, &mut VisualTestContext) {
    let (host, cx) = mount_host(transcript, cx);
    cx.update(|window, _| window.activate_window());
    (host, cx)
}

#[gpui::test]
fn focusing_turn_metrics_opens_the_summary_and_blurring_closes_it(cx: &mut TestAppContext) {
    let mut transcript = Transcript::default();
    transcript.sync(&settled_turn(
        "settled",
        json!({"turnMetrics": {"outputTokens": 6500}}),
    ));
    let (_, cx) = mounted_with_focus(transcript, cx);
    tab_to_start(cx, "Turn metrics:", false);
    assert!(cx.debug_bounds("turn-metrics-popover-agent:u1").is_some());
    cx.update(|window, cx| window.focus_next(cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("turn-metrics-popover-agent:u1").is_none());
}

#[gpui::test]
fn the_keyboard_reaches_and_presses_a_messages_controls(cx: &mut TestAppContext) {
    let long = "A line of the request that keeps going. ".repeat(30);
    let mut asked = settled_turn("settled", json!({ "text": long }));
    asked.session.harness = "pi".parse().expect("a harness");
    let mut transcript = Transcript::default();
    transcript.sync(&asked);
    let (host, cx) = mounted_with_focus(transcript, cx);
    let seen = cx.read_entity(&host, |host, _| host.seen.clone());

    tab_to(cx, SHOW_MORE);
    press(cx, "enter");
    assert!(
        focused(cx).as_deref() == Some(SHOW_LESS),
        "the toggle says what it does now"
    );

    tab_to(cx, "Copy message");
    press(cx, "space");
    assert_eq!(
        seen.turn_copies.borrow().len(),
        1,
        "Space copies the message"
    );

    tab_to(cx, EDIT_LAST_TURN);
    press(cx, "enter");
    assert!(
        host.read_with(cx, |host, _| host.editing),
        "Enter starts the edit"
    );

    tab_to(cx, "Copy response");
    press(cx, "enter");
    assert_eq!(
        seen.turn_copies.borrow().last(),
        Some(&("agent:u1".to_owned(), "The build passed.".to_owned()))
    );

    tab_to(cx, SAVE_NOTE);
    press(cx, "enter");
    assert_eq!(host.read_with(cx, |host, _| host.notes.len()), 1);
}

#[gpui::test]
fn with_notes_off_a_message_offers_no_save_as_note(cx: &mut TestAppContext) {
    let mut transcript = Transcript::default();
    transcript.sync(&settled_turn("settled", json!({})));
    let (host, cx) = mount_host(transcript, cx);
    assert!(cx.debug_bounds("user:u1-note").is_some());
    host.update(cx, |host, cx| {
        host.notes_enabled = false;
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("user:u1-note").is_none());
    assert!(cx.debug_bounds("turn-note-agent:u1").is_none());
}

#[gpui::test]
fn the_keyboard_opens_history_phases_and_a_thought(cx: &mut TestAppContext) {
    let mut transcript = Transcript::default();
    transcript.sync(&worked(
        "settled",
        json!([{ "role": "assistant", "id": "a2", "text": "All fixed." }]),
    ));
    let (_, cx) = mount_history_host(transcript, cx);
    cx.update(|window, _| window.activate_window());
    tab_to_start(cx, "Show the steps for ", false);
    press(cx, "enter");
    assert!(
        focused(cx).is_some_and(|name| name.starts_with("Hide the steps for ")),
        "Enter opens the phase"
    );
    tab_to(cx, "Show thinking: Where is the theme?");
    press(cx, "enter");
    assert!(
        cx.debug_bounds("row-r1-open").is_some(),
        "Enter opens the thought"
    );
    assert_eq!(focused(cx).as_deref(), Some("Hide thinking"));
}

#[gpui::test]
fn continue_and_resend_are_keyboard_actions_for_the_last_silent_turn(cx: &mut TestAppContext) {
    for (turn, label, expected) in [
        (
            json!({ "runId": "r1", "state": "completed", "dispatchedAt": 1 }),
            "Continue",
            None,
        ),
        (
            json!({ "runId": "r1", "state": "stopped" }),
            "Resend",
            Some("Original question".to_owned()),
        ),
    ] {
        let mut transcript = Transcript::default();
        transcript.sync(&session(json!([
            { "role": "user", "id": "u1", "text": "Original question",
              "durationMs": 700, "turn": turn },
            { "role": "reasoning", "id": "thought", "text": "Thinking" }
        ])));
        let (host, view_cx) = mounted_with_focus(transcript, cx);
        let seen = host.read_with(view_cx, |host, _| host.seen.clone());
        assert!(view_cx.debug_bounds("continue-agent:u1").is_some());
        tab_to(view_cx, label);
        press(view_cx, "enter");
        assert_eq!(*seen.continued.borrow(), [expected]);
        assert_eq!(focused(view_cx).as_deref(), Some(label));
    }
}
