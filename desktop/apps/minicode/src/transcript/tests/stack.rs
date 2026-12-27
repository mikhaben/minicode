use std::time::Duration;

use gpui::{KeyUpEvent, Keystroke, Modifiers, point, size};
use minicode_ui::a11y::Tree;

use super::*;

const T0: i64 = 1_700_000_000_000;

fn two_steers_session() -> HostSession {
    session(json!([
        {
            "role": "user", "id": "u0", "text": "Fix cursor rendering",
            "startedAt": T0 - 120_000,
            "turn": { "runId": "r1", "state": "running", "dispatchedAt": T0 - 120_000, "acceptedAt": T0 - 120_000 }
        },
        {
            "role": "tool", "id": "t1", "title": "Read", "kind": "read", "status": "completed",
            "preview": { "kind": "read", "path": "/tmp/p1/src/cursor.rs" }
        },
        {
            "role": "user", "id": "s1",
            "text": "also another problem with cursor effect it shows in same inner view",
            "dispatchedAt": T0, "acceptedAt": T0
        },
        {
            "role": "user", "id": "s2",
            "text": "file:///tmp/p1/20-bottom-bar.html this one looks good",
            "dispatchedAt": T0 + 4_000, "acceptedAt": T0 + 4_000
        }
    ]))
}

fn focused_name(cx: &mut VisualTestContext) -> Option<String> {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.update(|window, _| Tree::read(window))
        .and_then(|tree| tree.focused())
        .map(|control| control.name)
}

fn press_key(cx: &mut VisualTestContext, key: &str) {
    cx.simulate_keystrokes(key);
    cx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse(key).expect("a key"),
    });
    cx.run_until_parked();
}

#[gpui::test]
fn consecutive_accepted_steers_stack_tightly_and_reveal_earlier_actions_underneath(
    cx: &mut TestAppContext,
) {
    let mut transcript = Transcript::default();
    transcript.sync(&two_steers_session());
    let (host, cx) = mount_host(transcript, cx);
    let seen = cx.read_entity(&host, |host, _| host.seen.clone());

    let u0 = cx.debug_bounds("bubble-user:u0").expect("initial prompt");
    let s1 = cx.debug_bounds("bubble-user:s1").expect("first steer");
    let s2 = cx.debug_bounds("bubble-user:s2").expect("second steer");

    assert!(
        cx.debug_bounds("user:u0-actions").is_some(),
        "prompt before intervening tool work stays solo with permanent footer"
    );
    assert!(
        s1.top() - u0.bottom() > px(16.),
        "intervening work keeps u0 separate from s1"
    );
    assert_eq!(
        s2.top() - s1.bottom(),
        px(3.),
        "consecutive accepted steers stack with a tight 3px gap: s1={s1:?} s2={s2:?}"
    );
    assert!(
        cx.debug_bounds("user:s1-actions").is_none()
            && cx.debug_bounds("user:s1-copy").is_none()
            && cx.debug_bounds("user:s1-note").is_none()
            && cx.debug_bounds("user:s1-time").is_none(),
        "earlier stacked steer renders no permanent footer at rest"
    );
    assert!(
        cx.debug_bounds("user:s2-copy").is_some()
            && cx.debug_bounds("user:s2-note").is_some()
            && cx.debug_bounds("user:s2-time").is_some(),
        "last stacked steer retains its normal permanent footer and timestamp"
    );

    cx.simulate_mouse_move(s1.center(), None, Modifiers::none());
    cx.run_until_parked();

    let s1_hovered = cx
        .debug_bounds("bubble-user:s1")
        .expect("hovered first steer");
    let s2_pushed = cx
        .debug_bounds("bubble-user:s2")
        .expect("second steer after reveal");
    let s1_copy = cx
        .debug_bounds("user:s1-copy")
        .expect("earlier steer reveals Copy on hover");
    let s1_note = cx
        .debug_bounds("user:s1-note")
        .expect("earlier steer reveals Save as note on hover");
    assert!(
        cx.debug_bounds("user:s1-time").is_none(),
        "earlier stacked message does not duplicate the stack timestamp"
    );
    assert!(
        s1_copy.top() >= s1_hovered.bottom() && s1_copy.bottom() <= s2_pushed.top(),
        "earlier steer actions open underneath s1 between s1 and s2, never off to the left: s1={s1_hovered:?} copy={s1_copy:?} s2={s2_pushed:?}"
    );
    assert!(
        s1_copy.left() >= s1_hovered.left() && s1_note.right() <= s1_hovered.right(),
        "revealed Copy and Note sit directly beneath the bubble right-aligned: s1={s1_hovered:?} copy={s1_copy:?} note={s1_note:?}"
    );
    assert!(
        s2_pushed.top() > s2.top() + px(20.),
        "hovering s1 opens vertical space for its footer: before={s2:?} after={s2_pushed:?}"
    );

    let mid_transfer = point(
        s1_copy.center().x,
        (s1_hovered.bottom() + s1_copy.top()) * 0.5,
    );
    cx.simulate_mouse_move(mid_transfer, None, Modifiers::none());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("user:s1-copy").is_some(),
        "moving pointer from bubble bottom into revealed footer does not flicker closed"
    );

    cx.simulate_mouse_move(s1_copy.center(), None, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_click(s1_copy.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        *seen.turn_copies.borrow(),
        vec![(
            "user:s1".to_owned(),
            "also another problem with cursor effect it shows in same inner view".to_owned()
        )]
    );

    let s1_note = cx
        .debug_bounds("user:s1-note")
        .expect("note stays visible after copying");
    cx.simulate_mouse_move(s1_note.center(), None, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_click(s1_note.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        host.read_with(cx, |host, _| host.notes.clone()),
        vec![(
            "s1".to_owned(),
            "also another problem with cursor effect it shows in same inner view".to_owned()
        )]
    );

    cx.simulate_mouse_move(point(px(4.), px(4.)), None, Modifiers::none());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("user:s1-copy").is_none(),
        "leaving s1 unmounts its revealed footer"
    );
    let s1_closed = cx
        .debug_bounds("bubble-user:s1")
        .expect("closed first steer");
    let s2_closed = cx
        .debug_bounds("bubble-user:s2")
        .expect("closed second steer");
    assert_eq!(
        s2_closed.top() - s1_closed.bottom(),
        px(3.),
        "leaving s1 returns the stack to its tight 3px gap"
    );
}

