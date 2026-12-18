use super::*;

const CHILD_ERROR: &str = "Codex exited with code 1 because the workspace ran out of credits and the run cannot continue until someone adds more\nsecond line";
const REFUSAL: &str = "The account is out of credits\nAdd credits to continue";

fn failed_panel(
    cx: &mut gpui::TestAppContext,
) -> (Entity<Subagents>, &mut gpui::VisualTestContext) {
    cx.update(|cx| crate::app::apply_theme(minicode_theme::MiniMode::Night, cx));
    let runtime = minicode_connection::runtime().expect("runtime");
    let handle = runtime.handle().clone();
    let live = cx.new(|cx| Live::new(None, &handle, cx));
    live.update(cx, |live, _| {
        live.home = Some(
            serde_json::from_value(serde_json::json!({
                "projectId": "p", "app": "minibot", "revision": 1, "createdAt": 0, "updatedAt": 0, "status": "idle",
                "session": { "id": "home", "title": "Mini", "cwd": "/synthetic", "harness": "claude", "model": "opus",
                    "runtimeMode": "supervised", "modelSettings": {}, "blocks": [],
                    "nativeAgents": [{ "id": "f1", "name": "Review permissions", "profile": "stop_only", "availability": "addressable",
                        "sourceCallIds": [], "execution": { "id": "exec-f1", "state": "failed", "startedAt": 0 },
                        "lastOperation": { "operationId": "op", "action": "steer", "actor": { "kind": "user" }, "at": 1,
                            "admission": "refused", "reportedBy": "daemon", "reason": REFUSAL } }] }
            }))
            .expect("a synthetic home with a refused run"),
        );
    });
    let data = cx.new(|cx| SideData::new(live.clone(), cx));
    let conversation = cx.new(|cx| Conversation::new(live.clone(), None, cx));
    let (panel, cx) = cx.add_window_view(|_, cx| {
        let mut panel = Subagents::new(live, data, conversation, cx);
        panel.open = true;
        panel.watching = Some(
            serde_json::from_value(serde_json::json!({ "sessions": [{ "sessionId": "kid", "relation": "child", "reports": true,
                "row": { "title": "Token fixer", "projectId": "p", "status": "idle", "needsInput": false, "createdAt": 5,
                    "harness": "codex", "modelSettings": {},
                    "latestTurn": { "runId": "r", "state": "failed", "error": CHILD_ERROR } } }] }))
            .expect("a failed child"),
        );
        panel
    });
    cx.run_until_parked();
    (panel, cx)
}

#[gpui::test]
fn a_failed_row_shows_its_reason_on_one_line_after_its_status(cx: &mut gpui::TestAppContext) {
    let (_, cx) = failed_panel(cx);
    for id in ["agent:kid", "builtin:f1"] {
        let row = cx
            .debug_bounds(Box::leak(format!("subagent-{id}").into_boxed_str()))
            .unwrap_or_else(|| panic!("{id} is listed"));
        let reason = cx
            .debug_bounds(Box::leak(format!("subagent-reason-{id}").into_boxed_str()))
            .unwrap_or_else(|| panic!("{id} names why it failed"));
        assert!(
            reason.right() <= row.right() && reason.bottom() <= row.bottom(),
            "{id}'s reason stays inside its row: {reason:?} in {row:?}"
        );
        assert!(
            reason.size.height < gpui::px(2. * 13. * 1.2),
            "{id}'s reason is one line: {reason:?}"
        );
    }
}

#[gpui::test]
fn an_opened_refused_run_shows_the_machines_refusal(cx: &mut gpui::TestAppContext) {
    let (panel, cx) = failed_panel(cx);
    panel.update(cx, |panel, cx| {
        panel.open_row(Some("builtin:f1".into()), cx)
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("subagent-refusal-builtin:f1").is_some());
}
