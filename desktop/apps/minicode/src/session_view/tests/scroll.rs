use super::*;
use gpui::{ScrollDelta, ScrollWheelEvent, point};

#[gpui::test]
fn live_work_scroll_keys_stay_inside_its_history(cx: &mut gpui::TestAppContext) {
    let opened = opened(cx);
    opened.cx.update(|window, cx| {
        window.activate_window();
        cx.set_reduce_motion(true);
    });
    opened.view.update(opened.cx, |view, cx| {
        view.step(long_conversation(), cx);
        let mut host = view.live.value().expect("session").clone();
        let mut blocks = vec![
            json!({"role":"user", "id":"live", "text":"Read the project",
            "turn":{"runId":"running", "state":"running", "dispatchedAt":1}}),
        ];
        blocks.extend((0..24).map(|i| {
            json!({"role":"tool", "id":format!("c{i}"),
            "title":"Read", "kind":"read", "status":"completed", "preview":{"kind":"read",
            "path":format!("/work/atlas/src/file-{i}.rs")}})
        }));
        host.session.blocks.extend(
            serde_json::from_value::<Vec<Block>>(json!(blocks))
                .expect("calls")
                .into_iter()
                .map(std::sync::Arc::new),
        );
        view.seed(host, cx);
    });
    opened.view.update_in(opened.cx, |view, window, cx| {
        view.jump_to_latest(window, cx)
    });
    settle(opened.cx);
    opened.view.update(opened.cx, |view, cx| {
        let focus = minicode_ui::focus::ButtonFocus::new(cx);
        view.transcript.toggle_history("agent:live", focus);
        cx.notify();
    });
    settle(opened.cx);
    opened.cx.simulate_a11y_activation();
    minicode_launch::testing::render_frame(opened.cx);
    let mut reached = false;
    let stops = opened.cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("accessible frame")
            .tab_stop_count()
    });
    for _ in 0..=stops {
        opened.cx.update(|window, cx| {
            window.focus_next(cx);
            window.refresh();
        });
        settle(opened.cx);
        if opened
            .cx
            .update(|window, _| minicode_ui::a11y::Tree::read(window))
            .and_then(|tree| tree.focused())
            .is_some_and(|control| control.name.ends_with("file-23.rs"))
        {
            reached = true;
            break;
        }
    }
    assert!(reached, "a live file is keyboard reachable");
    let conversation = opened.view.read_with(opened.cx, |view, _| {
        view.transcript.feed().state().logical_scroll_top().item_ix
    });
    for key in ["up", "pageup", "shift-space", "home"] {
        opened.cx.simulate_keystrokes("end");
        settle(opened.cx);
        let last = opened.cx.debug_bounds("tool-c23").expect("last call");
        let parent = opened.view.read_with(opened.cx, |view, _| {
            let at = view.transcript.feed().state().logical_scroll_top();
            (at.item_ix, at.offset_in_item)
        });
        opened.cx.simulate_keystrokes(key);
        settle(opened.cx);
        assert!(
            opened.cx.debug_bounds("tool-c23").expect("last call").top() > last.top(),
            "{key} scrolls the nested work"
        );
        assert_eq!(
            opened.view.read_with(opened.cx, |view, _| {
                let at = view.transcript.feed().state().logical_scroll_top();
                (at.item_ix, at.offset_in_item)
            }),
            parent,
            "{key} does not reach the parent yet"
        );
    }
    opened.cx.simulate_keystrokes("home");
    settle(opened.cx);
    assert_eq!(
        opened.view.read_with(opened.cx, |view, _| view
            .transcript
            .feed()
            .state()
            .logical_scroll_top()
            .item_ix),
        conversation,
        "at the history boundary Home never scrolls the conversation"
    );
}

#[gpui::test]
fn conversation_keys_scroll_back_without_taking_the_composers_arrows(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    send_next_prompt(&mut opened);
    for key in ["up", "pageup", "shift-space", "home"] {
        opened.view.update_in(opened.cx, |view, window, cx| {
            view.jump_to_latest(window, cx);
            window.focus(&view.pane_focus, cx);
        });
        finish_glide(&opened.view, opened.cx);
        let before = opened.view.read_with(opened.cx, |view, _| {
            view.transcript.feed().state().logical_scroll_top()
        });
        opened.cx.simulate_keystrokes(key);
        settle(opened.cx);
        opened.view.read_with(opened.cx, |view, _| {
            let feed = view.transcript.feed();
            assert!(!feed.is_following(), "{key} releases following");
            let after = feed.state().logical_scroll_top();
            assert!(
                (after.item_ix, after.offset_in_item) < (before.item_ix, before.offset_in_item),
                "{key} moves up: {before:?}, {after:?}"
            );
            if key == "home" {
                assert_eq!(after.item_ix, 0);
            }
        });
    }
    opened.cx.simulate_keystrokes("end");
    settle(opened.cx);
    assert!(
        opened
            .view
            .read_with(opened.cx, |view, _| view.transcript.feed().is_following()),
        "End returns to the tail after Home"
    );
    opened.view.update_in(opened.cx, |view, window, cx| {
        view.jump_to_latest(window, cx);
        window.focus(&view.composer.focus_handle(cx), cx);
    });
    finish_glide(&opened.view, opened.cx);
    opened.cx.simulate_keystrokes("up");
    settle(opened.cx);
    assert!(
        opened
            .view
            .read_with(opened.cx, |view, _| view.transcript.feed().is_following())
    );
}

#[gpui::test]
fn a_mouse_wheel_over_the_transcript_updates_its_reading_position_without_reentering_the_list(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    send_next_prompt(&mut opened);
    opened.view.update_in(opened.cx, |view, window, cx| {
        view.jump_to_latest(window, cx)
    });
    finish_glide(&opened.view, opened.cx);
    let (viewport, before) = opened.view.read_with(opened.cx, |view, _| {
        let state = view.transcript.feed().state();
        assert!(state.is_following_tail());
        let top = state.logical_scroll_top();
        (state.viewport_bounds(), (top.item_ix, top.offset_in_item))
    });
    assert!(!viewport.is_empty());
    opened.cx.simulate_event(ScrollWheelEvent {
        position: viewport.center(),
        delta: ScrollDelta::Pixels(point(px(0.), viewport.size.height)),
        ..Default::default()
    });
    settle(opened.cx);
    opened.view.read_with(opened.cx, |view, _| {
        let state = view.transcript.feed().state();
        assert!(!state.is_following_tail());
        let top = state.logical_scroll_top();
        assert_ne!((top.item_ix, top.offset_in_item), before);
        assert!(view.history.pinned.is_none());
        assert!(view.position.1, "scrolling back reveals Jump to latest");
    });
    opened.view.update_in(opened.cx, |view, window, cx| {
        view.jump_to_latest(window, cx)
    });
    finish_glide(&opened.view, opened.cx);
    opened.view.read_with(opened.cx, |view, _| {
        assert!(view.transcript.feed().is_following());
        assert!(!view.position.1, "Jump to latest resumes tail following");
    });
    opened.view.update(opened.cx, |view, _| {
        view.history.pinned = Some("u1".into());
    });
    opened.cx.simulate_event(ScrollWheelEvent {
        position: viewport.center(),
        delta: ScrollDelta::Pixels(point(px(0.), viewport.size.height)),
        ..Default::default()
    });
    settle(opened.cx);
    assert!(
        opened
            .view
            .read_with(opened.cx, |view, _| view.history.pinned.is_none()),
        "scrolling also releases a pinned prompt"
    );
}
