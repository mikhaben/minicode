use super::*;
use crate::sessions::{ProjectLook, ProjectRef};
use crate::workspace::narrow::tests::{listed, open, open_explorer};
use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};
use minicode_app_client::rules::navigator::SessionSort;

fn row_bounds(id: &str, cx: &mut gpui::VisualTestContext) -> gpui::Bounds<gpui::Pixels> {
    cx.update(|window, cx| {
        let frame = minicode_ui::locator::fresh_frame(window, cx);
        minicode_ui::locator::find(&frame, &minicode_ui::locator::Find::Id(id.into()), None)
            .unwrap_or_else(|| panic!("{id} is drawn"))
            .bounds
    })
}

fn row_has_fill(
    bounds: gpui::Bounds<gpui::Pixels>,
    fill: gpui::Hsla,
    cx: &mut gpui::VisualTestContext,
) -> bool {
    cx.update(|window, _| {
        let scale = window.scale_factor();
        window.painted_quads().iter().any(|quad| {
            let origin = point(
                px(quad.bounds.origin.x.0 / scale),
                px(quad.bounds.origin.y.0 / scale),
            );
            origin == bounds.origin + point(px(0.), minicode_ui::row_fill::ROW_FILL_INSET)
                && quad.background.as_solid() == Some(fill)
        })
    })
}

#[gpui::test]
fn all_projects_row_paints_reacts_hover_when_a_project_is_selected(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = open_explorer(cx);
    workspace.update_in(cx, |workspace, window, cx| {
        window.activate_window();
        minicode_ui::locator::start_locating(cx);
        workspace.set_session_sort(SessionSort::Project, cx);
        workspace.navigate_project(Some("/work/p"), window, cx);
    });
    cx.run_until_parked();
    let theme = cx.read(|cx| *minicode_ui::theme(cx));
    let bounds = row_bounds("rail-all-projects", cx);
    assert!(!row_has_fill(bounds, theme.fill_subtle, cx));
    cx.simulate_event(gpui::MouseMoveEvent {
        position: bounds.center(),
        ..Default::default()
    });
    cx.run_until_parked();
    assert!(row_has_fill(bounds, theme.fill_subtle, cx));
}

#[gpui::test]
fn the_session_list_leaves_six_points_before_its_first_project_group(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = open(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Project, cx)
    });
    cx.run_until_parked();
    let header = cx
        .debug_bounds("rail-sessions-header")
        .expect("the Projects header");
    let first = cx
        .debug_bounds("rail-header-project:/work/p")
        .expect("first group");
    assert_eq!(first.top() - header.bottom(), px(6.));
}

#[gpui::test]
fn session_filter_rows_paint_reacts_hover_without_replacing_selection(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = open_explorer(cx);
    cx.update(|window, cx| {
        window.activate_window();
        minicode_ui::locator::start_locating(cx);
    });
    cx.run_until_parked();
    let theme = cx.read(|cx| *minicode_ui::theme(cx));
    for id in ["bucket-Needs you", "bucket-Working", "bucket-Idle"] {
        let bounds = row_bounds(id, cx);
        assert!(!row_has_fill(bounds, theme.fill_subtle, cx), "{id} rests");
        cx.simulate_event(gpui::MouseMoveEvent {
            position: bounds.center(),
            ..Default::default()
        });
        cx.run_until_parked();
        assert!(row_has_fill(bounds, theme.fill_subtle, cx), "{id} hovers");
        cx.simulate_event(gpui::MouseMoveEvent {
            position: point(px(900.), px(500.)),
            ..Default::default()
        });
        cx.run_until_parked();
    }
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.pick_bucket(
            minicode_app_client::rules::navigator::NavigatorBucket::Status(
                minicode_app_client::rules::navigator::StatusBucket::Working,
            ),
            window,
            cx,
        );
    });
    let bounds = row_bounds("bucket-All sessions", cx);
    cx.simulate_event(gpui::MouseMoveEvent {
        position: bounds.center(),
        ..Default::default()
    });
    cx.run_until_parked();
    assert!(row_has_fill(bounds, theme.fill_subtle, cx));
    let bounds = row_bounds("bucket-Working", cx);
    cx.simulate_event(gpui::MouseMoveEvent {
        position: bounds.center(),
        ..Default::default()
    });
    cx.run_until_parked();
    assert!(row_has_fill(bounds, theme.fill_selected, cx));
    assert!(!row_has_fill(bounds, theme.fill_subtle, cx));
}

fn projects(workspace: &mut Workspace) {
    workspace.sessions.set_projects(
        None,
        ["p", "q"]
            .map(|id| ProjectRef {
                id: id.into(),
                cwd: format!("/work/{id}"),
                listed: true,
                look: ProjectLook::default(),
            })
            .to_vec(),
    );
}

