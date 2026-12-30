use super::journeys::{click, demo_flow, project_of, restored};
use super::*;
use gpui::Focusable;
use minicode_connection::minicode_protocol::sessions::{SessionCreateParams, SessionsCreate};
use minicode_connection::minicode_protocol::worktrees::{
    WorktreesCreate, WorktreesCreateParams, WorktreesList, WorktreesListParams, WorktreesRemove,
    WorktreesRemoveParams,
};

#[gpui::test]
fn a_saved_unstarted_conversation_can_select_an_existing_worktree_without_starting_a_turn(
    cx: &mut TestAppContext,
) {
    let (mut flow, server, runtime) = demo_flow(cx, "demo").expect("isolated mock server");
    restored(&mut flow);
    let (project, _) = flow.workspace.read_with(flow.cx, |workspace, _| {
        project_of(workspace, super::journeys::SAVED)
    });
    let tree = flow.call::<WorktreesCreate>(WorktreesCreateParams {
        project_id: project.clone(),
        branch: "mc/saved-choice".into(),
        base: Some("HEAD".into()),
        existing: None,
        cwd: None,
        app: None,
    });
    let session = flow
        .call::<SessionsCreate>(
            serde_json::from_value::<SessionCreateParams>(serde_json::json!({
                "projectId": project, "workspaceMode": "current",
                "harness": "claude", "model": "claude:opus-5-5", "runtimeMode": "supervised"
            }))
            .expect("unstarted session"),
        )
        .session_id;
    flow.open(&session);
    flow.until("the unstarted conversation is shown", |workspace, cx| {
        (live_value(workspace, cx)?.session.id == session).then_some(())
    });
    flow.cx.update(|window, _| window.activate_window());
    click(&mut flow, "workspace-mode");
    minicode_launch::testing::render_frame(flow.cx);
    assert!(
        flow.cx.debug_bounds("workspace-existing").is_some(),
        "saved, unstarted conversations keep React's Existing worktree choice"
    );
    click(&mut flow, "workspace-existing");
    let listed = flow.call::<WorktreesList>(WorktreesListParams {
        project_id: project,
        app: None,
    });
    let index = minicode_source_control::workspace_picker::existing_worktrees(&listed)
        .iter()
        .position(|item| item.path == tree.worktree.path)
        .expect("created worktree");
    let composer = flow
        .view()
        .read_with(flow.cx, |view, _| view.composer().clone());
    composer.update(flow.cx, |composer, cx| composer.set_text("Kept draft", cx));
    let faults = crate::support::mock_fault::FaultControl::open(runtime.handle(), &server);
    faults.send(serde_json::json!({"action":"hold", "method":"sessions.selectWorktree"}));
    click(&mut flow, &format!("workspace-tree-{index}"));
    flow.until_sent_with(
        "\"method\":\"sessions.selectWorktree\"",
        &[&tree.worktree.path],
    );
    assert!(composer.read_with(flow.cx, |composer, _| composer.locked()));
    flow.cx
        .update(|window, cx| window.focus(&composer.read(cx).focus_handle(cx), cx));
    flow.cx.simulate_input("must not be entered");
    assert_eq!(
        composer.read_with(flow.cx, |composer, cx| composer
            .field()
            .read(cx)
            .text()
            .to_owned()),
        "Kept draft"
    );
    faults.send(serde_json::json!({"action":"release", "method":"sessions.selectWorktree"}));
    flow.until(
        "the saved conversation selects the worktree",
        |workspace, cx| {
            let value = live_value(workspace, cx)?;
            (value.session.id == session
                && value.session.worktree_cwd.as_deref() == Some(tree.worktree.path.as_str())
                && !open_view(workspace).read(cx).composer().read(cx).locked())
            .then_some(())
        },
    );
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        let value = live_value(workspace, cx).expect("selected session");
        assert!(
            value.session.blocks.is_empty(),
            "selection must not start a turn"
        );
        assert_eq!(value.status, SessionStatus::Idle);
    });
    minicode_launch::testing::render_frame(flow.cx);
    assert!(flow.cx.debug_bounds("workspace-existing-menu").is_none());
    let composer = flow
        .view()
        .read_with(flow.cx, |view, _| view.composer().clone());
    assert!(
        flow.cx.update(|window, cx| composer
            .read(cx)
            .focus_handle(cx)
            .contains_focused(window, cx)),
        "selection returns to the same conversation's composer"
    );
}

