use super::*;

const SHARDS: usize = 30;

fn surveyed() -> serde_json::Value {
    let mut blocks = vec![json!({
        "role": "user", "id": "u1", "text": "Survey every shard", "durationMs": 60000,
        "turn": { "runId": "r1", "state": "settled" }
    })];
    for at in 0..SHARDS {
        blocks.push(json!({
            "role": "assistant", "id": format!("a{at:02}"), "text": format!("Checked shard {at:02}.")
        }));
        blocks.push(json!({
            "role": "tool", "id": format!("t{at:02}"), "title": "Bash", "kind": "execute",
            "status": "completed",
            "preview": { "kind": "shell", "command": format!("stats {at:02}"), "output": format!("ratio {at:02}") }
        }));
    }
    blocks.push(json!({ "role": "assistant", "id": "done", "text": "Every shard is healthy." }));
    json!(blocks)
}

fn search(opened: &mut Opened, query: &str) {
    opened.view.update_in(opened.cx, |view, window, cx| {
        view.open_find(window, cx);
        view.find
            .field
            .update(cx, |field, cx| field.set_text(query, cx));
        view.find_changed(cx);
    });
    settle(opened.cx);
}

fn history_turn(opened: &mut Opened) -> Option<String> {
    opened.view.read_with(opened.cx, |view, _| {
        view.transcript().history_turn().map(str::to_owned)
    })
}

fn in_pane(opened: &mut Opened, selector: &'static str) -> bool {
    let pane = opened.cx.debug_bounds(TURN_HISTORY);
    let found = opened.cx.debug_bounds(selector);
    pane.zip(found).is_some_and(|(pane, found)| {
        pane.left() <= found.left()
            && found.right() <= pane.right() + px(0.5)
            && pane.top() <= found.top()
            && found.bottom() <= pane.bottom() + px(0.5)
    })
}

fn worked() -> serde_json::Value {
    json!([
        { "role": "user", "id": "u1", "text": "Fix the ledger build", "durationMs": 60000,
          "turn": { "runId": "r1", "state": "settled" } },
        { "role": "assistant", "id": "a0", "text": "Looking around first." },
        { "role": "tool", "id": "t1", "title": "Read", "kind": "read", "status": "completed",
          "preview": { "kind": "read", "path": "/work/atlas/src/main.rs" } },
        { "role": "tool", "id": "t2", "title": "Grep", "kind": "search", "status": "completed",
          "preview": { "kind": "search", "query": "BudgetLedger" } },
        { "role": "tool", "id": "t3", "title": "Read", "kind": "read", "status": "completed",
          "preview": { "kind": "read", "path": "/work/atlas/src/lib.rs" } },
        { "role": "assistant", "id": "a1", "text": "Now the build." },
        { "role": "tool", "id": "f1", "title": "Bash", "kind": "execute", "status": "failed",
          "detail": "segfault in shard_merge",
          "preview": { "kind": "shell", "command": "cargo test" } },
        { "role": "assistant", "id": "done", "text": "The build is fixed." }
    ])
}

fn shown_found(opened: &mut Opened, selector: &'static str, query: &str) {
    let body = opened
        .cx
        .debug_bounds("turn-history-body")
        .expect("the history's list");
    let found = opened
        .cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    assert!(
        body.top() <= found.top()
            && found.bottom() <= body.bottom() + px(0.5)
            && body.left() <= found.left()
            && found.right() <= body.right() + px(0.5),
        "{selector} {found:?} is inside the history's viewport {body:?}"
    );
    let current = opened.view.read_with(opened.cx, |view, cx| {
        view.find
            .paint(minicode_ui::theme(cx), query)
            .expect("an open find")
            .current
    });
    let marked = opened.cx.update(|window, _| {
        let scale = window.scale_factor();
        window.painted_quads().iter().any(|quad| {
            let center = quad.bounds.center();
            found.contains(&gpui::point(px(center.x.0 / scale), px(center.y.0 / scale)))
                && quad.background.as_solid() == Some(current)
        })
    });
    assert!(marked, "{selector} paints the current match's highlight");
}

