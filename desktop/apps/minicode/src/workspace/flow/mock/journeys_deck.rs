use std::collections::HashSet;

use minicode_app_client::rules::navigator::SessionSort;
use minicode_app_client::rules::paths::path_key;

use super::journeys::{SAVED, demo_flow, fresh_conversation, project_of, restored, shown_ids};
use super::*;
use crate::composer::ComposerEvent;
use crate::workspace::snapshot;

pub(super) fn frames(sent: &Sent) -> Vec<serde_json::Value> {
    sent.frames
        .lock()
        .expect("sent frames")
        .iter()
        .filter_map(|frame| serde_json::from_str(frame).ok())
        .collect()
}

pub(super) fn requests(sent: &Sent, method: &str) -> Vec<serde_json::Value> {
    frames(sent)
        .into_iter()
        .filter(|frame| frame["t"] == "req" && frame["method"] == method)
        .collect()
}

pub(super) fn subscribed(sent: &Sent, session: &str) -> bool {
    let mut open = HashSet::new();
    for frame in frames(sent) {
        match frame["t"].as_str() {
            Some("sub")
                if frame["topic"] == "session" && frame["params"]["sessionId"] == session =>
            {
                open.insert(frame["id"].as_u64());
            }
            Some("unsub") => {
                open.remove(&frame["id"].as_u64());
            }
            _ => {}
        }
    }
    !open.is_empty()
}

pub(super) fn new_session_from_menu(flow: &mut Flow) {
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.toggle_new_menu(window, cx)
    });
    flow.cx.run_until_parked();
    flow.cx.simulate_keystrokes("enter");
    flow.cx.run_until_parked();
}

pub(super) fn send_draft(flow: &mut Flow, text: &str) {
    let draft = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .new_session_draft()
            .cloned()
            .expect("New session opens a draft")
    });
    flow.until("the new-chat defaults load", |_, cx| {
        draft.read(cx).start().map(|_| ())
    });
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    let text = text.to_owned();
    composer.update(flow.cx, |_, cx| {
        cx.emit(ComposerEvent::Send {
            text,
            opposite: false,
            attachments: Vec::new(),
        })
    });
}

fn saved_sessions(workspace: &Workspace) -> String {
    workspace
        .settings
        .get(snapshot::KEY)
        .unwrap_or_default()
        .to_owned()
}

#[gpui::test]
fn releases_an_idle_conversation_the_deck_moved_away_from(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.open(SAVED);
    assert!(subscribed(&flow.sent, SAVED));
    flow.open("session-9");
    let sent = flow.sent.clone();
    flow.until("the idle conversation's feed is released", |_, _| {
        (!subscribed(&sent, SAVED)).then_some(())
    });
    flow.until(
        "the saved deck names the new conversation",
        |workspace, _| {
            saved_sessions(workspace)
                .contains("session-9")
                .then_some(())
        },
    );
    flow.workspace.read_with(flow.cx, |workspace, _| {
        assert!(!saved_sessions(workspace).contains(SAVED));
        assert!(workspace.sessions.rows().any(|row| row.id == SAVED));
    });
}

#[gpui::test]
fn lists_every_checkouts_sessions_in_one_project_and_starts_a_new_session_in_the_project_folder(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Project, cx)
    });
    flow.open(SAVED);
    let ((project_id, project_cwd), other) = flow.workspace.read_with(flow.cx, |workspace, _| {
        let project = project_of(workspace, SAVED);
        let other = workspace
            .sessions
            .projects()
            .iter()
            .find(|other| other.env.is_none() && path_key(&other.cwd) != path_key(&project.1))
            .map(|other| other.cwd.clone())
            .expect("another local project");
        (project, other)
    });
    let every_checkout = ["session-rich", "session-3", SAVED];
    let pick = |flow: &mut Flow, path: &str| {
        let path = path.to_owned();
        flow.workspace.update_in(flow.cx, |workspace, window, cx| {
            workspace.navigate_project(Some(&path), window, cx)
        });
    };
    pick(&mut flow, &project_cwd);
    flow.until("every checkout's sessions are listed", |workspace, _| {
        let cards = shown_ids(workspace);
        every_checkout
            .iter()
            .all(|id| cards.iter().any(|card| card == id))
            .then_some(())
    });
    pick(&mut flow, &other);
    flow.until("the other project's sessions are listed", |workspace, _| {
        shown_ids(workspace)
            .iter()
            .any(|card| card == "session-4")
            .then_some(())
    });
    pick(&mut flow, &project_cwd);
    flow.until("every checkout's sessions return", |workspace, _| {
        let cards = shown_ids(workspace);
        every_checkout
            .iter()
            .all(|id| cards.iter().any(|card| card == id))
            .then_some(())
    });
    flow.open("session-3");
    let worktree = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| row.id == "session-3")
            .map(|row| row.cwd.clone())
            .expect("session-3's row")
    });
    assert_ne!(path_key(&worktree), path_key(&project_cwd));
    new_session_from_menu(&mut flow);
    send_draft(&mut flow, "Start in the project folder");
    let sent = flow.sent.clone();
    let created = flow.until("the session is created", |_, _| {
        requests(&sent, "sessions.create").pop()
    });
    assert_eq!(created["params"]["projectId"], project_id.as_str());
    assert_ne!(created["params"]["worktreeCwd"], worktree.as_str());
}

