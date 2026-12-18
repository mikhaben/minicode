use minicode_ui::locator::{Find, find_in, located, start_locating};

use super::journeys::{SAVED, demo_flow};
use super::*;
use crate::workspace::menu_bar::BarMenu;

fn open_row(workspace: &Workspace, cx: &App) -> Option<String> {
    workspace
        .open
        .as_ref()
        .map(|view| view.read(cx).row_id().to_owned())
}

fn shows_saved(workspace: &Workspace, cx: &App) -> bool {
    workspace.deck_shown()
        && workspace.settings_view.is_none()
        && open_row(workspace, cx).as_deref() == Some(SAVED)
        && live_value(workspace, cx).is_some()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    Inbox,
    Notes,
    Automations,
    Settings,
}

const VIEWS: [View; 4] = [View::Inbox, View::Notes, View::Automations, View::Settings];

fn drawn(workspace: &Workspace) -> Option<View> {
    if workspace.settings_view.is_some() {
        Some(View::Settings)
    } else if workspace.inbox.is_some() {
        Some(View::Inbox)
    } else if workspace.automations.is_some() {
        Some(View::Automations)
    } else if workspace.notes.open {
        Some(View::Notes)
    } else {
        None
    }
}

fn enter(flow: &mut Flow, view: View) {
    flow.workspace
        .update_in(flow.cx, |workspace, window, cx| match view {
            View::Inbox => workspace.open_inbox(window, cx),
            View::Notes => workspace.open_notes(window, cx),
            View::Automations => workspace.open_automations(None, window, cx),
            View::Settings => workspace.open_settings(window, cx),
        });
    flow.until(
        &format!("{view:?} is the one page drawn"),
        |workspace, _| (drawn(workspace) == Some(view)).then_some(()),
    );
}

fn leave(flow: &mut Flow, view: View) {
    flow.workspace
        .update_in(flow.cx, |workspace, window, cx| match view {
            View::Inbox => workspace.close_inbox(cx),
            View::Notes => {
                let notes = workspace.notes.view.clone().expect("the notes page");
                notes.update(cx, |_, cx| cx.emit(crate::notes::Event::Close));
            }
            View::Automations => {
                workspace.leave_automations();
                cx.notify();
            }
            View::Settings => {
                let settings = workspace.settings_view.clone().expect("the settings page");
                settings.update(cx, |_, cx| cx.emit(crate::settings::view::Dismiss));
                let _ = window;
            }
        });
    flow.cx.run_until_parked();
}

#[gpui::test]
fn inbox_notes_and_automations_replace_the_session_navigator_without_changing_its_preference(
    cx: &mut TestAppContext,
) {
    crate::workspace::narrow::tests::explorer_layout(cx);
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.open(SAVED);
    super::journeys::until_drawn(&mut flow, "column-sash");
    for view in [View::Inbox, View::Notes, View::Automations] {
        enter(&mut flow, view);
        minicode_launch::testing::render_frame(flow.cx);
        assert!(
            flow.cx.debug_bounds("column-sash").is_none(),
            "{view:?} replaces the navigator rather than squeezing beside it"
        );
        assert!(
            flow.workspace
                .read_with(flow.cx, |workspace, _| workspace.layout.sessions_open)
        );
        leave(&mut flow, view);
        super::journeys::until_drawn(&mut flow, "column-sash");
    }
}

#[gpui::test]
fn the_automations_navigation_target_is_distinct_from_its_page_surface(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.open(SAVED);
    flow.cx.update(|_, cx| start_locating(cx));
    enter(&mut flow, View::Automations);
    minicode_launch::testing::render_frame(flow.cx);
    flow.cx.read(|cx| {
        let rows = located(cx);
        let target = minicode_ui::locator::find(rows, &Find::Label("Automations".into()), None)
            .expect("one Automations navigation button, not a duplicate page label");
        assert_eq!(target.target, minicode_ui::locator::Target::Press);
        assert!(minicode_ui::locator::find(rows, &Find::Id("automations".into()), None).is_some());
    });
}

#[gpui::test]
fn inbox_and_automation_cards_expose_the_real_selection_targets(cx: &mut TestAppContext) {
    use minicode_ui::locator::{self, Target};

    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.open(SAVED);
    flow.cx.update(|_, cx| start_locating(cx));
    enter(&mut flow, View::Inbox);
    let inbox = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace.inbox().expect("Inbox").clone()
    });
    flow.until("the issue is listed", |_, cx| {
        inbox
            .read(cx)
            .visible(cx)
            .into_iter()
            .find(|item| item.number == 43)
    });
    let target = minicode_launch::testing::locate(
        flow.cx,
        &Find::Label("Open issue #43:".into()),
        Some(Target::Press),
    )
    .expect("the issue card is a drawn press target");
    flow.cx
        .update(|window, cx| locator::press(&target, window, cx));
    flow.until("the real issue selection changed", |_, cx| {
        let inbox = inbox.read(cx);
        (inbox.selected(&inbox.visible(cx))?.number == 43).then_some(())
    });
    enter(&mut flow, View::Automations);
    let automation = flow.until("the automation is listed", |workspace, cx| {
        let view = workspace.automations_view()?;
        view.read(cx).rows()?.first()?;
        Some(view)
    });
    let target = minicode_launch::testing::locate(
        flow.cx,
        &Find::Id("automation-daily-review".into()),
        Some(Target::Press),
    )
    .expect("the automation card is a drawn press target");
    flow.cx
        .update(|window, cx| locator::press(&target, window, cx));
    assert_eq!(
        automation
            .read_with(flow.cx, |view, _| view.selected_id().map(str::to_owned))
            .as_deref(),
        Some("daily-review")
    );
}

