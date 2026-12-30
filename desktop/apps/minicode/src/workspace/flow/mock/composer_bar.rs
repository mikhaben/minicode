use gpui::Modifiers;
use minicode_connection::minicode_protocol::sessions::{
    ProjectsOpen, ProjectsOpenParams, WorkspaceMode,
};
use minicode_connection::minicode_protocol::worktrees::{WorktreesList, WorktreesListParams};
use minicode_ui::locator::{Find, find, located, start_locating};

use super::journeys::{SAVED, demo_flow, restored, until_drawn};
use super::*;
use crate::composer::{MACHINE_CHIP, WORKSPACE_BUBBLE};
use crate::new_session::NewSession;
use minicode_source_control::workspace_picker::existing_worktrees;

const REMOTE: &str = "mock-remote";

fn redraw(flow: &mut Flow) {
    flow.cx.update(|window, cx| {
        minicode_ui::locator::begin_frame(cx);
        window.refresh();
    });
    flow.cx.run_until_parked();
}

fn drawn(flow: &mut Flow, selector: &'static str) -> bool {
    redraw(flow);
    flow.cx.debug_bounds(selector).is_some()
}

pub(super) fn click(flow: &mut Flow, label: &str) {
    redraw(flow);
    let bounds = flow.cx.read(|cx| {
        find(located(cx), &Find::Label(label.to_owned()), None)
            .unwrap_or_else(|| {
                let labels: Vec<_> = located(cx)
                    .iter()
                    .map(|found| found.label.clone())
                    .collect();
                panic!("{label} on screen among {labels:?}")
            })
            .bounds
    });
    flow.cx.simulate_click(bounds.center(), Modifiers::none());
    flow.cx.run_until_parked();
}

fn click_selector(flow: &mut Flow, selector: &'static str) {
    let started = Instant::now();
    let bounds = loop {
        redraw(flow);
        if let Some(bounds) = flow.cx.debug_bounds(selector) {
            break bounds;
        }
        assert!(started.elapsed() < WAIT, "{selector} is not drawn");
        std::thread::sleep(POLL);
    };
    flow.cx.simulate_click(bounds.center(), Modifiers::none());
    flow.cx.run_until_parked();
}

fn draft_on_remote(workspace: &Workspace, cx: &App) -> Option<Entity<NewSession>> {
    let draft = workspace.new_session_draft()?;
    let cwd = draft.read(cx).cwd().to_owned();
    workspace
        .sessions
        .projects()
        .iter()
        .any(|project| project.env.as_deref() == Some(REMOTE) && project.cwd == cwd)
        .then(|| draft.clone())
}

#[gpui::test]
fn the_composers_machine_chip_starts_a_chat_on_the_picked_machine_and_moves_a_draft_there(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.cx.update(|_, cx| start_locating(cx));
    flow.until("the remote machine is bridged", |workspace, _| {
        workspace.remotes.contains_key(REMOTE).then_some(())
    });
    restored(&mut flow);
    let (local, remote) = flow.workspace.read_with(flow.cx, |workspace, _| {
        let remote = workspace
            .machine_rows
            .iter()
            .find(|row| row.environment_id == REMOTE)
            .map(|row| row.name.clone())
            .expect("the demo pairs the remote machine");
        (workspace.local_name(), remote)
    });
    assert!(
        !drawn(&mut flow, MACHINE_CHIP),
        "an open chat never offers a machine choice"
    );
    ready_draft(&mut flow);
    click_selector(&mut flow, MACHINE_CHIP);
    click(&mut flow, &remote);
    let draft = flow.until("a draft opens on the remote machine", draft_on_remote);
    let tabs = flow.workspace.read_with(flow.cx, |workspace, _| {
        assert!(
            workspace
                .decks
                .tabs()
                .iter()
                .any(|tab| tab.content_id == SAVED),
            "the open chat keeps its tab"
        );
        workspace.decks.tabs().len()
    });

    let first = draft.entity_id();
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    composer.update(flow.cx, |composer, cx| composer.set_text("Carry me", cx));
    click_selector(&mut flow, MACHINE_CHIP);
    click(&mut flow, &local);
    let moved = flow.until("the draft moves to this machine", |workspace, cx| {
        let draft = workspace.new_session_draft()?;
        (draft.entity_id() != first && draft_on_remote(workspace, cx).is_none())
            .then(|| draft.clone())
    });
    let text = moved.read_with(flow.cx, |draft, cx| {
        draft.composer().read(cx).draft(cx).map(|draft| draft.text)
    });
    assert_eq!(text.as_deref(), Some("Carry me"));
    assert_eq!(
        flow.workspace.read_with(flow.cx, |workspace, _| (
            workspace.decks.tabs().len(),
            workspace.new_sessions.len()
        )),
        (tabs, 1),
        "the draft moved in its own tab"
    );
    assert!(drawn(&mut flow, MACHINE_CHIP));
    assert_eq!(flow.problems(), Vec::<String>::new());
}

