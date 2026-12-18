use super::*;

#[gpui::test]
fn an_empty_loaded_chats_worktree_settings_button_opens_worktrees_settings(
    cx: &mut TestAppContext,
) {
    worktree_settings(false, cx);
}

#[gpui::test]
fn a_removed_worktrees_manage_button_opens_worktrees_settings(cx: &mut TestAppContext) {
    worktree_settings(true, cx);
}

fn worktree_settings(removed: bool, cx: &mut TestAppContext) {
    let (fixture, view, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    view.update(cx, |view, cx| {
        let mut host = view.live().value().expect("session").clone();
        host.session.blocks.clear();
        host.session.busy = false;
        host.session.worktree_removed = removed;
        host.session.worktree_cwd = removed.then(|| "/isolated/removed-tree".into());
        view.seed(host, cx);
    });
    let selected = fixture.calls("sessions.selectWorktree").len();
    let tab = workspace.read_with(cx, |workspace, _| {
        workspace.decks.active_id().map(str::to_owned)
    });
    if removed {
        press_debug(cx, "working-copy-picker");
        click(cx, "Manage worktrees…");
    } else {
        press_debug(cx, "workspace-mode");
        click(cx, "Worktree settings");
    }
    workspace.read_with(cx, |workspace, cx| {
        assert_eq!(
            workspace
                .settings_view
                .as_ref()
                .expect("worktree Settings opens")
                .read(cx)
                .page(),
            "worktrees"
        );
        assert_eq!(
            workspace.decks.active_id(),
            tab.as_deref(),
            "opening settings does not change the conversation"
        );
    });
    assert_eq!(
        fixture.calls("sessions.selectWorktree").len(),
        selected,
        "opening settings does not change working copy"
    );
}
