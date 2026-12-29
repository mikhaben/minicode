use gpui::{Modifiers, TestAppContext, VisualTestContext};
use minicode_app_client::rules::navigator::SessionSort;

use super::*;
use crate::rail::Sidebar;
use crate::workspace::narrow::tests::{open, open_explorer};

fn focused_name(cx: &mut VisualTestContext) -> Option<String> {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("the reader tree")
        .focused()
        .map(|control| control.name)
}

fn press(cx: &mut VisualTestContext, key: &str) {
    cx.simulate_keystrokes(key);
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse(key).expect("a keystroke"),
    });
    cx.run_until_parked();
}

#[gpui::test]
fn arrows_home_and_end_move_between_the_sidebar_tabs_and_take_focus_along(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = open_explorer(cx);
    cx.simulate_a11y_activation();
    cx.run_until_parked();
    let sessions = cx
        .debug_bounds("tab-sessions")
        .expect("the Sessions tab is drawn");
    cx.simulate_click(sessions.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(focused_name(cx).as_deref(), Some("Sessions"));
    let sidebar =
        |cx: &mut VisualTestContext| workspace.read_with(cx, |workspace, _| workspace.sidebar);
    for (key, tab, name) in [
        ("right", Sidebar::Explorer, "Explorer"),
        ("end", Sidebar::History, "History"),
        ("right", Sidebar::Sessions, "Sessions"),
        ("left", Sidebar::History, "History"),
        ("home", Sidebar::Sessions, "Sessions"),
    ] {
        cx.simulate_keystrokes(key);
        cx.run_until_parked();
        assert_eq!(sidebar(cx), tab, "{key}");
        assert_eq!(focused_name(cx).as_deref(), Some(name), "{key}");
    }
}

#[gpui::test]
fn a_project_group_header_is_a_named_button_that_folds_by_keyboard(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = open_explorer(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Project, cx);
        workspace.create_project_group(
            Some("/work/p"),
            gpui::point(gpui::px(10.), gpui::px(10.)),
            cx,
        );
        workspace.close_rail_menu(cx);
    });
    cx.simulate_a11y_activation();
    cx.run_until_parked();
    let id = workspace.read_with(cx, |workspace, _| workspace.projects.groups[0].id.clone());
    let selector: &'static str = Box::leak(format!("rail-group-{id}").into_boxed_str());
    let header = cx.debug_bounds(selector).expect("the group header");
    cx.simulate_click(header.center(), Modifiers::none());
    cx.run_until_parked();
    let collapsed = |cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, _| workspace.projects.groups[0].collapsed)
    };
    assert!(collapsed(cx), "a click folds the group");
    assert_eq!(
        focused_name(cx).as_deref(),
        Some(format!("{}, 1 project", NEW_GROUP).as_str()),
        "the header is a focused, named button"
    );
    press(cx, "enter");
    assert!(!collapsed(cx), "Enter unfolds it once");
    press(cx, "space");
    assert!(collapsed(cx), "Space folds it once");
}