#[gpui::test]
fn pairwise_sixty_second_boundary_and_triplet_chaining_are_strict(cx: &mut TestAppContext) {
    let within = session(json!([
        { "role": "user", "id": "u1", "text": "One", "startedAt": T0 },
        { "role": "user", "id": "u2", "text": "Two", "startedAt": T0 + 59_999 }
    ]));
    let (_, view) = mount(&within, cx);
    let b1 = view.debug_bounds("bubble-user:u1").expect("u1");
    let b2 = view.debug_bounds("bubble-user:u2").expect("u2");
    assert_eq!(b2.top() - b1.bottom(), px(3.), "59_999ms stacks");
    assert!(view.debug_bounds("user:u1-actions").is_none());
    assert!(view.debug_bounds("user:u2-time").is_some());

    let exact_sixty = session(json!([
        { "role": "user", "id": "u1", "text": "One", "startedAt": T0 },
        { "role": "user", "id": "u2", "text": "Two", "startedAt": T0 + 60_000 }
    ]));
    let (_, view) = mount(&exact_sixty, cx);
    assert!(
        view.debug_bounds("user:u1-time").is_some() && view.debug_bounds("user:u2-time").is_some(),
        "exact 60_000ms does not stack"
    );

    let triplet = session(json!([
        { "role": "user", "id": "u1", "text": "First", "startedAt": T0 },
        { "role": "user", "id": "u2", "text": "Second", "startedAt": T0 + 40_000 },
        { "role": "user", "id": "u3", "text": "Third", "startedAt": T0 + 80_000 }
    ]));
    let (_, view) = mount(&triplet, cx);
    let b1 = view.debug_bounds("bubble-user:u1").expect("u1");
    let b2 = view.debug_bounds("bubble-user:u2").expect("u2");
    let b3 = view.debug_bounds("bubble-user:u3").expect("u3");
    assert_eq!(b2.top() - b1.bottom(), px(3.));
    assert_eq!(b3.top() - b2.bottom(), px(3.));
    assert!(view.debug_bounds("user:u1-actions").is_none());
    assert!(view.debug_bounds("user:u2-actions").is_none());
    assert!(view.debug_bounds("user:u3-time").is_some());

    view.simulate_mouse_move(b2.center(), None, Modifiers::none());
    view.run_until_parked();
    assert!(view.debug_bounds("user:u1-copy").is_none());
    assert!(view.debug_bounds("user:u2-copy").is_some());
    assert!(view.debug_bounds("user:u3-time").is_some());

    let cross_minute_first = 1_700_000_098_000_i64;
    let cross_minute_second = 1_700_000_110_000_i64;
    let cross_minute = session(json!([
        { "role": "user", "id": "m1", "text": "Sent at :58", "startedAt": cross_minute_first },
        { "role": "user", "id": "m2", "text": "Sent at :10", "startedAt": cross_minute_second }
    ]));
    let (_, view) = mount(&cross_minute, cx);
    let m1 = view.debug_bounds("bubble-user:m1").expect("m1");
    let m2 = view.debug_bounds("bubble-user:m2").expect("m2");
    assert_eq!(
        m2.top() - m1.bottom(),
        px(3.),
        "cross-minute 12s gap still stacks"
    );
    assert!(
        view.debug_bounds("user:m1-time").is_none(),
        "no idle timestamp on earlier stacked message"
    );
    assert!(view.debug_bounds("user:m2-time").is_some());
    view.simulate_mouse_move(m1.center(), None, Modifiers::none());
    view.run_until_parked();
    assert!(
        view.debug_bounds("user:m1-time").is_some(),
        "earlier stacked message reveals its own timestamp on hover when displayed minute differs from last"
    );
}

