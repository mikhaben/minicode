use gpui::{Modifiers, point, px};
use minicode_connection::minicode_protocol::remote::{
    MachineIdParams, MachinesConnect, MachinesDisconnect,
};
use minicode_connection::minicode_protocol::sessions::{
    ProjectsList, ProjectsListParams, ProjectsOpen, ProjectsOpenParams, SessionCreateParams,
    SessionsCreate,
};
use minicode_ui::locator::{Find, Target, find_in, located, start_locating};

use minicode_app_client::rules::session_list::RowIndicatorKind;

use super::journeys::{SAVED, click, demo_flow, shown_ids, transcript_has, until_drawn};
use super::journeys_deck::requests;
use super::*;
use crate::device::DeviceSettings;
use crate::scope::Scope;
use crate::support::mock_fault::FaultControl;
use crate::workspace::snapshot;

const REMOTE: &str = "mock-remote";
const WORK: &str = "/isolated/agent-work";

mod agent_feeds;
mod closed_turn;

fn remote_id(raw: &str) -> String {
    Scope {
        env: Some(REMOTE.into()),
    }
    .id(raw)
}

fn bridged(flow: &mut Flow) {
    flow.until("the remote machine is bridged", |workspace, _| {
        workspace.remotes.contains_key(REMOTE).then_some(())
    });
}

fn rail_paths(workspace: &Workspace, cx: &App) -> Vec<String> {
    let model = workspace.rail_model(cx);
    model
        .pinned
        .iter()
        .chain(model.groups.iter().flat_map(|group| &group.projects))
        .chain(model.projects.iter())
        .map(|project| project.path.clone())
        .collect()
}

fn card_kind(workspace: &Workspace, id: &str) -> Option<RowIndicatorKind> {
    workspace
        .rail_items
        .iter()
        .find_map(|item| match &item.item {
            Item::Session(card) if card.id == id => Some(card.indicator.kind),
            _ => None,
        })
}

fn marked(flow: &mut Flow, label: &str, card: &str, running: bool) {
    flow.until(label, |workspace, _| {
        let kind = card_kind(workspace, card)?;
        let shown = matches!(
            kind,
            RowIndicatorKind::Working | RowIndicatorKind::Sending | RowIndicatorKind::Needs
        );
        (shown == running).then_some(())
    });
}

fn run_remote_turn(flow: &mut Flow) -> String {
    bridged(flow);
    let card = remote_id(SAVED);
    flow.open_beside(&card);
    marked(flow, "the remote session starts idle", &card, false);
    flow.until_action("an idle session offers Send", ComposerPrimaryAction::Send);
    flow.send("Run on the other machine");
    flow.until_action("the remote turn runs", ComposerPrimaryAction::Stop);
    marked(flow, "the rail marks the remote turn", &card, true);
    card
}