#[gpui::test]
fn enter_on_a_focused_archive_button_archives_its_session_without_opening_another(
    cx: &mut TestAppContext,
) {
    use crate::settings::flow_tests::{Fixture, until};
    use minicode_ui::locator::{Find, Target};
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::locator::start_locating);
    let root = tempfile::tempdir().expect("isolated window preferences");
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        Workspace::new(
            Some(fixture.machine.clone()),
            crate::device::DeviceSettings::load(root.path()),
            None,
            None,
            false,
            cx,
        )
    });
    until(cx, "session list arrives", |cx| {
        workspace.read(cx).sessions.rows().any(|row| !row.archived)
    });
    cx.simulate_a11y_activation();
    let title = workspace.read_with(cx, |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| {
                !row.archived
                    && row.parent_session_id.is_none()
                    && matches!(
                        row.status,
                        minicode_connection::minicode_protocol::sessions::SessionStatus::Idle
                    )
            })
            .expect("an idle listed session")
            .title
            .clone()
    });
    let archive = minicode_launch::testing::locate(
        cx,
        &Find::Label(format!("Archive {title}")),
        Some(Target::Press),
    )
    .expect("an idle card draws its Archive button");
    let card = gpui::point(
        archive.bounds.left() - gpui::px(80.),
        archive.bounds.center().y,
    );
    cx.simulate_click(card, Modifiers::command());
    cx.run_until_parked();
    let opened = workspace.read_with(cx, |workspace, _| {
        workspace.decks.active_session().map(str::to_owned)
    });
    cx.update(|window, cx| window.focus_next(cx));
    cx.run_until_parked();
    assert_eq!(
        focused_name(cx).as_deref(),
        Some(format!("Archive {title}").as_str())
    );
    press(cx, "enter");
    until(cx, "the archive is sent", |_| {
        fixture
            .calls("sessions.update")
            .iter()
            .any(|call| call["params"]["archived"] == true)
    });
    assert_eq!(
        workspace.read_with(cx, |workspace, _| workspace
            .decks
            .active_session()
            .map(str::to_owned)),
        opened,
        "Enter on Archive does not open a session"
    );
}

#[gpui::test]
fn escape_a_press_off_the_cards_and_leaving_sessions_clear_the_selection(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = open_explorer(cx);
    let command = Modifiers {
        platform: true,
        ..Modifiers::default()
    };
    let pick_both = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| {
                workspace.select_card("Plan the trip", command, window, cx);
                workspace.select_card("Weekly sync", command, window, cx);
            })
        });
        cx.run_until_parked();
        assert_eq!(
            workspace.read_with(cx, |workspace, _| workspace.picks.selected.len()),
            2
        );
    };
    let picked = |cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, _| workspace.picks.selected.len())
    };
    workspace.update_in(cx, |workspace, window, cx| {
        window.focus(&workspace.focus, cx)
    });
    pick_both(cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(picked(cx), 0, "Escape clears the selection");
    pick_both(cx);
    let viewport = cx.update(|window, _| window.viewport_size());
    cx.simulate_click(
        gpui::point(viewport.width - gpui::px(40.), viewport.height / 2.),
        Modifiers::none(),
    );
    cx.run_until_parked();
    assert_eq!(picked(cx), 0, "a press off the cards clears the selection");
    pick_both(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.toggle_narrow_menu(crate::workspace::narrow::NarrowMenu::Filter, cx)
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.show_sidebar(Sidebar::Explorer, window, cx)
    });
    cx.run_until_parked();
    workspace.read_with(cx, |workspace, _| {
        assert!(
            workspace.picks.selected.is_empty(),
            "leaving Sessions drops the selection"
        );
        assert!(workspace.narrow.menu.is_none(), "and its filter menu");
    });
}

#[gpui::test]
fn the_collapsed_rail_leaves_out_notes_while_notes_are_off(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = open(cx);
    cx.simulate_a11y_activation();
    workspace.update(cx, |workspace, cx| workspace.toggle_project_rail(cx));
    let buttons = |cx: &mut VisualTestContext| {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        cx.update(|window, _| minicode_ui::a11y::Tree::read(window))
            .expect("the reader tree")
            .controls()
            .into_iter()
            .filter(|control| control.role == "Button")
            .map(|control| control.name)
            .collect::<Vec<_>>()
    };
    assert!(buttons(cx).iter().any(|name| name == "Notes"));
    cx.update(|_, cx| {
        cx.set_global(crate::settings::remaining::local::Local {
            notes: false,
            sounds: true,
            suppress_async_ask_notices: false,
            quick_composer: true,
            diff_viewer: String::new(),
            follow_up: String::new(),
            undo_send: true,
            reveal_unsupported_files: false,
        })
    });
    assert!(
        !buttons(cx).iter().any(|name| name == "Notes"),
        "Notes is off, as the expanded rail already hides it"
    );
}