#[gpui::test]
fn starts_a_new_session_in_the_project_picked_in_the_navigator_not_the_open_conversations(
    cx: &mut TestAppContext,
) {
    crate::workspace::narrow::tests::explorer_layout(cx);
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Project, cx)
    });
    flow.open(SAVED);
    let (open_cwd, other_id, other_cwd) = flow.workspace.read_with(flow.cx, |workspace, _| {
        let (_, open_cwd) = project_of(workspace, SAVED);
        let (other_id, other_cwd) = project_of(workspace, "session-4");
        (open_cwd, other_id, other_cwd)
    });
    assert_ne!(path_key(&open_cwd), path_key(&other_cwd));
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.navigate_project(Some(&other_cwd), window, cx)
    });
    flow.until("only the picked project is listed", |workspace, _| {
        let cards = shown_ids(workspace);
        (cards.iter().any(|card| card == "session-4") && !cards.iter().any(|card| card == SAVED))
            .then_some(())
    });
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        assert_eq!(
            workspace
                .open
                .as_ref()
                .map(|view| view.read(cx).row_id().to_owned()),
            Some(SAVED.to_owned()),
            "a navigator pick does not open the project"
        );
    });
    new_session_from_menu(&mut flow);
    send_draft(&mut flow, "Start in the picked project");
    let sent = flow.sent.clone();
    let created = flow.until("the session is created", |_, _| {
        requests(&sent, "sessions.create").pop()
    });
    assert_eq!(created["params"]["projectId"], other_id.as_str());
}

#[gpui::test]
fn a_new_session_beside_a_worktree_conversation_starts_in_its_project_folder(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.open("session-3");
    let (project_cwd, worktree) = flow.workspace.read_with(flow.cx, |workspace, _| {
        let (_, project_cwd) = project_of(workspace, "session-3");
        let worktree = workspace
            .sessions
            .rows()
            .find(|row| row.id == "session-3")
            .map(|row| row.cwd.clone())
            .expect("session-3's row");
        (project_cwd, worktree)
    });
    assert_ne!(path_key(&worktree), path_key(&project_cwd));
    new_session_from_menu(&mut flow);
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        assert_eq!(workspace.problems, Vec::<String>::new());
        let draft = workspace
            .new_session_draft()
            .expect("New session opens a draft");
        assert_eq!(draft.read(cx).cwd(), project_cwd);
    });
}

#[gpui::test]
fn lists_a_conversation_started_here_once_under_its_daemon_id(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    let before: HashSet<String> = flow.workspace.read_with(flow.cx, |workspace, _| {
        shown_ids(workspace).into_iter().collect()
    });
    let created = fresh_conversation(&mut flow, "Fresh conversation");
    flow.until("the daemon lists the created session", |workspace, _| {
        workspace
            .sessions
            .rows()
            .any(|row| row.id == created)
            .then_some(())
    });
    flow.until("the rail lists it once", |workspace, _| {
        let added: Vec<String> = shown_ids(workspace)
            .into_iter()
            .filter(|id| !before.contains(id))
            .collect();
        (added == [created.clone()]).then_some(())
    });
}

#[gpui::test]
fn keeps_an_inactive_tab_whose_conversation_runs_in_a_worktree_in_the_saved_workspace(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.open("session-3");
    flow.open_beside(SAVED);
    flow.until("the saved workspace keeps both tabs", |workspace, _| {
        let saved = snapshot::parse(workspace.settings.get(snapshot::KEY)?)?;
        let focused: Vec<&str> = saved
            .tabs
            .iter()
            .map(|tab| tab.focused_id.as_str())
            .collect();
        (focused.contains(&SAVED) && focused.contains(&"session-3")).then_some(())
    });
    flow.workspace.read_with(flow.cx, |workspace, _| {
        assert_eq!(workspace.decks.active_session(), Some(SAVED));
    });
}

const TEN_PAINTS_AND_A_SECOND: std::time::Duration =
    std::time::Duration::from_millis(10 * 120 + 1_000);

fn saved_layout(flow: &Flow) -> Option<String> {
    crate::device::DeviceSettings::load(flow.data.path())
        .get(snapshot::KEY)
        .map(str::to_owned)
}

#[gpui::test]
fn saves_a_layout_change_made_while_a_turn_streams(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    flow.until_action("an idle session offers Send", ComposerPrimaryAction::Send);
    flow.send("Stream while the layout changes");
    flow.until_action("the turn streams", ComposerPrimaryAction::Stop);
    let cwd = flow
        .workspace
        .read_with(flow.cx, |workspace, _| project_of(workspace, SAVED).1);
    let mut saves = vec![saved_layout(&flow)];
    let file = format!("{cwd}/src/main.ts");
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.tree_event(
            &minicode_files::tree::TreeEvent::Open {
                path: file.clone(),
                pin: false,
            },
            window,
            cx,
        )
    });
    let started = Instant::now();
    while started.elapsed() < TEN_PAINTS_AND_A_SECOND {
        flow.cx.update(|window, _| window.refresh());
        flow.cx.run_until_parked();
        let saved = saved_layout(&flow);
        if saves.last() != Some(&saved) {
            saves.push(saved);
        }
        std::thread::sleep(POLL);
    }
    flow.workspace.read_with(flow.cx, |workspace, _| {
        assert!(
            workspace.sessions.rows().any(|row| row.id == SAVED
                && row.status
                    == minicode_connection::minicode_protocol::sessions::SessionStatus::Running),
            "the turn streamed throughout"
        );
    });
    let changes = &saves[1..];
    assert_eq!(changes.len(), 1, "{changes:#?}");
    assert!(
        changes[0]
            .as_deref()
            .is_some_and(|saved| saved.contains("src/main.ts")),
        "{changes:#?}"
    );
}