#[gpui::test]
fn a_drafts_workspace_bar_starts_the_chat_in_a_new_worktree(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.new_session(None, window, cx)
    });
    let draft = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace.new_session_draft().cloned().expect("a draft")
    });
    flow.until("the new-chat defaults load", |_, cx| {
        draft.read(cx).start().map(|_| ())
    });
    assert!(
        drawn(&mut flow, "workspace-mode"),
        "the draft offers its working copy"
    );
    assert!(drawn(&mut flow, "branch-picker"));
    let bubble = flow
        .cx
        .debug_bounds("composer-workspace-bubble")
        .expect("the new session's workspace bubble");
    let branch = flow
        .cx
        .debug_bounds("branch-picker")
        .expect("branch segment");
    assert!(
        bubble.contains(&branch.center()),
        "the branch is a segment of the bubble"
    );
    let started = Instant::now();
    while !drawn(&mut flow, "branch-picker-popover") {
        assert!(
            started.elapsed() < WAIT,
            "the bubble's branch segment opens the existing branch menu once its branch loads"
        );
        click_selector(&mut flow, "branch-picker");
        std::thread::sleep(POLL);
    }
    flow.cx.simulate_keystrokes("escape");
    assert!(!drawn(&mut flow, "branch-picker-popover"));

    click_selector(&mut flow, "workspace-mode");
    click_selector(&mut flow, "workspace-New worktree");
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    assert_eq!(
        composer.read_with(flow.cx, |composer, cx| composer
            .draft_workspace(cx)
            .map(|workspace| workspace.mode)),
        Some(WorkspaceMode::Worktree)
    );
    assert!(
        !drawn(&mut flow, "branch-picker"),
        "a new worktree draws its base instead of the branch"
    );

    composer.update(flow.cx, |_, cx| {
        cx.emit(crate::composer::ComposerEvent::Send {
            text: "Work beside the checkout".into(),
            opposite: false,
            attachments: Vec::new(),
        })
    });
    flow.until("the created chat opens", |workspace, _| {
        (workspace.new_session_draft().is_none() && workspace.open.is_some()).then_some(())
    });
    let created = super::journeys_deck::requests(&flow.sent, "worktrees.create");
    let branch = created
        .first()
        .and_then(|frame| frame["params"]["branch"].as_str())
        .expect("a worktree was created")
        .to_owned();
    assert!(branch.starts_with("mc/"), "{branch}");
    let create = super::journeys_deck::requests(&flow.sent, "sessions.create");
    let params = &create.last().expect("the chat was created")["params"];
    assert_eq!(params["autoWorktreeBranch"], branch.as_str());
    assert!(params["worktreeCwd"].as_str().is_some(), "{params}");
    assert_eq!(flow.problems(), Vec::<String>::new());
}

fn ready_draft(flow: &mut Flow) -> Entity<NewSession> {
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.new_session(None, window, cx)
    });
    flow.until("the new chat is ready", |workspace, cx| {
        let draft = workspace.new_session_draft()?;
        draft.read(cx).start().map(|_| draft.clone())
    })
}

fn composer_text(composer: &Entity<crate::composer::Composer>, cx: &App) -> Option<String> {
    composer.read(cx).draft(cx).map(|draft| draft.text)
}