#[gpui::test]
fn non_accepted_steers_drafts_agents_and_intervening_rows_do_not_stack(cx: &mut TestAppContext) {
    let cases = [
        (
            "pending steer without acceptedAt",
            json!([
                { "role": "user", "id": "u1", "text": "First", "startedAt": T0,
                  "turn": { "runId": "r1", "state": "running", "dispatchedAt": T0, "acceptedAt": T0 } },
                { "role": "user", "id": "s1", "text": "Still steering", "dispatchedAt": T0 + 2_000 }
            ]),
            "user:u1-time",
        ),
        (
            "failed or rejected steer without acceptedAt",
            json!([
                { "role": "user", "id": "u1", "text": "First", "startedAt": T0,
                  "turn": { "runId": "r1", "state": "running", "dispatchedAt": T0, "acceptedAt": T0 } },
                { "role": "user", "id": "s1", "text": "Rejected" }
            ]),
            "user:u1-time",
        ),
        (
            "draft after accepted prompt",
            json!([
                { "role": "user", "id": "u1", "text": "First", "startedAt": T0 },
                { "role": "user", "id": "d1", "text": "Draft", "draft": true, "startedAt": T0 + 2_000 }
            ]),
            "user:u1-time",
        ),
        (
            "incoming agent message",
            json!([
                { "role": "user", "id": "u1", "text": "First", "startedAt": T0 },
                { "role": "user", "id": "u2", "text": "From child", "startedAt": T0 + 2_000,
                  "actor": { "kind": "agent", "sessionId": "child1" } }
            ]),
            "user:u1-time",
        ),
        (
            "intervening assistant reply",
            json!([
                { "role": "user", "id": "u1", "text": "First", "startedAt": T0 },
                { "role": "assistant", "id": "a1", "text": "Got it." },
                { "role": "user", "id": "u2", "text": "Second", "startedAt": T0 + 2_000 }
            ]),
            "user:u1-time",
        ),
        (
            "intervening system notice",
            json!([
                { "role": "user", "id": "u1", "text": "First", "startedAt": T0,
                  "turn": { "runId": "r1", "state": "running", "dispatchedAt": T0, "acceptedAt": T0 } },
                { "role": "system", "id": "sys1", "text": "Notice", "notice": "interrupt" },
                { "role": "user", "id": "s1", "text": "Second", "dispatchedAt": T0 + 2_000, "acceptedAt": T0 + 2_000 }
            ]),
            "user:u1-time",
        ),
        (
            "handoff divider on second message",
            json!([
                { "role": "user", "id": "u1", "text": "First", "startedAt": T0 },
                { "role": "user", "id": "u2", "text": "Continued", "startedAt": T0 + 2_000,
                  "handoff": { "from": "codex", "model": "gpt-5", "messages": 4, "omitted": 0 } }
            ]),
            "user:u1-time",
        ),
    ];
    for (label, blocks, expected_visible_time) in cases {
        let (_, view) = mount(&session(blocks), cx);
        assert!(
            view.debug_bounds(expected_visible_time).is_some(),
            "{label}: first message must stay unstacked with its permanent footer"
        );
    }
}