#[gpui::test]
fn find_opens_the_turn_history_on_hidden_commentary(cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    opened
        .view
        .update(opened.cx, |view, cx| view.step(snapshot(surveyed()), cx));
    settle(opened.cx);
    assert!(
        opened.cx.debug_bounds("reply-a07").is_none(),
        "the commentary is not in the simplified feed"
    );
    search(&mut opened, "shard 07");
    assert_eq!(history_turn(&mut opened).as_deref(), Some("agent:u1"));
    assert!(
        in_pane(&mut opened, "reply-a07"),
        "the match is drawn in the turn's history"
    );
    let view = opened.view.clone();
    assert!(
        opened
            .cx
            .update(|window, cx| { view.read(cx).find.field.focus_handle(cx).is_focused(window) }),
        "the find field keeps the focus"
    );
}

#[gpui::test]
fn find_opens_the_closed_phase_that_holds_a_matching_step(cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    opened
        .view
        .update(opened.cx, |view, cx| view.step(snapshot(worked()), cx));
    settle(opened.cx);
    search(&mut opened, "BudgetLedger");
    assert_eq!(history_turn(&mut opened).as_deref(), Some("agent:u1"));
    shown_found(&mut opened, "tool-t2", "BudgetLedger");
    opened.view.update(opened.cx, |view, cx| {
        view.close_history(cx);
    });
    let focus = opened
        .cx
        .update(|_, cx| minicode_ui::focus::ButtonFocus::new(cx));
    opened.view.update(opened.cx, |view, cx| {
        view.transcript.toggle_history("agent:u1", focus);
        cx.notify();
    });
    settle(opened.cx);
    assert!(opened.cx.debug_bounds(TURN_HISTORY).is_some());
    assert!(
        opened.cx.debug_bounds("tool-t2").is_none(),
        "the phase Find opened closes again with the reveal"
    );
}

#[gpui::test]
fn find_opens_a_failed_tools_error_detail(cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    opened
        .view
        .update(opened.cx, |view, cx| view.step(snapshot(worked()), cx));
    settle(opened.cx);
    search(&mut opened, "shard_merge");
    assert_eq!(history_turn(&mut opened).as_deref(), Some("agent:u1"));
    shown_found(&mut opened, "tool-f1-error", "shard_merge");
}

#[gpui::test]
fn find_shows_a_finished_commands_output_where_it_matched(cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    opened
        .view
        .update(opened.cx, |view, cx| view.step(snapshot(surveyed()), cx));
    settle(opened.cx);
    search(&mut opened, "ratio 25");
    assert_eq!(history_turn(&mut opened).as_deref(), Some("agent:u1"));
    shown_found(&mut opened, "tool-t25-output", "ratio 25");
}

#[gpui::test]
fn chat_preferences_reshow_the_open_find_match(cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    opened
        .view
        .update(opened.cx, |view, cx| view.step(snapshot(surveyed()), cx));
    settle(opened.cx);
    search(&mut opened, "shard 07");
    for layout in [true, false] {
        opened.view.update(opened.cx, |view, cx| {
            assert!(view.close_history(cx));
        });
        settle(opened.cx);
        assert_eq!(history_turn(&mut opened), None);
        opened.cx.update(|_, cx| {
            let mut prefs = cx.try_global::<Preferences>().cloned().unwrap_or_default();
            if layout {
                prefs.transcript_layout = "full".into();
            } else {
                prefs.transcript_anchor = !prefs.transcript_anchor;
            }
            cx.set_global(prefs);
        });
        settle(opened.cx);
        assert_eq!(history_turn(&mut opened).as_deref(), Some("agent:u1"));
        assert!(
            in_pane(&mut opened, "reply-a07"),
            "the selected match is shown again"
        );
    }
}