#[gpui::test]
fn switches_from_each_view_to_each_other_view_with_only_one_page_visible(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let data = tempfile::tempdir().expect("a settings root");
    flow.cx
        .update(|_, cx| crate::settings::runtime::init(data.path(), cx));
    flow.open(SAVED);
    for start in VIEWS {
        for destination in VIEWS.into_iter().filter(|view| *view != start) {
            enter(&mut flow, start);
            enter(&mut flow, destination);
            flow.workspace.read_with(flow.cx, |workspace, _| {
                assert!(
                    !workspace.deck_shown() || workspace.settings_view.is_some(),
                    "{start:?} → {destination:?}: the deck stays hidden"
                );
            });
            leave(&mut flow, destination);
            if destination == View::Settings {
                flow.until(
                    &format!("{start:?} returns after Settings"),
                    |workspace, _| (drawn(workspace) == Some(start)).then_some(()),
                );
                leave(&mut flow, start);
            }
            flow.until(
                &format!("{start:?} → {destination:?} returns to the conversation"),
                |workspace, cx| {
                    (drawn(workspace).is_none() && shows_saved(workspace, cx)).then_some(())
                },
            );
        }
    }
}

#[gpui::test]
fn closing_the_focused_session_pane_keeps_a_usable_deck(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.open(SAVED);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.invoke(
            &crate::shortcuts::Invoke {
                command: "Tab: Close".into(),
            },
            window,
            cx,
        )
    });
    flow.until("the deck offers a fresh conversation", |workspace, _| {
        (workspace.open.is_none() && workspace.new_session_draft().is_some()).then_some(())
    });
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    assert!(
        flow.cx.debug_bounds("new-session").is_some(),
        "the empty conversation draws in the deck"
    );
    let composer = flow.workspace.read_with(flow.cx, |workspace, cx| {
        assert!(workspace.deck_shown());
        assert_eq!(workspace.problems, Vec::<String>::new());
        let draft = workspace.new_session_draft().expect("a draft");
        draft.read(cx).composer().clone()
    });
    flow.cx.update(|window, cx| {
        assert!(
            gpui::Focusable::focus_handle(composer.read(cx), cx).is_focused(window),
            "the fresh conversation's composer takes the keys"
        )
    });
}

#[gpui::test]
fn opens_and_hides_the_project_terminal_dock_without_closing_the_deck(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.open(SAVED);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_terminal(None, window, cx)
    });
    flow.until("the project terminal dock shows", |workspace, cx| {
        workspace.terminals().read(cx).shown().map(|_| ())
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.toggle_terminals(window, cx)
    });
    flow.until("the dock hides", |workspace, cx| {
        workspace
            .terminals()
            .read(cx)
            .shown()
            .is_none()
            .then_some(())
    });
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        let terminals = workspace.terminals().read(cx);
        let dock = terminals
            .dock()
            .expect("the hidden dock keeps its terminals");
        assert!(!dock.pane.files.is_empty());
        assert!(terminals.pane(&dock.pane.active_file_id).is_some());
        assert_eq!(open_row(workspace, cx).as_deref(), Some(SAVED));
    });
}

fn dock_tabs(workspace: &Workspace, cx: &App) -> usize {
    workspace
        .terminals()
        .read(cx)
        .dock()
        .map_or(0, |dock| dock.pane.files.len())
}

fn press_bar_item(flow: &mut Flow, label: &str) {
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.menu_bar.enabled = true;
        workspace.menu_bar.open = true;
        workspace.menu_bar.active = Some(BarMenu::Terminal);
        cx.notify();
    });
    flow.cx.update(|window, cx| {
        start_locating(cx);
        window.refresh();
    });
    flow.cx.run_until_parked();
    minicode_launch::testing::render_frame(flow.cx);
    let bounds = flow.cx.read(|cx| {
        find_in(
            located(cx).iter().filter(|row| {
                row.id
                    .as_ref()
                    .is_some_and(|id| id.starts_with("menu-bar-menu-item-"))
            }),
            &Find::Label(label.to_owned()),
        )
        .unwrap_or_else(|| panic!("{label} in the Terminal menu"))
        .bounds
    });
    flow.cx
        .simulate_click(bounds.center(), gpui::Modifiers::none());
    flow.cx.run_until_parked();
}