#[gpui::test]
fn explorer_and_changes_say_no_project_folder_outside_a_project(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = open_explorer(cx);
    for tab in [Sidebar::Explorer, Sidebar::Changes] {
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.show_sidebar(tab, window, cx)
        });
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds(crate::rail::NO_PROJECT_FOLDER).is_some(),
            "{tab:?} with no project open"
        );
    }
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.show_sidebar(Sidebar::Sessions, window, cx)
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(cx.debug_bounds(crate::rail::NO_PROJECT_FOLDER).is_none());
}

#[gpui::test]
fn the_group_menu_colour_swatches_are_named_buttons(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = open(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Project, cx);
        workspace.create_project_group(
            Some("/work/p"),
            gpui::point(gpui::px(10.), gpui::px(10.)),
            cx,
        );
    });
    cx.simulate_a11y_activation();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let names = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("the reader tree")
        .controls()
        .into_iter()
        .filter(|control| control.role == "Button")
        .map(|control| control.name)
        .collect::<Vec<_>>();
    for name in ["Color 1", "Color 4", "Custom color"] {
        assert!(names.iter().any(|seen| seen == name), "{name} in {names:?}");
    }
}

#[gpui::test]
fn picking_a_mascot_in_the_group_menu_saves_it_on_the_group(cx: &mut TestAppContext) {
    let (workspace, cx, data) = open(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Project, cx);
        workspace.create_project_group(
            Some("/work/p"),
            gpui::point(gpui::px(10.), gpui::px(10.)),
            cx,
        );
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let name = minicode_app_client::rules::appearance::PROJECT_MASCOTS[3].name;
    let selector: &'static str = Box::leak(format!("group-mascot-{name}").into_boxed_str());
    let mascot = cx
        .debug_bounds(selector)
        .expect("the group menu offers the mascots");
    cx.simulate_click(mascot.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        ProjectRail::load(&DeviceSettings::load(data.path())).groups[0]
            .mascot
            .as_deref(),
        Some(name)
    );
}

#[gpui::test]
fn hiding_or_scrolling_a_rail_closes_the_menus_it_opened(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.set_global(minicode_files::desktop_os::DesktopOs {
            copy_file: std::sync::Arc::new(|_| Ok(())),
            list_editors: std::sync::Arc::new(Vec::new),
            open_editor: std::sync::Arc::new(|_, _| Ok(())),
        })
    });
    let (workspace, cx, _data) = open(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Project, cx)
    });
    cx.run_until_parked();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_project_menu(
            "/work/p",
            gpui::point(gpui::px(10.), gpui::px(10.)),
            window,
            cx,
        )
    });
    workspace.update(cx, |workspace, cx| workspace.toggle_project_rail(cx));
    assert!(
        workspace.read_with(cx, |workspace, _| workspace.projects_ui.menu.is_none()),
        "collapsing the rail closes its project menu"
    );
    workspace.update(cx, |workspace, cx| {
        workspace.toggle_project_rail(cx);
        workspace.open_session_menu("Weekly sync", gpui::point(gpui::px(10.), gpui::px(10.)), cx);
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let list = cx
        .debug_bounds("rail-session-list")
        .expect("the session list is drawn");
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: list.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-20.))),
        ..Default::default()
    });
    cx.run_until_parked();
    assert!(
        workspace.read_with(cx, |workspace, _| workspace.picks.menu.is_none()),
        "scrolling the sessions closes the session menu"
    );
}