#[gpui::test]
fn picking_an_existing_worktree_in_a_new_chat_creates_its_session_there_with_the_text_kept(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    let project_id = flow.workspace.read_with(flow.cx, |workspace, cx| {
        live_value(workspace, cx)
            .expect("the open session")
            .project_id
            .clone()
    });
    let listed = flow.call::<WorktreesList>(WorktreesListParams {
        project_id,
        app: None,
    });
    let tree = existing_worktrees(&listed)
        .into_iter()
        .next()
        .expect("the demo project has an existing worktree");
    let draft = ready_draft(&mut flow);
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    composer.update(flow.cx, |composer, cx| composer.set_text("Keep this", cx));
    click_selector(&mut flow, "workspace-mode");
    click_selector(&mut flow, "workspace-existing");
    click_selector(&mut flow, "workspace-tree-0");
    let sent = flow.sent.clone();
    let path = tree.path.clone();
    flow.until(
        "the session is created in the picked worktree",
        move |_, _| {
            super::journeys_deck::requests(&sent, "sessions.create")
                .iter()
                .any(|frame| {
                    frame["params"]["worktreeCwd"] == path.as_str()
                        && frame["params"]["initialMessage"].is_null()
                })
                .then_some(())
        },
    );
    let view = flow.until("the created session opens in the tab", |workspace, _| {
        workspace
            .new_session_draft()
            .is_none()
            .then(|| workspace.open.clone())
            .flatten()
    });
    let opened = view.read_with(flow.cx, |view, _| view.composer().clone());
    assert_eq!(
        flow.cx.read(|cx| composer_text(&opened, cx)),
        Some("Keep this".to_owned()),
        "the typed text stays with the chat"
    );
    assert_eq!(flow.problems(), Vec::<String>::new());
}

#[gpui::test]
fn undo_of_a_chat_started_in_a_new_worktree_returns_the_new_chat_in_new_worktree_mode(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.cx.update(|_, cx| minicode_ui::field::bind_keys(cx));
    flow.workspace.update(flow.cx, |workspace, _| {
        workspace
            .settings
            .set(device::UNDO_SEND, "1")
            .expect("Undo send is on");
    });
    restored(&mut flow);
    let draft = ready_draft(&mut flow);
    click_selector(&mut flow, "workspace-mode");
    click_selector(&mut flow, "workspace-New worktree");
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    composer.update(flow.cx, |composer, cx| {
        composer.type_and_send("Undo me", false, cx)
    });
    flow.until("the created chat opens", |workspace, _| {
        (workspace.new_session_draft().is_none() && workspace.open.is_some()).then_some(())
    });
    click_selector(&mut flow, "composer-undo");
    let back = flow.until(
        "Undo returns the new chat with its text",
        |workspace, cx| {
            let draft = workspace.new_session_draft()?;
            let composer = draft.read(cx).composer().clone();
            (composer_text(&composer, cx).as_deref() == Some("Undo me")).then_some(composer)
        },
    );
    assert_eq!(
        back.read_with(flow.cx, |composer, cx| composer
            .draft_workspace(cx)
            .map(|workspace| workspace.mode)),
        Some(WorkspaceMode::Worktree),
        "the new chat is again set to start in a new worktree"
    );
    assert_eq!(flow.problems(), Vec::<String>::new());
}

#[gpui::test]
fn a_held_first_send_hides_the_workspace_bubble_until_undo_returns_the_draft(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.cx.update(|_, cx| minicode_ui::field::bind_keys(cx));
    flow.workspace.update(flow.cx, |workspace, _| {
        workspace
            .settings
            .set(device::UNDO_SEND, "1")
            .expect("Undo send is on");
    });
    restored(&mut flow);
    let draft = ready_draft(&mut flow);
    assert!(
        drawn(&mut flow, WORKSPACE_BUBBLE),
        "the new chat offers its project, checkout and branch"
    );
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    composer.update(flow.cx, |composer, cx| {
        composer.type_and_send("Hold me", false, cx)
    });
    flow.until("the created chat opens", |workspace, _| {
        (workspace.new_session_draft().is_none() && workspace.open.is_some()).then_some(())
    });
    until_drawn(&mut flow, "composer-undo");
    assert!(
        !drawn(&mut flow, WORKSPACE_BUBBLE),
        "a chat whose first message is held no longer offers to change where it starts"
    );
    click_selector(&mut flow, "composer-undo");
    flow.until(
        "Undo returns the new chat with its text",
        |workspace, cx| {
            let draft = workspace.new_session_draft()?;
            let composer = draft.read(cx).composer().clone();
            (composer_text(&composer, cx).as_deref() == Some("Hold me")).then_some(())
        },
    );
    assert!(
        drawn(&mut flow, WORKSPACE_BUBBLE),
        "the returned draft offers its project, checkout and branch again"
    );
    assert_eq!(flow.problems(), Vec::<String>::new());
}

