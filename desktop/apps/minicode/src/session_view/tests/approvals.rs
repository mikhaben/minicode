use super::*;

#[gpui::test]
fn an_edit_waiting_for_approval_shows_its_proposed_change_in_the_card(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.view.update(opened.cx, |view, cx| {
        view.step(
            Ok(Step::Snapshot {
                data: serde_json::from_value(json!({ "kind": "snapshot", "value": {
                    "projectId": "p", "app": "minicode", "revision": 1, "status": "running", "runId": "r1",
                    "createdAt": 0, "updatedAt": 0,
                    "session": {
                        "id": "s-1", "harness": "claude", "model": "", "modelSettings": {},
                        "runtimeMode": "supervised", "title": "S", "cwd": "/work/atlas",
                        "busy": true,
                        "blocks": [
                            { "id": "u0", "role": "user", "text": "Fix it",
                              "turn": { "runId": "r1", "state": "running", "dispatchedAt": 1 } },
                            { "id": "t1", "role": "tool", "title": "Edit", "kind": "edit",
                              "status": "pending",
                              "preview": { "kind": "write", "path": "/work/atlas/src/app.rs",
                                           "fileName": "app.rs", "additions": 1, "deletions": 1,
                                           "lines": [
                                             { "kind": "del", "text": "let a = 1;", "number": 3 },
                                             { "kind": "add", "text": "let a = 2;", "number": 3 }
                                           ] },
                              "approval": { "requestId": "perm_1" } }
                        ]
                    }
                }}))
                .expect("a session snapshot"),
                cursor: "c1".into(),
            }),
            cx,
        );
    });
    settle(opened.cx);
    let card = opened
        .cx
        .debug_bounds("open-approval-perm_1")
        .expect("the approval waits at the end");
    let preview = opened
        .cx
        .debug_bounds("approval-preview-perm_1")
        .expect("the card shows the proposed edit");
    assert!(
        card.contains(&preview.center()),
        "{card:?} holds {preview:?}"
    );
    assert!(
        opened
            .cx
            .debug_bounds("approval-preview-perm_1-line-1")
            .is_some(),
        "its added line is drawn"
    );
}