#[gpui::test]
fn opens_and_archives_another_machines_session_in_a_folder_it_registered_for_work_without_adding_it(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    bridged(&mut flow);
    flow.call::<ProjectsOpen>(ProjectsOpenParams {
        cwd: WORK.into(),
        app: None,
    });
    let work = flow.call_on::<ProjectsOpen>(
        Some(REMOTE),
        ProjectsOpenParams {
            cwd: WORK.into(),
            app: None,
        },
    );
    let params = serde_json::from_value::<SessionCreateParams>(serde_json::json!({
        "projectId": work.id, "harness": "claude", "model": "claude:opus-5-5",
        "runtimeMode": "supervised", "initialMessage": { "text": "Build it remotely" },
    }))
    .expect("create params");
    let raw = flow
        .call_on::<SessionsCreate>(Some(REMOTE), params)
        .session_id;
    let card = remote_id(&raw);
    flow.until("the remote work session lists", |workspace, _| {
        shown_ids(workspace).contains(&card).then_some(())
    });
    flow.open(&card);
    flow.until("its transcript shows", |workspace, cx| {
        user_texts(live_value(workspace, cx)?)
            .iter()
            .any(|text| text == "Build it remotely")
            .then_some(())
    });
    flow.until_action("its first turn runs", ComposerPrimaryAction::Stop);
    flow.stop();
    flow.until_action("the stopped session is idle", ComposerPrimaryAction::Send);
    flow.cx.update(|_, cx| start_locating(cx));
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.open_session_menu(&card, point(px(80.), px(80.)), cx)
    });
    flow.cx.update(|window, cx| {
        minicode_ui::locator::begin_frame(cx);
        window.refresh();
        window.simulate_next_frame(cx);
    });
    let menu_item_prefix = format!("session-menu-{card}-item-");
    let archive = flow.cx.read(|cx| {
        find_in(
            located(cx).iter().filter(|row| {
                row.target == Target::Press
                    && row
                        .id
                        .as_ref()
                        .is_some_and(|id| id.starts_with(&menu_item_prefix))
            }),
            &Find::Label("Archive".into()),
        )
        .expect("the row's Archive action")
        .bounds
    });
    flow.cx.simulate_click(archive.center(), Modifiers::none());
    let env_field = format!("\"env\":\"{REMOTE}\"");
    flow.until_sent_with(
        "\"method\":\"sessions.update\"",
        &[
            &env_field,
            &format!("\"projectId\":\"{}\"", work.id),
            &format!("\"sessionId\":\"{raw}\""),
            "\"archived\":true",
        ],
    );
    flow.until("the archived session leaves the rail", |workspace, _| {
        (!shown_ids(workspace).contains(&card)).then_some(())
    });
    assert!(requests(&flow.sent, "projects.add").is_empty());
    let projects = flow.call_on::<ProjectsList>(Some(REMOTE), ProjectsListParams { app: None });
    assert!(
        projects
            .iter()
            .find(|project| project.id == work.id)
            .expect("the work folder stays registered")
            .unlisted
    );
    let listed = Scope {
        env: Some(REMOTE.into()),
    }
    .path(WORK);
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        assert!(!rail_paths(workspace, cx).contains(&listed));
    });
    assert_eq!(flow.cx.pending_prompt(), None);
    assert_eq!(flow.problems(), Vec::<String>::new());
}

#[gpui::test]
fn remote_the_workspace_follows_a_tabbed_remote_sessions_running_turn(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let card = run_remote_turn(&mut flow);
    flow.stop();
    marked(&mut flow, "the rail clears the stopped turn", &card, false);
}

#[gpui::test]
fn remote_a_restart_keeps_the_tab_of_a_remote_session_the_workspace_has_followed(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, server, runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let card = run_remote_turn(&mut flow);
    flow.until(
        "the saved workspace holds the remote tab",
        |workspace, _| {
            let saved = snapshot::parse(workspace.settings.get(snapshot::KEY)?)?;
            saved
                .tabs
                .iter()
                .any(|tab| tab.content_id == card)
                .then_some(())
        },
    );
    flow.cx.update(|window, _| window.remove_window());
    flow.cx.run_until_parked();
    let Flow { data, .. } = flow;
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start_in(cx, runtime.handle().clone(), source, data);
    flow.until("the restart restores the workspace", |workspace, _| {
        (workspace.sessions.is_loaded() && workspace.restore == crate::workspace::Restore::Applied)
            .then_some(())
    });
    flow.workspace.read_with(flow.cx, |workspace, _| {
        assert!(
            workspace
                .decks
                .tabs()
                .iter()
                .any(|tab| tab.content_id == card),
            "{:?}",
            workspace.decks.tabs()
        );
    });
}

const GATEWAY: &str = "machine-gateway";
const UNLISTED: &str = "mock-unlisted";

type Restarted<'a> = (
    Flow<'a>,
    String,
    FaultControl,
    crate::support::MockServer,
    tokio::runtime::Runtime,
);

