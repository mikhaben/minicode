use super::*;

fn edited(cx: &mut gpui::TestAppContext) -> Opened<'_> {
    let opened = opened(cx);
    opened.cx.update(|_, cx| {
        cx.set_reduce_motion(true);
    });
    opened.view.update(opened.cx, |view, cx| {
        let mut lines = vec![json!({"kind":"del", "text":"let a = 1;", "number":3}), json!({"kind":"add", "text":"let a = 2;", "number":3})];
        lines.extend((4..80).map(|number| json!({"kind":"add", "text":format!("let line_{number} = {number};"), "number":number})));
        view.step(snapshot(json!([
            {"id":"u", "role":"user", "text":"Fix it", "durationMs":9000, "turn":{"runId":"r", "state":"settled", "dispatchedAt":1}},
            {"id":"t", "role":"tool", "title":"Edit", "kind":"edit", "status":"completed", "preview":{"kind":"write", "path":"/work/atlas/src/app.rs", "fileName":"app.rs", "additions":77, "deletions":1, "lines":lines}},
            {"id":"a", "role":"assistant", "text":"Done."}
        ])), cx);
    });
    settle(opened.cx);
    click(opened.cx, "worked-for-agent:u");
    settle(opened.cx);
    opened
}

#[gpui::test]
fn clicking_an_edited_file_reviews_changes_instead_of_opening_plain_contents(
    cx: &mut gpui::TestAppContext,
) {
    let opened = edited(cx);
    click(opened.cx, "tool-t-file");
    assert!(opened.events.borrow().iter().any(|event| matches!(event, SessionEvent::OpenSessionChanges { cwd, path } if cwd == "/work/atlas" && path.as_deref() == Some("/work/atlas/src/app.rs"))));
    assert!(
        !opened
            .events
            .borrow()
            .iter()
            .any(|event| matches!(event, SessionEvent::OpenFile(_)))
    );
}

#[gpui::test]
fn an_edited_file_reviews_the_sessions_worktree_not_its_project(cx: &mut gpui::TestAppContext) {
    let opened = edited(cx);
    opened.view.update(opened.cx, |view, cx| {
        let mut host = view.live.value().expect("session").clone();
        host.session.worktree_cwd = Some("/work/atlas-checkout".into());
        view.seed(host, cx);
    });
    settle(opened.cx);
    click(opened.cx, "tool-t-file");
    assert!(opened.events.borrow().iter().any(|event| matches!(event, SessionEvent::OpenSessionChanges { cwd, .. } if cwd == "/work/atlas-checkout")));
}

#[gpui::test]
fn a_mouse_opened_diff_expires_after_the_handoff_and_outside_click_dismisses_it(
    cx: &mut gpui::TestAppContext,
) {
    let opened = edited(cx);
    let file = opened.cx.debug_bounds("tool-t-file").expect("file chip");
    opened
        .cx
        .simulate_mouse_move(file.center(), None, gpui::Modifiers::none());
    settle(opened.cx);
    opened
        .cx
        .simulate_mouse_move(gpui::point(px(0.), px(0.)), None, gpui::Modifiers::none());
    settle(opened.cx);
    opened
        .cx
        .executor()
        .advance_clock(std::time::Duration::from_millis(179));
    settle(opened.cx);
    assert!(opened.cx.debug_bounds("tool-diff-t").is_some());
    opened
        .cx
        .executor()
        .advance_clock(std::time::Duration::from_millis(1));
    settle(opened.cx);
    assert!(opened.cx.debug_bounds("tool-diff-t").is_none());
    opened
        .cx
        .simulate_mouse_move(file.center(), None, gpui::Modifiers::none());
    settle(opened.cx);
    assert!(opened.cx.debug_bounds("tool-diff-t").is_some());
    opened
        .cx
        .simulate_mouse_move(gpui::point(px(0.), px(0.)), None, gpui::Modifiers::none());
    opened
        .cx
        .simulate_click(gpui::point(px(0.), px(0.)), gpui::Modifiers::none());
    settle(opened.cx);
    assert!(opened.cx.debug_bounds("tool-diff-t").is_none());
}

#[gpui::test]
fn hovering_or_focusing_an_edit_previews_its_own_diff_and_close_dismisses_it(
    cx: &mut gpui::TestAppContext,
) {
    let opened = edited(cx);
    let file = opened.cx.debug_bounds("tool-t-file").expect("file chip");
    opened
        .cx
        .simulate_mouse_move(file.center(), None, gpui::Modifiers::none());
    settle(opened.cx);
    assert!(opened.cx.debug_bounds("tool-diff-t").is_some());
    assert!(
        opened
            .cx
            .debug_bounds("approval-preview-t-line-1")
            .is_some()
    );
    let popup = opened.cx.debug_bounds("tool-diff-t").expect("diff popup");
    opened.cx.simulate_mouse_move(
        gpui::point(file.center().x, (file.bottom() + popup.top()) / 2.),
        None,
        gpui::Modifiers::none(),
    );
    settle(opened.cx);
    assert!(
        opened.cx.debug_bounds("tool-diff-t").is_some(),
        "the gap keeps the popup open"
    );
    opened
        .cx
        .executor()
        .advance_clock(std::time::Duration::from_millis(90));
    opened
        .cx
        .simulate_mouse_move(popup.center(), None, gpui::Modifiers::none());
    opened
        .cx
        .executor()
        .advance_clock(std::time::Duration::from_millis(180));
    settle(opened.cx);
    assert!(
        opened.cx.debug_bounds("tool-diff-t").is_some(),
        "the popup stays open while hovered"
    );
    let before = opened
        .cx
        .debug_bounds("approval-preview-t-line-1")
        .expect("first line");
    opened.cx.simulate_event(gpui::ScrollWheelEvent {
        position: popup.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-80.))),
        ..Default::default()
    });
    settle(opened.cx);
    let after = opened
        .cx
        .debug_bounds("approval-preview-t-line-1")
        .expect("first line after scrolling");
    assert!(after.top() < before.top(), "the hovered popup scrolls");
    let close = opened.cx.debug_bounds("tool-diff-t-close").expect("Close");
    opened
        .cx
        .simulate_mouse_move(close.center(), None, gpui::Modifiers::none());
    settle(opened.cx);
    click(opened.cx, "tool-diff-t-close");
    assert!(opened.cx.debug_bounds("tool-diff-t").is_none());
    opened
        .cx
        .simulate_mouse_move(gpui::point(px(0.), px(0.)), None, gpui::Modifiers::none());
    opened.cx.update(|window, _| window.activate_window());
    opened.cx.simulate_a11y_activation();
    let mut reached = false;
    for _ in 0..30 {
        opened.cx.update(|window, cx| {
            window.focus_next(cx);
            window.refresh();
        });
        settle(opened.cx);
        let focused = opened
            .cx
            .update(|window, _| minicode_ui::a11y::Tree::read(window))
            .and_then(|tree| tree.focused());
        if focused.is_some_and(|control| control.name == "Open src/app.rs") {
            reached = true;
            break;
        }
    }
    assert!(reached, "the file is keyboard reachable");
    assert!(opened.cx.debug_bounds("tool-diff-t").is_some());
    opened.cx.simulate_keystrokes("escape");
    settle(opened.cx);
    assert!(opened.cx.debug_bounds("tool-diff-t").is_none());
}
