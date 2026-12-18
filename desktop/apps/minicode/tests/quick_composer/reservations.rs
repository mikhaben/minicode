use super::*;
use minicode_app_client::rules::worktree_reservations::REMOVING_MESSAGE;
use minicode_connection::minicode_protocol::worktrees::{
    Worktree, WorktreesCreate, WorktreesCreateParams,
};
use minicode_native::quick_composer::workspace::GitKind;

#[gpui::test]
fn a_reservation_after_quick_create_returns_the_created_draft_for_recovery(
    cx: &mut TestAppContext,
) {
    let Some((view, cx, calls, served)) = mount(cx) else {
        return;
    };
    let tree = tree(&served);
    calls.borrow_mut().reserve_after_create = true;
    calls
        .borrow_mut()
        .reserved_worktrees
        .insert(tree.path.clone());
    picker(&view, cx).update(cx, |picker, cx| picker.select_worktree(tree, cx));
    cx.run_until_parked();
    view.update(cx, |view, cx| {
        view.prompt().update(cx, |field, cx| {
            field.set_text("/draft A held created session", cx)
        });
        view.submit(false, cx);
    });
    until(&view, cx, "the post-create reservation settles", |view| {
        (!view.is_busy()).then_some(())
    });
    assert_eq!(served.creates().len(), 1);
    assert_eq!(
        calls.borrow().created_drafts.len(),
        1,
        "a late reservation must not lose the created session's retry identity"
    );
    assert!(served.frames("sessions.draft").is_empty());
}

fn tree(served: &Served) -> Worktree {
    support::mock_fault::FaultControl::open(served.runtime.handle(), &served.server)
        .call::<WorktreesCreate>(WorktreesCreateParams {
            project_id: "project-atlas".into(),
            branch: "mc/quick-reservation".into(),
            base: Some("HEAD".into()),
            existing: None,
            cwd: None,
            app: None,
        })
        .worktree
}

fn picker(
    view: &Entity<QuickComposer>,
    cx: &mut VisualTestContext,
) -> Entity<minicode_native::source_control::workspace_picker::WorkspacePicker> {
    until(view, cx, "the git controls load", |view| {
        view.git_enabled().then_some(())
    });
    view.update_in(cx, |view, window, cx| {
        view.toggle_git(GitKind::Workspace, window, cx)
    });
    view.read_with(cx, |view, _| view.git_window())
        .expect("git popup")
        .update(cx, |popup, _, _| popup.workspace_picker())
        .expect("popup open")
        .expect("workspace picker")
}

#[gpui::test]
fn an_existing_quick_worktree_is_rechecked_when_its_menu_choice_is_accepted(
    cx: &mut TestAppContext,
) {
    let Some((view, cx, calls, served)) = mount(cx) else {
        return;
    };
    let tree = tree(&served);
    let picker = picker(&view, cx);
    calls
        .borrow_mut()
        .reserved_worktrees
        .insert(tree.path.clone());
    picker.update(cx, |picker, cx| picker.select_worktree(tree, cx));
    cx.run_until_parked();
    assert!(view.read_with(cx, |view, _| view.workspace().tree.is_none()));
    assert_eq!(
        view.read_with(cx, |view, _| view.error().map(str::to_owned))
            .as_deref(),
        Some(REMOVING_MESSAGE)
    );
}

#[gpui::test]
fn a_quick_draft_cannot_submit_an_explicit_worktree_reserved_after_selection(
    cx: &mut TestAppContext,
) {
    let Some((view, cx, calls, served)) = mount(cx) else {
        return;
    };
    let tree = tree(&served);
    picker(&view, cx).update(cx, |picker, cx| picker.select_worktree(tree.clone(), cx));
    cx.run_until_parked();
    assert!(view.read_with(cx, |view, _| view.workspace().tree.is_some()));
    calls.borrow_mut().reserved_worktrees.insert(tree.path);
    view.update(cx, |view, cx| {
        view.prompt()
            .update(cx, |field, cx| field.set_text("/draft Stay here", cx));
        view.submit(false, cx);
    });
    assert_eq!(calls.borrow().dismissed, 0);
    assert_eq!(prompt_text(&view, cx), "/draft Stay here");
    assert_eq!(
        view.read_with(cx, |view, _| view.error().map(str::to_owned))
            .as_deref(),
        Some(REMOVING_MESSAGE)
    );
}

#[gpui::test]
fn a_quick_draft_rechecks_the_worktree_after_async_launch_setup(cx: &mut TestAppContext) {
    let Some((view, cx, calls, served)) = mount(cx) else {
        return;
    };
    let tree = tree(&served);
    picker(&view, cx).update(cx, |picker, cx| picker.select_worktree(tree.clone(), cx));
    cx.run_until_parked();
    let control = support::mock_fault::FaultControl::open(served.runtime.handle(), &served.server);
    control.send(serde_json::json!({"action":"hold", "method":"worktrees.list"}));
    let before = served.frames("worktrees.list").len();
    view.update(cx, |view, cx| {
        view.prompt().update(cx, |field, cx| {
            field.set_text("/draft Do not enter a late removal", cx)
        });
        view.submit(false, cx);
    });
    until(&view, cx, "launch setup is waiting", |_| {
        (served.frames("worktrees.list").len() > before).then_some(())
    });
    calls.borrow_mut().reserved_worktrees.insert(tree.path);
    control.send(serde_json::json!({"action":"release", "method":"worktrees.list"}));
    until(&view, cx, "the late reservation settles", |view| {
        (!view.is_busy()).then_some(())
    });
    assert!(served.creates().is_empty());
    assert_eq!(
        calls.borrow().refused,
        ["/draft Do not enter a late removal"]
    );
    assert_eq!(
        view.read_with(cx, |view, _| view.error().map(str::to_owned))
            .as_deref(),
        Some(REMOVING_MESSAGE)
    );
}