fn restart_with_a_remote_tab<'a>(
    cx: &'a mut TestAppContext,
    before: impl FnOnce(&FaultControl, &std::path::Path),
) -> Option<Restarted<'a>> {
    let (mut flow, server, runtime) = demo_flow(&mut *cx, "demo")?;
    bridged(&mut flow);
    let work = flow.call_on::<ProjectsOpen>(
        Some(REMOTE),
        ProjectsOpenParams {
            cwd: WORK.into(),
            app: None,
        },
    );
    let params = serde_json::from_value::<SessionCreateParams>(serde_json::json!({
        "projectId": work.id, "harness": "claude", "model": "claude:opus-5-5",
        "runtimeMode": "supervised", "initialMessage": { "text": "Build it remotely" },
    }))
    .expect("create params");
    let raw = flow
        .call_on::<SessionsCreate>(Some(REMOTE), params)
        .session_id;
    let card = remote_id(&raw);
    flow.until("the remote work session lists", |workspace, _| {
        shown_ids(workspace).contains(&card).then_some(())
    });
    flow.open(&card);
    flow.until(
        "the saved workspace holds the remote tab",
        |workspace, _| {
            let saved = snapshot::parse(workspace.settings.get(snapshot::KEY)?)?;
            saved
                .tabs
                .iter()
                .any(|tab| tab.content_id == card && tab.id == saved.active_tab_id)
                .then_some(())
        },
    );
    flow.cx.update(|window, _| window.remove_window());
    flow.cx.run_until_parked();
    let Flow { data, .. } = flow;
    let control = FaultControl::open(runtime.handle(), &server);
    before(&control, data.path());
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start_in(cx, runtime.handle().clone(), source, data);
    flow.until("the restart restores the workspace", |workspace, _| {
        (workspace.sessions.is_restorable()
            && workspace.restore == crate::workspace::Restore::Applied)
            .then_some(())
    });
    let active = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .decks
            .active_session()
            .expect("the restored tab is active")
            .to_owned()
    });
    assert_eq!(
        crate::scope::unscoped(&active).1,
        crate::scope::unscoped(&card).1
    );
    Some((flow, active, control, server, runtime))
}

fn gone(flow: &mut Flow, selector: &'static str) {
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    assert!(flow.cx.debug_bounds(selector).is_none(), "{selector} stays");
}

#[gpui::test]
fn recovers_a_restored_tab_of_another_machines_unlisted_session_once_that_machines_projects_arrive(
    cx: &mut TestAppContext,
) {
    let projects = serde_json::json!({ "topic": "projects", "env": REMOTE });
    let Some((mut flow, card, control, _server, _runtime)) =
        restart_with_a_remote_tab(cx, |control, _| {
            let mut hold = projects.clone();
            hold["action"] = "hold".into();
            control.send(hold);
        })
    else {
        return;
    };
    bridged(&mut flow);
    until_drawn(&mut flow, "session-machine-details-missing");
    flow.workspace.read_with(flow.cx, |workspace, _| {
        assert!(!shown_ids(workspace).contains(&card));
    });
    let mut release = projects;
    release["action"] = "release".into();
    control.send(release);
    flow.until("the recovered tab shows its transcript", |workspace, cx| {
        transcript_has(workspace, cx, "Build it remotely").then_some(())
    });
    gone(&mut flow, "session-machine-details-missing");
    assert_eq!(flow.problems(), Vec::<String>::new());
}

#[gpui::test]
fn a_restored_tab_of_a_machine_this_computer_does_not_list_says_it_is_not_connected_and_opens_connections(
    cx: &mut TestAppContext,
) {
    let listed = format!("\\\"{REMOTE}\\\"");
    let unlisted = format!("\\\"{UNLISTED}\\\"");
    let Some((mut flow, card, _control, _server, _runtime)) =
        restart_with_a_remote_tab(cx, |_, data| {
            let mut settings = DeviceSettings::load(data);
            let saved = settings
                .get(snapshot::KEY)
                .expect("the saved workspace")
                .to_owned();
            assert!(saved.contains(&listed), "{saved}");
            settings
                .set(snapshot::KEY, &saved.replace(&listed, &unlisted))
                .expect("the tab moves to a machine nobody lists");
        })
    else {
        return;
    };
    let (env, _) = crate::scope::unscoped(&card);
    assert_eq!(env.as_deref(), Some(UNLISTED));
    until_drawn(&mut flow, "session-machine-not-connected");
    let root = tempfile::tempdir().expect("a settings root");
    flow.cx
        .update(|_, cx| crate::settings::runtime::init(root.path(), cx));
    click(&mut flow, "session-manage-machines");
    flow.until("Connections opens", |workspace, cx| {
        workspace
            .settings_view
            .as_ref()
            .filter(|view| view.read(cx).page() == "machines")
            .map(|_| ())
    });
}