#[gpui::test]
fn a_two_finger_tap_on_an_explorer_project_keeps_its_menu_until_the_list_really_scrolls(
    cx: &mut TestAppContext,
) {
    super::round2_tests::desktop(cx);
    let (workspace, cx, _data) = open_explorer(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Project, cx)
    });
    cx.run_until_parked();
    let row = cx
        .debug_bounds("rail-project-/work/p")
        .expect("project row")
        .center();
    cx.simulate_mouse_down(row, gpui::MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
    let scroll = |cx: &mut VisualTestContext, y: f32| {
        cx.simulate_event(gpui::ScrollWheelEvent {
            position: row,
            delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(y))),
            ..Default::default()
        });
        cx.run_until_parked();
    };
    scroll(cx, 0.);
    assert!(workspace.read_with(cx, |workspace, _| workspace.projects_ui.menu.is_some()));
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: gpui::point(row.x - gpui::px(20.), row.y),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-20.))),
        ..Default::default()
    });
    cx.run_until_parked();
    assert!(workspace.read_with(cx, |workspace, _| workspace.projects_ui.menu.is_none()));
}

#[gpui::test]
fn an_empty_chosen_project_says_so_when_grouped_by_project(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = open_explorer(cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.set_session_sort(SessionSort::Project, cx);
        workspace.navigate_project(Some("/work/p"), window, cx);
    });
    cx.run_until_parked();
    assert_eq!(
        workspace.read_with(cx, |workspace, cx| workspace.empty_message(cx)),
        Some("No sessions in this project")
    );
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.navigate_project(None, window, cx)
    });
    assert_eq!(
        workspace.read_with(cx, |workspace, cx| workspace.empty_message(cx)),
        None
    );
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Priority, cx)
    });
    assert_eq!(
        workspace.read_with(cx, |workspace, cx| workspace.empty_message(cx)),
        None,
        "the priority view names only a chosen bucket"
    );
}