#[gpui::test]
fn offers_no_new_terminal_while_the_projects_machine_is_disconnected_and_again_once_back(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let upstream = loopback_port(&server.url).expect("mock port");
    let proxy = runtime.block_on(Proxy::start(upstream));
    let source = Arc::new(ConnectInfo {
        url: proxy.url(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.open(SAVED);
    let before = flow.workspace.read_with(flow.cx, dock_tabs);
    let closed = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
    proxy.point_at(closed.local_addr().expect("its port").port());
    drop(closed);
    runtime.block_on(proxy.sever());
    flow.until("the machine is disconnected", |workspace, _| {
        (!workspace.link_open()).then_some(())
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.invoke(
            &crate::shortcuts::Invoke {
                command: "Terminal: New".into(),
            },
            window,
            cx,
        )
    });
    press_bar_item(&mut flow, "New Terminal");
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        assert_eq!(
            dock_tabs(workspace, cx),
            before,
            "no terminal while offline"
        );
    });
    proxy.point_at(upstream);
    flow.until("the machine is back", |workspace, _| {
        workspace.link_open().then_some(())
    });
    press_bar_item(&mut flow, "New Terminal");
    flow.until("a new terminal opens", |workspace, cx| {
        (dock_tabs(workspace, cx) == before + 1).then_some(())
    });
}

#[gpui::test]
fn adding_a_note_from_an_unlisted_project_starts_its_chat_in_that_project(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    const SOURCE: &str = "/Users/demo/code/unlisted-notes-source";
    assert!(flow.workspace.read_with(flow.cx, |workspace, _| {
        !workspace
            .sessions
            .projects()
            .iter()
            .any(|project| project.cwd == SOURCE)
    }));
    enter(&mut flow, View::Notes);
    let note: minicode_connection::minicode_protocol::context::Note =
        serde_json::from_value(serde_json::json!({
            "id": "unlisted", "slug": "unlisted", "title": "Unlisted", "body": "",
            "createdAt": 1, "updatedAt": 1, "sourceCwd": SOURCE
        }))
        .expect("a synthetic note");
    flow.workspace.update(flow.cx, |workspace, cx| {
        let notes = workspace.notes.view.clone().expect("the notes page");
        notes.update(cx, |_, cx| {
            cx.emit(crate::notes::Event::AddToChat(Box::new(note)))
        });
    });
    flow.until(
        "the note's chat drafts in its own project",
        |workspace, cx| {
            workspace
                .new_session_draft()
                .filter(|draft| draft.read(cx).cwd() == SOURCE)
                .map(|_| ())
        },
    );
}

fn page_survives_startup_restore(cx: &mut TestAppContext, page: View) {
    use minicode_connection::minicode_protocol::backend::ClientDocumentGet;
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let faults = crate::support::mock_fault::FaultControl::open(runtime.handle(), &server);
    faults.send(serde_json::json!({
        "action": "hold", "method": ClientDocumentGet::NAME,
        "match": { "key": crate::restore::WORKSPACE_DOCUMENT_KEY }
    }));
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.until(
        "the machine connects before startup restoration",
        |workspace, _| {
            (workspace.link_open()
                && workspace.sessions.projects_listed()
                && matches!(workspace.restore, super::super::super::Restore::Waiting))
            .then_some(())
        },
    );
    enter(&mut flow, page);
    faults.send(serde_json::json!({
        "action": "release", "method": ClientDocumentGet::NAME,
        "match": { "key": crate::restore::WORKSPACE_DOCUMENT_KEY }
    }));
    flow.until(
        "startup data arrives while the page is open",
        |workspace, _| {
            (workspace.sessions.is_restorable()
                && !matches!(workspace.restore, super::super::super::Restore::Waiting))
            .then_some(())
        },
    );
    assert_eq!(
        flow.workspace
            .read_with(flow.cx, |workspace, _| drawn(workspace)),
        Some(page),
        "startup restoration must not replace the user's chosen page"
    );
    leave(&mut flow, page);
    flow.until(
        "closing the page applies startup restoration",
        |workspace, _| {
            (workspace.restore == super::super::super::Restore::Applied
                && workspace.deck_shown()
                && (workspace.open.is_some() || workspace.new_session_draft().is_some()))
            .then_some(())
        },
    );
}

#[gpui::test]
fn startup_restore_keeps_notes_open_until_the_user_closes_them(cx: &mut TestAppContext) {
    page_survives_startup_restore(cx, View::Notes);
}

#[gpui::test]
fn startup_restore_keeps_inbox_open_until_the_user_closes_it(cx: &mut TestAppContext) {
    page_survives_startup_restore(cx, View::Inbox);
}

#[gpui::test]
fn startup_restore_keeps_automations_open_until_the_user_closes_them(cx: &mut TestAppContext) {
    page_survives_startup_restore(cx, View::Automations);
}