#[gpui::test]
fn all_projects_headers_fold_their_sessions_and_open_the_full_project_menu(
    cx: &mut TestAppContext,
) {
    desktop(cx);
    let (workspace, cx, _data) = open(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.sessions.apply_folders("p", serde_json::from_value(serde_json::json!({
            "revision": 1, "folders": [{ "id": "f", "projectId": "p", "name": "Review", "collapsed": false, "sort": 0, "sessionIds": ["Weekly sync"] }]
        })).expect("folder state")).expect("folder");
        workspace.set_session_sort(SessionSort::Project, cx)
    });
    cx.run_until_parked();
    assert_eq!(
        listed(&workspace, cx),
        ["Weekly sync", "Plan the trip"],
        "project folders precede its ungrouped cards"
    );
    assert!(cx.debug_bounds("rail-header-folder:/work/p:f").is_some());
    let header = cx
        .debug_bounds("rail-header-project:/work/p")
        .expect("All projects names its project");
    cx.simulate_click(header.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(
        listed(&workspace, cx).is_empty(),
        "folding hides the project's sessions"
    );
    assert!(
        cx.debug_bounds("rail-header-folder:/work/p:f").is_none(),
        "folding the project also hides its folder"
    );
    cx.simulate_click(header.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(listed(&workspace, cx).len(), 2);
    cx.simulate_mouse_down(header.center(), MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
    assert!(
        workspace.read_with(cx, |workspace, _| matches!(&workspace.projects_ui.menu,
        Some(RailMenu::Project { path, .. }) if path == "/work/p"))
    );
}

#[gpui::test]
fn dragging_group_members_across_machines_reorders_and_persists(cx: &mut TestAppContext) {
    let (workspace, cx, data) = open_explorer(cx);
    let remote = crate::scope::Scope {
        env: Some("studio".into()),
    }
    .path("/work/q");
    workspace.update(cx, |workspace, cx| {
        workspace.sessions.set_projects(
            Some("studio"),
            vec![ProjectRef {
                id: crate::scope::Scope {
                    env: Some("studio".into()),
                }
                .id("q"),
                cwd: remote.clone(),
                listed: true,
                look: ProjectLook::default(),
            }],
        );
        workspace.set_session_sort(SessionSort::Project, cx);
        workspace.create_project_group(Some("/work/p"), point(px(10.), px(10.)), cx);
        let group = workspace.projects.groups[0].id.clone();
        workspace.assign_project_group(&remote, Some(&group), cx);
        workspace.close_rail_menu(cx);
    });
    cx.run_until_parked();
    let selector: &'static str = Box::leak(format!("rail-project-{remote}").into_boxed_str());
    let from = cx.debug_bounds(selector).expect("remote member").center();
    let to = cx
        .debug_bounds("rail-project-/work/p")
        .expect("local member")
        .center()
        - point(px(0.), px(4.));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        from + point(px(20.), px(0.)),
        Some(MouseButton::Left),
        Modifiers::none(),
    );
    cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        ProjectRail::load(&DeviceSettings::load(data.path())).order,
        [remote, "/work/p".into()]
    );
}

#[gpui::test]
fn the_title_bar_reopens_the_hidden_sessions_column(cx: &mut TestAppContext) {
    cx.update(minicode_ui::locator::start_locating);
    let (workspace, cx, _data) = open_explorer(cx);
    workspace.update(cx, |workspace, cx| {
        let sessions = workspace.tab_sessions();
        workspace.decks.open_clicked_session(&sessions[0].id);
        workspace.toggle_session_sidebar(cx);
    });
    cx.run_until_parked();
    let button = minicode_launch::testing::locate(
        cx,
        &minicode_ui::locator::Find::Id("reopen-session-sidebar".into()),
        None,
    )
    .expect("a hidden column has a title-bar toggle");
    cx.simulate_click(button.bounds.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(workspace.read_with(cx, |workspace, _| workspace.layout.sessions_open));
    assert!(
        minicode_launch::testing::locate(
            cx,
            &minicode_ui::locator::Find::Id("reopen-session-sidebar".into()),
            None
        )
        .is_none()
    );
}

pub(super) fn desktop(cx: &mut TestAppContext) {
    cx.update(|cx| {
        cx.set_global(minicode_files::desktop_os::DesktopOs {
            copy_file: std::sync::Arc::new(|_| Ok(())),
            list_editors: std::sync::Arc::new(Vec::new),
            open_editor: std::sync::Arc::new(|_, _| Ok(())),
        })
    });
}

#[gpui::test]
fn group_names_edit_inside_the_menu_and_escape_discards_the_draft(cx: &mut TestAppContext) {
    let (workspace, cx, data) = open(cx);
    cx.update(|window, _| window.activate_window());
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Project, cx);
        workspace.create_project_group(Some("/work/p"), point(px(100.), px(80.)), cx);
    });
    cx.run_until_parked();
    let input = cx
        .debug_bounds("project-group-name")
        .expect("the group menu has its name field");
    cx.simulate_click(input.center(), Modifiers::none());
    cx.simulate_keystrokes("cmd-a");
    cx.simulate_input("Clients");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(
        ProjectRail::load(&DeviceSettings::load(data.path())).groups[0].name,
        "Clients"
    );
    workspace.update(cx, |workspace, cx| {
        let id = workspace.projects.groups[0].id.clone();
        workspace.open_group_menu(&id, point(px(100.), px(80.)), cx);
    });
    cx.run_until_parked();
    let input = cx.debug_bounds("project-group-name").expect("name field");
    cx.simulate_click(input.center(), Modifiers::none());
    cx.simulate_keystrokes("cmd-a");
    cx.simulate_input("Discard me");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(
        ProjectRail::load(&DeviceSettings::load(data.path())).groups[0].name,
        "Clients"
    );
}