#[gpui::test]
fn the_collapsed_rail_offers_a_pending_backend_update_that_opens_connections(
    cx: &mut TestAppContext,
) {
    use minicode_connection::minicode_peer_store::{DeviceKey, MemorySecrets, PeerStore};
    use minicode_connection::peers::{PeerIdentity, PeerPorts};

    cx.executor().allow_parking();
    cx.update(minicode_ui::locator::start_locating);
    let (workspace, cx, data) = open(cx);
    cx.update(|_, cx| crate::settings::runtime::init(data.path(), cx));
    cx.simulate_a11y_activation();
    let runtime = minicode_connection::runtime().expect("connection runtime");
    let service = minicode_connection::fake_service::FakeService::default();
    let local = minicode_connection::local::LocalHost::new(
        service.ports(data.path(), true, true),
        minicode_connection::local::LocalPolicy::InstallOnConnect,
        runtime.handle().clone(),
    );
    let peers = PeerPorts {
        store: PeerStore::new(
            data.path().join("peers.json"),
            Box::new(MemorySecrets::default()),
        ),
        key: DeviceKey::new(data.path().join("device-key")),
        app: "minicode",
    };
    let machines = cx.new(|_| {
        minicode_connection::machines::Machines::new(
            runtime.handle().clone(),
            crate::app::client_options(),
        )
    });
    cx.update(|_, cx| {
        crate::machine_services::start(
            &machines,
            local,
            peers,
            PeerIdentity {
                name: "Synthetic Minicode".into(),
                icon: None,
                updated_at: 0,
            },
            runtime.handle().clone(),
            cx,
        )
    });
    workspace.update(cx, |workspace, cx| workspace.toggle_project_rail(cx));
    let controller = cx.read(|cx| {
        cx.global::<crate::machine_services::MachineServices>()
            .local
            .clone()
    });
    crate::settings::flow_tests::until(cx, "the first inspect lands", |cx| {
        controller.read(cx).info.is_some()
    });
    controller.update(cx, |controller, cx| {
        controller.info = Some(
            serde_json::from_value(serde_json::json!({
                "namespace": "prod", "state": "running", "installed": true, "stopRequested": false,
                "installedBuild": { "buildId": "installed", "version": "0.1.0", "protocol": 1 },
                "runningWork": 0,
                "candidate": {
                    "build": { "buildId": "bundled", "version": "0.2.0", "protocol": 1 },
                    "order": "newer", "protocolDiffers": false
                }
            }))
            .expect("a newer bundled build"),
        );
        cx.notify();
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let named = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("the reader tree")
        .controls()
        .into_iter()
        .filter(|control| control.role == "Button")
        .map(|control| control.name)
        .collect::<Vec<_>>();
    assert!(
        named
            .iter()
            .any(|name| name == "Update ready, restart backend to update"),
        "{named:?}: the collapsed rail names the pending update as React does"
    );
    let find = |cx: &mut VisualTestContext, id: &str| {
        minicode_launch::testing::locate(
            cx,
            &minicode_ui::locator::Find::Id(id.to_owned()),
            Some(minicode_ui::locator::Target::Press),
        )
        .map(|found| found.bounds)
    };
    let update =
        find(cx, "compact-backend-update").expect("the update action in the collapsed footer");
    let settings = find(cx, "compact-settings").expect("the Settings action");
    assert!(
        update.bottom() <= settings.top(),
        "the update sits above Settings"
    );
    let controls = |cx: &mut VisualTestContext| {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        cx.update(|window, _| minicode_ui::a11y::Tree::read(window))
            .expect("the reader tree")
            .controls()
            .into_iter()
            .map(|control| (control.role, control.name))
            .collect::<Vec<_>>()
    };
    let has = |controls: &[(String, String)], role: &str, name: &str| {
        controls.iter().any(|(r, n)| r == role && n == name)
    };
    controller.update(cx, |controller, cx| {
        let info = controller.info.as_mut().expect("the newer build");
        info.last_install = Some(
            serde_json::from_value(serde_json::json!({
                "buildId": "bundled", "at": 1, "outcome": "failed",
                "reason": "update_refused", "message": "schema_drift"
            }))
            .expect("a refused install"),
        );
        cx.notify();
    });
    let failed = controls(cx);
    assert!(
        has(
            &failed,
            "Button",
            "Update failed, open settings for details"
        ) && has(&failed, "Image", "Update failed"),
        "{failed:?}: a refused update keeps its button and marks it failed"
    );
    controller.update(cx, |controller, cx| {
        controller.busy = Some(minicode_connection::local::LocalBusy::Updating);
        cx.notify();
    });
    let updating = controls(cx);
    assert!(
        has(
            &updating,
            "Button",
            "Updating backend, restarting with the new build"
        ) && !has(&updating, "Image", "Update failed"),
        "{updating:?}: an update in progress names itself without the failure mark"
    );
    let update = find(cx, "compact-backend-update").expect("the update action while it updates");
    cx.simulate_click(update.center(), Modifiers::default());
    cx.run_until_parked();
    workspace.read_with(cx, |workspace, cx| {
        let page = workspace
            .settings_view
            .as_ref()
            .map(|view| view.read(cx).page().to_owned());
        assert_eq!(page.as_deref(), Some("machines"))
    });
}

#[gpui::test]
fn changing_what_the_session_list_shows_scrolls_it_back_to_the_top(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = open(cx);
    cx.run_until_parked();
    let top = |workspace: &Workspace| workspace.rail.state().logical_scroll_top().item_ix;
    workspace.update(cx, |workspace, cx| {
        let last = workspace.rail.rows().len() - 1;
        workspace.rail.state().scroll_to(gpui::ListOffset {
            item_ix: last,
            offset_in_item: gpui::px(0.),
        });
        assert_eq!(top(workspace), last);
        let filters = minicode_app_client::rules::session_filters::SessionSidebarFilters {
            hidden_harnesses: vec![minicode_connection::minicode_protocol::HarnessId::new(
                "codex",
            )],
            ..workspace.narrow.filters.clone()
        };
        let before = workspace.rail.rows().len();
        workspace.set_session_filters(filters, cx);
        assert_eq!(
            workspace.rail.rows().len(),
            before,
            "no codex session was listed"
        );
        assert_eq!(
            top(workspace),
            0,
            "a new list starts at its top, as React resets sessionListKey's scroll"
        );
    });
}