#[gpui::test]
fn keyboard_focus_reveals_earlier_stacked_controls_including_show_more_and_executes_them(
    cx: &mut TestAppContext,
) {
    let long =
        "An earlier stacked prompt that spans more than four lines when rendered. ".repeat(18);
    let mut transcript = Transcript::default();
    transcript.sync(&session(json!([
        { "role": "user", "id": "u1", "text": long, "startedAt": T0 },
        { "role": "user", "id": "u2", "text": "And keep it concise", "startedAt": T0 + 5_000 }
    ])));
    let (host, view) = mount_host(transcript, cx);
    let seen = view.read_entity(&host, |host, _| host.seen.clone());
    view.update(|window, _| window.activate_window());
    view.simulate_a11y_activation();
    view.update(|window, _| window.refresh());
    view.run_until_parked();

    assert!(
        view.debug_bounds("user:u1-copy").is_none() && view.debug_bounds("user:u1-more").is_none(),
        "earlier stacked message has no permanent controls at rest"
    );

    let mut reached_copy = false;
    for _ in 0..20 {
        view.update(|window, cx| window.focus_next(cx));
        if focused_name(view).as_deref() == Some(SHOW_MORE) {
            assert!(
                view.debug_bounds("user:u1-more").is_some(),
                "keyboard focus opens Show more under the earlier stacked bubble"
            );
            press_key(view, "enter");
            assert_eq!(focused_name(view).as_deref(), Some(SHOW_LESS));
        }
        if focused_name(view).as_deref() == Some("Copy message")
            && view.debug_bounds("user:u1-copy").is_some()
        {
            press_key(view, "space");
            reached_copy = true;
            break;
        }
    }
    assert!(
        reached_copy,
        "Tab must reach Copy message on the earlier stacked bubble"
    );
    assert_eq!(seen.turn_copies.borrow().len(), 1);
    assert_eq!(seen.turn_copies.borrow()[0].0, "user:u1");

    view.update(|window, cx| window.focus_next(cx));
    assert_eq!(focused_name(view).as_deref(), Some(SAVE_NOTE));
    press_key(view, "enter");
    assert_eq!(host.read_with(view, |host, _| host.notes.len()), 1);
    assert_eq!(
        host.read_with(view, |host, _| host.notes[0].0.clone()),
        "u1"
    );
}