#[gpui::test]
fn opening_a_session_in_any_project_keeps_the_pinned_and_reminders_folds(cx: &mut TestAppContext) {
    use minicode_connection::minicode_protocol::organization::PinsView;
    let (workspace, cx, data) = open(cx);
    let open_session = |workspace: &mut Workspace, id: &str, cx: &mut gpui::Context<Workspace>| {
        let sessions = workspace.tab_sessions();
        let session = sessions
            .iter()
            .find(|session| session.id == id)
            .expect("a listed session");
        workspace.decks.open_clicked_session(&session.id);
        workspace.refresh_rail(cx);
        cx.notify();
    };
    workspace.update(cx, |workspace, cx| {
        projects(workspace);
        let mut row = workspace.sessions.rows().next().expect("a session").clone();
        row.id = "Elsewhere".into();
        row.project_id = "q".into();
        row.cwd = "/work/q".into();
        workspace
            .sessions
            .apply_snapshot(
                "q",
                minicode_connection::minicode_protocol::sessions::SessionsListSnapshot::List(vec![
                    row,
                ]),
            )
            .expect("another project");
        workspace
            .sessions
            .apply_pins(
                "p",
                PinsView {
                    project_id: "p".into(),
                    session_ids: vec!["Plan the trip".into()],
                },
            )
            .expect("pin");
        workspace.sessions.apply_reminders(vec![
            serde_json::from_value(serde_json::json!({
                "sessionId": "Weekly sync", "dueAt": 1, "firedAt": null, "title": "Weekly sync",
                "harness": "claude", "cwd": "/work/p"
            }))
            .expect("a reminder"),
        ]);
        open_session(workspace, "Plan the trip", cx);
    });
    cx.run_until_parked();
    for header in ["rail-header-pinned", "rail-header-reminders"] {
        let header = cx.debug_bounds(header).expect("a section header");
        cx.simulate_click(header.center(), Modifiers::none());
        cx.run_until_parked();
    }
    let folded = |workspace: &Entity<Workspace>, cx: &mut VisualTestContext| {
        workspace.read_with(cx, |workspace, _| {
            ["pinned", "reminders"].map(|section| workspace.folded.contains(section))
        })
    };
    for id in ["Elsewhere", "Plan the trip"] {
        workspace.update(cx, |workspace, cx| open_session(workspace, id, cx));
        assert_eq!(folded(&workspace, cx), [true, true], "after opening {id}");
    }
    let reopened = |cx: &mut VisualTestContext| {
        let settings = DeviceSettings::load(data.path());
        cx.update(|_, cx| cx.new(|cx| Workspace::new(None, settings, None, None, false, cx)))
    };
    let restarted = reopened(cx);
    assert_eq!(folded(&restarted, cx), [true, true], "after a restart");

    workspace.update(cx, |workspace, cx| {
        open_session(workspace, "Elsewhere", cx);
        workspace.toggle_section("pinned", cx);
        open_session(workspace, "Plan the trip", cx);
    });
    assert_eq!(folded(&workspace, cx), [false, true], "after unfolding");
    let restarted = reopened(cx);
    assert_eq!(folded(&restarted, cx), [false, true], "unfolded, restarted");
}