#[gpui::test]
fn a_restored_remote_tab_says_it_is_connecting_until_the_machine_list_answers(
    cx: &mut TestAppContext,
) {
    let machines = serde_json::json!({ "topic": "machines" });
    let Some((mut flow, _card, control, _server, _runtime)) =
        restart_with_a_remote_tab(cx, |control, _| {
            let mut hold = machines.clone();
            hold["action"] = "hold".into();
            control.send(hold);
        })
    else {
        return;
    };
    until_drawn(&mut flow, "session-machine-connecting");
    gone(&mut flow, "session-machine-not-connected");
    let mut release = machines;
    release["action"] = "release".into();
    control.send(release);
    flow.until(
        "the listed machine's tab shows its transcript",
        |workspace, cx| transcript_has(workspace, cx, "Build it remotely").then_some(()),
    );
    gone(&mut flow, "session-machine-connecting");
}

#[gpui::test]
fn a_restored_tab_of_a_listed_disconnected_machine_shows_its_pane_and_reads_once_it_reconnects(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, card, control, _server, _runtime)) =
        restart_with_a_remote_tab(cx, |control, _| {
            control.call::<MachinesDisconnect>(MachineIdParams { id: GATEWAY.into() });
        })
    else {
        return;
    };
    flow.until("the tab mounts its pane", |workspace, _| {
        workspace.views.contains_key(&card).then_some(())
    });
    gone(&mut flow, "session-machine-not-connected");
    gone(&mut flow, "session-machine-connecting");
    control.call::<MachinesConnect>(MachineIdParams { id: GATEWAY.into() });
    flow.until(
        "the reconnected tab shows its transcript",
        |workspace, cx| transcript_has(workspace, cx, "Build it remotely").then_some(()),
    );
}

#[gpui::test]
fn a_remote_tab_keeps_its_transcript_when_its_machine_disconnects_and_reads_again_after(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, server, runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let control = FaultControl::open(runtime.handle(), &server);
    let card = run_remote_turn(&mut flow);
    flow.stop();
    marked(&mut flow, "the stopped remote turn settles", &card, false);
    control.call::<MachinesDisconnect>(MachineIdParams { id: GATEWAY.into() });
    flow.until(
        "the machine's sessions stay in the rail, dimmed",
        |workspace, _| {
            (shown_ids(workspace).contains(&card) && workspace.machine_unreachable(Some(REMOTE)))
                .then_some(())
        },
    );
    flow.cx.run_until_parked();
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        assert!(transcript_has(workspace, cx, "Run on the other machine"));
    });
    gone(&mut flow, "session-machine-not-connected");
    control.call::<MachinesConnect>(MachineIdParams { id: GATEWAY.into() });
    flow.until("the tab follows its session again", |workspace, cx| {
        let view = workspace.views.get(&card)?.0.read(cx);
        (*view.reading() == crate::session_view::Reading::Loaded).then_some(())
    });
}

#[gpui::test]
fn reopening_a_remote_session_shows_its_remembered_transcript_before_the_machine_answers(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, server, runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let control = FaultControl::open(runtime.handle(), &server);
    let card = run_remote_turn(&mut flow);
    flow.stop();
    marked(&mut flow, "the stopped remote turn settles", &card, false);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.close_session_tabs(&card, window, cx)
    });
    flow.until("the closed remote view is released", |workspace, _| {
        (!workspace.views.contains_key(&card)).then_some(())
    });
    let session = serde_json::json!({ "topic": "session", "env": REMOTE, "action": "hold" });
    control.send(session);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_id(&card, window, cx)
    });
    flow.until(
        "the reopened tab shows what it showed before",
        |workspace, cx| transcript_has(workspace, cx, "Run on the other machine").then_some(()),
    );
}