#[gpui::test]
fn a_refused_removed_worktree_choice_keeps_its_picker_open_for_retry(cx: &mut TestAppContext) {
    let (mut flow, server, runtime) = demo_flow(cx, "demo").expect("isolated mock server");
    restored(&mut flow);
    let (project, checkout) = flow.workspace.read_with(flow.cx, |workspace, _| {
        project_of(workspace, super::journeys::SAVED)
    });
    let tree = flow.call::<WorktreesCreate>(WorktreesCreateParams {
        project_id: project.clone(),
        branch: "mc/refused-choice".into(),
        base: Some("HEAD".into()),
        existing: None,
        cwd: None,
        app: None,
    });
    let session = flow
        .call::<SessionsCreate>(
            serde_json::from_value::<SessionCreateParams>(serde_json::json!({
                "projectId": project, "worktreeCwd": tree.worktree.path,
                "harness": "claude", "model": "claude:opus-5-5", "runtimeMode": "supervised"
            }))
            .expect("removed workspace session"),
        )
        .session_id;
    flow.call::<WorktreesRemove>(WorktreesRemoveParams {
        project_id: project,
        path: tree.worktree.path,
        force: Some(true),
        keep_sessions: Some(true),
        app: None,
    });
    flow.open(&session);
    flow.until("the removed workspace is shown", |workspace, cx| {
        let value = live_value(workspace, cx)?;
        (value.session.id == session && value.session.worktree_removed).then_some(())
    });
    flow.cx.update(|window, _| window.activate_window());
    let faults = crate::support::mock_fault::FaultControl::open(runtime.handle(), &server);
    faults.send(serde_json::json!({"action":"fail", "method":"sessions.selectWorktree", "times":1, "error":crate::support::mock_fault::wire_error("unavailable", "synthetic workspace refusal")}));
    click(&mut flow, "working-copy-picker");
    click(&mut flow, "working-copy-0");
    flow.until("selection refusal is shown", |workspace, cx| {
        open_view(workspace)
            .read(cx)
            .composer()
            .read(cx)
            .file_notice()
            .filter(|error| error.contains("synthetic workspace refusal"))
            .map(|_| ())
    });
    minicode_launch::testing::render_frame(flow.cx);
    assert!(
        flow.cx.debug_bounds("working-copies").is_some(),
        "a rejected choice keeps its picker open"
    );
    assert!(flow.workspace.read_with(flow.cx, |workspace, cx| {
        live_value(workspace, cx)
            .expect("session")
            .session
            .worktree_removed
    }));
    flow.cx.simulate_keystrokes("enter");
    flow.until("retry selects the project checkout", |workspace, cx| {
        let value = live_value(workspace, cx)?;
        (value.session.id == session
            && !value.session.worktree_removed
            && value.session.worktree_cwd.is_none()
            && value.session.cwd == checkout
            && !open_view(workspace).read(cx).composer().read(cx).locked())
        .then_some(())
    });
    minicode_launch::testing::render_frame(flow.cx);
    assert!(flow.cx.debug_bounds("working-copies").is_none());
    let composer = flow
        .view()
        .read_with(flow.cx, |view, _| view.composer().clone());
    assert!(flow.cx.update(|window, cx| {
        composer
            .read(cx)
            .focus_handle(cx)
            .contains_focused(window, cx)
    }));
}