#[gpui::test]
fn a_scrolled_project_header_stays_interactive_and_collapse_reveals_its_heading(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, _data) = open(cx);
    cx.simulate_a11y_activation();
    workspace.update(cx, |workspace, cx| {
        let seed = workspace.sessions.rows().next().expect("a row").clone();
        for index in 0..40 {
            let mut row = seed.clone();
            row.id = format!("long-{index}");
            row.title = row.id.clone();
            workspace
                .sessions
                .apply_event(
                    "p",
                    minicode_connection::minicode_protocol::sessions::SessionsListEvent::Upsert {
                        session: Box::new(row),
                    },
                )
                .expect("row");
        }
        workspace.set_session_sort(SessionSort::Project, cx)
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.rail.state().scroll_to(gpui::ListOffset {
            item_ix: 1,
            offset_in_item: px(10.),
        });
        window.refresh();
        cx.notify();
    });
    cx.run_until_parked();
    let sticky = cx
        .debug_bounds("sticky-session-heading")
        .expect("scrolled header stays visible");
    cx.simulate_click(sticky.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(listed(&workspace, cx).is_empty());
    assert_eq!(
        workspace.read_with(cx, |workspace, _| workspace
            .rail
            .state()
            .logical_scroll_top()
            .item_ix),
        0
    );
}

#[gpui::test]
fn grouped_remote_projects_keep_one_row_with_a_machine_icon_and_open_their_scope(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, _data) = open_explorer(cx);
    let scope = crate::scope::Scope {
        env: Some("studio".into()),
    };
    let remote = scope.path("/work/q");
    workspace.update(cx, |workspace, cx| {
        workspace.machine_rows = serde_json::from_value(serde_json::json!([{
            "id": "studio", "name": "Studio", "ssh": { "target": "synthetic.invalid" },
            "environmentId": "studio", "target": "linux-arm64", "createdAt": 0, "connection": "connected"
        }])).expect("synthetic machine");
        workspace.sessions.set_projects(Some("studio"), vec![ProjectRef { id: scope.id("q"), cwd: remote.clone(), listed: true, look: ProjectLook::default() }]);
        workspace.set_session_sort(SessionSort::Project, cx);
        workspace.create_project_group(Some(&remote), point(px(10.), px(10.)), cx);
        workspace.close_rail_menu(cx);
    });
    cx.simulate_a11y_activation();
    cx.run_until_parked();
    let row_selector: &'static str = Box::leak(format!("rail-project-{remote}").into_boxed_str());
    let row = cx.debug_bounds(row_selector).expect("remote project");
    assert_eq!(row.size.height, px(32.));
    let mark: &'static str = Box::leak(format!("project-{remote}-machine-studio").into_boxed_str());
    assert!(row.contains(&cx.debug_bounds(mark).expect("machine icon").center()));
    let named = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("reader tree")
        .controls();
    assert!(named.iter().any(|control| control.name == "q on Studio"));
    cx.simulate_click(row.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        workspace.read_with(cx, |workspace, cx| workspace.selected_project(cx)),
        Some(remote)
    );
}

#[gpui::test]
fn muting_a_listed_project_reveals_its_bell_and_resume_removes_it(cx: &mut TestAppContext) {
    use crate::settings::flow_tests::{Fixture, until};
    use minicode_app_client::rules::notification_prefs::MuteChange;
    desktop(cx);
    let fixture = Fixture::new(cx);
    let store = cx.update(|cx| crate::notifications::prefs::install(fixture.machine.clone(), cx));
    until(cx, "notification catalog arrives", |cx| {
        store.read(cx).loaded()
    });
    let root = tempfile::tempdir().expect("synthetic preferences");
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        Workspace::new(
            Some(fixture.machine.clone()),
            DeviceSettings::load(root.path()),
            None,
            None,
            false,
            cx,
        )
    });
    crate::workspace::narrow::tests::explorer_window(cx);
    until(cx, "listed project has notification identity", |cx| {
        workspace
            .read(cx)
            .sessions
            .projects()
            .iter()
            .any(|project| project.listed && store.read(cx).project_for(&project.cwd).is_some())
    });
    let (path, id) = workspace.read_with(cx, |workspace, cx| {
        let project = workspace
            .sessions
            .projects()
            .iter()
            .find(|project| project.listed && store.read(cx).project_for(&project.cwd).is_some())
            .expect("notifiable project");
        (
            project.cwd.clone(),
            store
                .read(cx)
                .project_for(&project.cwd)
                .expect("notification identity")
                .id,
        )
    });
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Project, cx)
    });
    store.update(cx, |store, cx| {
        store.mute(std::slice::from_ref(&id), MuteChange::Forever, cx)
    });
    cx.run_until_parked();
    let selector: &'static str = Box::leak(format!("rail-project-muted-{path}").into_boxed_str());
    assert!(cx.debug_bounds(selector).is_some());
    workspace.read_with(cx, |workspace, cx| {
        let model = workspace.rail_model(cx);
        let project = model
            .projects
            .iter()
            .find(|project| project.path == path)
            .expect("rail project");
        assert_eq!(project.mute_status.as_deref(), Some("Muted until resumed"));
    });
    store.update(cx, |store, cx| store.mute(&[id], MuteChange::Resume, cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds(selector).is_none());
}