#[gpui::test]
fn the_machine_chip_moves_a_new_chat_to_the_machines_first_listed_project(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.cx.update(|_, cx| start_locating(cx));
    flow.until("the remote machine is bridged", |workspace, _| {
        workspace.remotes.contains_key(REMOTE).then_some(())
    });
    let unlisted = flow
        .call::<ProjectsOpen>(ProjectsOpenParams {
            cwd: "/isolated/aaa-opened-unlisted".into(),
            app: None,
        })
        .cwd;
    let listed = flow.until(
        "the opened folder is this machine's first project",
        |workspace, _| {
            let mine = workspace
                .sessions
                .projects()
                .iter()
                .filter(|project| project.env.is_none())
                .collect::<Vec<_>>();
            let first = mine.first()?;
            (first.cwd == unlisted && !first.listed).then_some(())?;
            mine.iter()
                .find(|project| project.listed)
                .map(|project| project.cwd.clone())
        },
    );
    restored(&mut flow);
    let (local, remote) = flow.workspace.read_with(flow.cx, |workspace, _| {
        let remote = workspace
            .machine_rows
            .iter()
            .find(|row| row.environment_id == REMOTE)
            .map(|row| row.name.clone())
            .expect("the demo pairs the remote machine");
        (workspace.local_name(), remote)
    });
    let draft = ready_draft(&mut flow);
    let file = minicode_ui::draft_files::DraftFile::new(
        minicode_ui::draft_files::Bytes::Held(Arc::new(b"machine draft bytes".to_vec())),
        "draft.txt",
        Some("text/plain"),
        19,
    );
    let kept = file.clone();
    draft
        .read_with(flow.cx, |draft, _| draft.composer().clone())
        .update(flow.cx, |composer, cx| {
            composer.set_text("Keep the file and text", cx);
            composer.add(vec![file], cx);
        });
    click_selector(&mut flow, MACHINE_CHIP);
    click(&mut flow, &remote);
    let remote_draft = flow.until("a draft opens on the remote machine", draft_on_remote);
    remote_draft.read_with(flow.cx, |draft, cx| {
        let restored = draft
            .composer()
            .read(cx)
            .draft(cx)
            .expect("transferred draft");
        assert_eq!(restored.text, "Keep the file and text");
        assert_eq!(
            restored.files.len(),
            1,
            "machine switching keeps unsent files"
        );
        assert_eq!(restored.files[0].id, kept.id);
        assert_eq!(
            restored.files[0].read().expect("held content"),
            kept.read().expect("original held content")
        );
    });
    let first = remote_draft.entity_id();
    click_selector(&mut flow, MACHINE_CHIP);
    click(&mut flow, &local);
    let moved = flow.until("the draft moves to this machine", |workspace, cx| {
        let draft = workspace.new_session_draft()?;
        (draft.entity_id() != first).then(|| draft.read(cx).cwd().to_owned())
    });
    assert_eq!(moved, listed, "React's rail lists only listed projects");
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        let draft = workspace
            .new_session_draft()
            .expect("local draft tab")
            .read(cx)
            .composer()
            .read(cx)
            .draft(cx)
            .expect("local draft content");
        assert_eq!(draft.text, "Keep the file and text");
        assert_eq!(draft.files.len(), 1);
        assert_eq!(draft.files[0].id, kept.id);
        assert_eq!(
            draft.files[0].read().expect("restored held content"),
            kept.read().expect("original held content")
        );
    });
    assert_eq!(flow.problems(), Vec::<String>::new());
}

#[gpui::test]
fn opening_and_closing_the_composers_menus_never_moves_the_open_chats_composer(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.cx.update(|_, cx| start_locating(cx));
    restored(&mut flow);
    let frame = |flow: &mut Flow| {
        redraw(flow);
        ["composer", "composer-pill", "composer-model"].map(|selector| {
            flow.cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector}"))
        })
    };
    let rest = frame(&mut flow);
    for trigger in [
        "composer-model",
        crate::access_picker::ACCESS_PICKER,
        "composer-plus",
        "footer-provider-usage",
    ] {
        click_selector(&mut flow, trigger);
        assert_eq!(frame(&mut flow), rest, "{trigger} open");
        flow.cx.simulate_keystrokes("escape");
        flow.cx.run_until_parked();
        assert_eq!(frame(&mut flow), rest, "{trigger} closed");
        let bounds = rest[2];
        flow.cx
            .simulate_mouse_move(bounds.center(), None, Modifiers::none());
        assert_eq!(frame(&mut flow), rest, "hovering a composer button");
        flow.cx.simulate_mouse_move(
            rest[0].origin - gpui::point(gpui::px(0.), gpui::px(40.)),
            None,
            Modifiers::none(),
        );
    }
}
