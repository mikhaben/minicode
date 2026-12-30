use gpui::Modifiers;
use minicode_app_client::rules::paths::path_key;
use minicode_ui::locator::{Find, find, located, start_locating};

use super::journeys::{SAVED, project_of, restored, shown_ids, transcript_has, until_drawn};
use super::*;
use crate::device::DeviceSettings;
use crate::rail::Sidebar;
use crate::workspace::layout::{PROJECT_RAIL_OPEN, SESSION_SIDEBAR_OPEN};
use crate::workspace::narrow::SESSION_SORT;

fn press(flow: &mut Flow, id: &str) {
    flow.cx.update(|_, cx| start_locating(cx));
    let started = Instant::now();
    let bounds = loop {
        flow.cx.run_until_parked();
        minicode_launch::testing::render_frame(flow.cx);
        if let Some(found) = flow
            .cx
            .read(|cx| find(located(cx), &Find::Id(id.into()), None).map(|found| found.bounds))
        {
            break found;
        }
        assert!(
            started.elapsed() < WAIT,
            "{id} is not located within {WAIT:?}"
        );
        std::thread::sleep(POLL);
    };
    flow.cx.simulate_click(bounds.center(), Modifiers::none());
    flow.cx.run_until_parked();
}

fn pick(flow: &mut Flow, path: Option<&str>) {
    match path {
        Some(path) => press(flow, &format!("project-{path}")),
        None => press(flow, "rail-all-projects"),
    }
}

fn sidebar(workspace: &Workspace) -> Sidebar {
    workspace.sidebar
}

#[gpui::test]
fn leaves_inbox_for_the_sessions_tab_filtered_to_a_picked_project_from_the_expanded_rail(
    cx: &mut TestAppContext,
) {
    crate::workspace::narrow::tests::explorer_layout(cx);
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let data = tempfile::tempdir().expect("a temporary data root");
    let mut settings = DeviceSettings::load(data.path());
    for (key, value) in [
        (PROJECT_RAIL_OPEN, "1"),
        (SESSION_SIDEBAR_OPEN, "0"),
        (SESSION_SORT, "project"),
    ] {
        settings.set(key, value).expect("a layout preference");
    }
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start_in(cx, runtime.handle().clone(), source, data);
    restored(&mut flow);
    let (_, saved_cwd) = flow
        .workspace
        .read_with(flow.cx, |workspace, _| project_of(workspace, SAVED));
    let other = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .sessions
            .projects()
            .iter()
            .find(|project| project.env.is_none() && path_key(&project.cwd) != path_key(&saved_cwd))
            .map(|project| project.cwd.clone())
            .expect("another local project")
    });
    let only_saved = |workspace: &Workspace| {
        workspace.decks.tabs().len() == 1 && workspace.decks.active_session() == Some(SAVED)
    };
    flow.workspace
        .read_with(flow.cx, |workspace, _| assert!(only_saved(workspace)));

    press(&mut flow, "rail-inbox");
    flow.until("Inbox opens", |workspace, _| workspace.inbox().map(|_| ()));
    pick(&mut flow, Some(&other));
    flow.until(
        "the picked project's sessions show in Sessions",
        |workspace, _| {
            let cards = shown_ids(workspace);
            (workspace.inbox().is_none()
                && sidebar(workspace) == Sidebar::Sessions
                && cards.iter().any(|card| card == "session-4")
                && !cards.iter().any(|card| card == "session-3"))
            .then_some(())
        },
    );
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        assert!(only_saved(workspace), "{:?}", workspace.decks.tabs());
        assert!(transcript_has(workspace, cx, "Review minicode change 6"));
        assert_eq!(
            workspace
                .tree_root(cx)
                .map(|root| path_key(&root).to_owned()),
            Some(path_key(&saved_cwd).to_owned()),
            "the open conversation's project stays"
        );
    });

    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.show_sidebar(Sidebar::Explorer, window, cx)
    });
    let file = format!("{saved_cwd}/src/main.ts");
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
    flow.until("the explorer file opens in a tab", |workspace, _| {
        (workspace.decks.active_file()?.path == file).then_some(())
    });
    until_drawn(&mut flow, "title-tabs-tab-0");
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.show_sidebar(Sidebar::Changes, window, cx)
    });
    flow.until("Changes shows", |workspace, _| {
        (sidebar(workspace) == Sidebar::Changes).then_some(())
    });

    pick(&mut flow, None);
    flow.until(
        "All projects shows every project in Sessions",
        |workspace, _| {
            let cards = shown_ids(workspace);
            (sidebar(workspace) == Sidebar::Sessions
                && cards.iter().any(|card| card == "session-3")
                && cards.iter().any(|card| card == "session-4"))
            .then_some(())
        },
    );
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.select_card("session-3", Modifiers::none(), window, cx)
    });
    flow.until("session-3 opens", |workspace, cx| {
        transcript_has(workspace, cx, "Review minicode change 3").then_some(())
    });
    flow.workspace.read_with(flow.cx, |workspace, _| {
        assert!(
            workspace.decks.tabs().iter().any(|tab| tab
                .editor_panes
                .iter()
                .any(|pane| pane.files.iter().any(|open| open.path == file))),
            "main.ts stays open"
        );
    });
}