#[gpui::test]
fn hovering_earlier_stacked_steer_near_tail_does_not_jump_scroll_or_spin_idle_frames(
    cx: &mut TestAppContext,
) {
    let mut blocks = Vec::new();
    for i in 0..16 {
        let at = T0 - (20 - i) * 120_000;
        blocks.push(json!({
            "role": "user", "id": format!("p{i}"), "text": format!("Prompt {i}"),
            "startedAt": at,
            "turn": { "runId": format!("r{i}"), "state": "settled", "dispatchedAt": at, "acceptedAt": at }
        }));
        blocks.push(json!({
            "role": "assistant", "id": format!("a{i}"),
            "text": format!("Reply {i} with enough detail to fill the viewport nicely.")
        }));
    }
    blocks.push(json!({
        "role": "user", "id": "s1", "text": "First steer near tail",
        "startedAt": T0,
        "turn": { "runId": "rtail", "state": "settled", "dispatchedAt": T0, "acceptedAt": T0 }
    }));
    blocks.push(json!({
        "role": "user", "id": "s2", "text": "Second steer near tail",
        "dispatchedAt": T0 + 5_000, "acceptedAt": T0 + 5_000
    }));
    blocks.push(json!({
        "role": "assistant", "id": "a_tail",
        "text": "Static settled tail reply with no live orb animation."
    }));

    let mut transcript = Transcript::default();
    transcript.sync(&session(Value::Array(blocks)));
    let (host, view) = mount_host(transcript, cx);
    view.simulate_resize(size(px(720.), px(420.)));
    view.update(|_, cx| cx.set_reduce_motion(false));
    host.update(view, |host, cx| {
        host.appear = true;
        cx.notify();
    });
    view.run_until_parked();

    gpui::frame_stats::enable();
    let _ = gpui::frame_stats::take();
    view.executor().advance_clock(Duration::from_secs(2));
    view.run_until_parked();
    let baseline = gpui::frame_stats::take();
    assert_eq!(
        baseline.frames, 0,
        "pre-hover static settled feed draws zero idle frames: {baseline:?}"
    );

    assert!(
        host.read_with(view, |host, _| host.transcript.feed().is_following()),
        "overflowing feed starts following tail"
    );
    let s1_before = view
        .debug_bounds("bubble-user:s1")
        .expect("s1 visible near tail");

    view.simulate_mouse_move(s1_before.center(), None, Modifiers::none());
    view.run_until_parked();
    view.executor().advance_clock(Duration::from_millis(80));
    view.run_until_parked();
    let s1_mid = view
        .debug_bounds("bubble-user:s1")
        .expect("s1 mid-animation");
    let s2_mid = view
        .debug_bounds("bubble-user:s2")
        .expect("s2 mid-animation");
    assert!(
        (s1_mid.top() - s1_before.top()).abs() < px(1.),
        "hovering s1 near tail must not jump s1 upward: before={s1_before:?} mid={s1_mid:?}"
    );
    assert!(
        s2_mid.top() - s1_mid.bottom() > px(3.),
        "mid-animation opens smoothly beyond 3px"
    );

    view.executor().advance_clock(Duration::from_millis(160));
    view.run_until_parked();
    let s1_open = view.debug_bounds("bubble-user:s1").expect("s1 fully open");
    assert!(
        (s1_open.top() - s1_before.top()).abs() < px(1.),
        "settled reveal keeps s1 stationary under the pointer: before={s1_before:?} open={s1_open:?}"
    );
    assert!(view.debug_bounds("user:s1-copy").is_some());

    let _ = gpui::frame_stats::take();
    view.executor().advance_clock(Duration::from_secs(2));
    view.run_until_parked();
    let settled_stats = gpui::frame_stats::take();
    assert_eq!(
        settled_stats.frames, 0,
        "settled hover reveal must draw zero idle frames: {settled_stats:?}"
    );

    view.simulate_mouse_move(point(px(4.), px(4.)), None, Modifiers::none());
    view.executor().advance_clock(Duration::from_millis(240));
    view.run_until_parked();
    assert!(view.debug_bounds("user:s1-copy").is_none());
    assert!(
        host.read_with(view, |host, _| host.transcript.feed().is_following()),
        "closing the reveal without manual scroll restores tail follow"
    );

    let _ = gpui::frame_stats::take();
    view.executor().advance_clock(Duration::from_secs(2));
    view.run_until_parked();
    let rest_stats = gpui::frame_stats::take();
    assert_eq!(
        rest_stats.frames, 0,
        "resting closed stack must draw zero idle frames: {rest_stats:?}"
    );

    let s1_again = view
        .debug_bounds("bubble-user:s1")
        .expect("s1 visible for manual scroll check");
    view.simulate_mouse_move(s1_again.center(), None, Modifiers::none());
    view.executor().advance_clock(Duration::from_millis(200));
    view.run_until_parked();
    assert!(view.debug_bounds("user:s1-copy").is_some());
    let top_before_scroll = host.read_with(view, |host, _| {
        host.transcript.feed().state().logical_scroll_top()
    });
    view.simulate_event(ScrollWheelEvent {
        position: s1_again.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(140.))),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
    });
    view.run_until_parked();
    let top_after_scroll = host.read_with(view, |host, _| {
        host.transcript.feed().state().logical_scroll_top()
    });
    assert!(
        top_after_scroll.item_ix < top_before_scroll.item_ix
            || top_after_scroll.offset_in_item < top_before_scroll.offset_in_item,
        "manual upward scroll moves the feed while revealed"
    );
    view.simulate_mouse_move(point(px(4.), px(4.)), None, Modifiers::none());
    view.executor().advance_clock(Duration::from_millis(240));
    view.run_until_parked();
    assert!(
        !host.read_with(view, |host, _| host.transcript.feed().is_following()),
        "manual scroll while revealed is respected after closing without snapping back to tail"
    );
    let top_after_close = host.read_with(view, |host, _| {
        host.transcript.feed().state().logical_scroll_top()
    });
    assert_eq!(top_after_close.item_ix, top_after_scroll.item_ix);
    assert!(
        (top_after_close.offset_in_item - top_after_scroll.offset_in_item).abs() < px(1.),
        "manual scroll offset stays put after reveal closes: scrolled={top_after_scroll:?} closed={top_after_close:?}"
    );
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen stacked user message captures; set STACK_CAPTURE_OUT"]
fn capture_stacked_user_messages() {
    struct Panel {
        chat: Entity<Host>,
        theme: Theme,
    }

    impl Render for Panel {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .bg(self.theme.bg)
                .p(px(20.))
                .child(self.chat.clone())
        }
    }

    let out =
        std::path::PathBuf::from(std::env::var_os("STACK_CAPTURE_OUT").expect("STACK_CAPTURE_OUT"));
    std::fs::create_dir_all(&out).expect("capture directory");

    let cross_t0 = 1_700_000_098_000_i64;
    let host_session = session(json!([
        {
            "role": "user", "id": "u0", "text": "Fix cursor rendering",
            "startedAt": T0 - 120_000, "durationMs": 5_000,
            "turn": { "runId": "r1", "state": "settled", "dispatchedAt": T0 - 120_000, "acceptedAt": T0 - 120_000 }
        },
        { "role": "assistant", "id": "a0", "text": "Updated the cursor rendering and bottom bar preview." },
        {
            "role": "user", "id": "s1",
            "text": "also another problem with cursor effect it shows in same inner view of cursor itself, maybe we should unite them or not",
            "startedAt": T0,
            "turn": { "runId": "r2", "state": "running", "dispatchedAt": T0, "acceptedAt": T0 }
        },
        {
            "role": "user", "id": "s2",
            "text": "file:///tmp/p1/20-bottom-bar.html#/cursor?kind=effects like this one kinda ok",
            "dispatchedAt": T0 + 4_000, "acceptedAt": T0 + 4_000
        },
        { "role": "assistant", "id": "a2", "text": "Uniting them keeps the inner preview clean." },
        {
            "role": "user", "id": "m1",
            "text": "Sent right before the minute rolled over",
            "startedAt": cross_t0
        },
        {
            "role": "user", "id": "m2",
            "text": "Sent 12 seconds later in the next minute",
            "startedAt": cross_t0 + 12_000
        }
    ]));

    let theme = derive_theme(&DEFAULT_APPEARANCE);
    let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
    capture.app().update(|cx| {
        cx.set_global(theme);
        cx.set_reduce_motion(true);
        minicode_ui::screenshot::enter_capture_mode(cx);
    });
    let chat_slot: Rc<RefCell<Option<Entity<Host>>>> = Rc::default();
    let capture_slot = chat_slot.clone();
    capture.open(gpui::WindowAppearance::Dark, move |_, cx| {
        let mut transcript = Transcript::default();
        transcript.sync(&host_session);
        let chat = cx.new(|_| Host {
            theme,
            ..Host::new(transcript)
        });
        *capture_slot.borrow_mut() = Some(chat.clone());
        Panel { chat, theme }
    });
    capture.settle("stack rest");
    capture.save_png(&out.join("stack-rest.png"));

    let chat = chat_slot.borrow().clone().expect("capture host");
    let window = capture.app().update(|cx| cx.windows()[0]);
    for (block_id, filename) in [
        ("s1", "stack-hover-same-minute.png"),
        ("m1", "stack-hover-cross-minute.png"),
    ] {
        capture
            .app()
            .update_window(window, |_, window, cx| {
                let bounds = chat.read_with(cx, |host, _| {
                    let row = host
                        .transcript
                        .row_of_block(block_id)
                        .unwrap_or_else(|| panic!("{block_id} row"));
                    host.transcript
                        .feed()
                        .state()
                        .bounds_for_item(row)
                        .unwrap_or_else(|| panic!("{block_id} bounds"))
                });
                let col_right = bounds.center().x + bounds.size.width.min(px(CONTENT_MAX)) * 0.5;
                let target = point(col_right - px(80.), bounds.center().y);
                window.dispatch_event(
                    gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                        position: target,
                        modifiers: Modifiers::none(),
                        pressed_button: None,
                    }),
                    cx,
                );
            })
            .expect("hover stacked bubble");
        capture.settle(block_id);
        capture.save_png(&out.join(filename));
    }
}
