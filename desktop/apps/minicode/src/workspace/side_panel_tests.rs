use gpui::{AppContext, Bounds, Modifiers, Pixels, TestAppContext, VisualTestContext};
use minicode_app_client::rules::navigator::SessionSort;

use super::Workspace;
use super::layout::{PANEL_DEFAULT_WIDTH, SIDE_PANEL_OPEN};
use crate::device::DeviceSettings;
use crate::nav;
use crate::rail::Sidebar;
use crate::settings::appearance::{SESSIONS_IN_EXPLORER, SESSIONS_IN_RAIL, lay_out_sessions_in};
use crate::workspace::narrow::tests::open;
use gpui::px;

pub(super) fn drawn(cx: &mut VisualTestContext, selector: &'static str) -> Option<Bounds<Pixels>> {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.debug_bounds(selector)
}

fn located(cx: &mut VisualTestContext, id: &str) -> Option<Bounds<Pixels>> {
    cx.update(|window, cx| {
        minicode_ui::locator::fresh_frame(window, cx)
            .into_iter()
            .find(|entry| entry.id.as_deref() == Some(id))
            .map(|entry| entry.bounds)
    })
}

fn grouped(cx: &mut VisualTestContext, name: &str) -> bool {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("the reader tree")
        .controls()
        .contains(&minicode_ui::a11y::Control::new("Group", name))
}

fn labelled(cx: &mut VisualTestContext, label: &str) -> bool {
    cx.update(|window, cx| {
        minicode_ui::locator::fresh_frame(window, cx)
            .iter()
            .any(|entry| entry.label == label)
    })
}

fn press(cx: &mut VisualTestContext, key: &str) {
    cx.simulate_keystrokes(key);
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse(key).expect("a keystroke"),
    });
    cx.run_until_parked();
}

fn focused_name(cx: &mut VisualTestContext) -> Option<String> {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("the reader tree")
        .focused()
        .map(|control| control.name)
}

#[gpui::test]
fn an_idle_sessions_rendered_row_counts_minicode_and_harness_agents(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = open(cx);
    cx.simulate_a11y_activation();
    workspace.update(cx, |workspace, cx| {
        let mut parent = workspace.sessions.rows().next().expect("a session").clone();
        parent.running_subagents = Some(1);
        let mut child = parent.clone();
        child.id = "working-child".into();
        child.parent_session_id = Some(parent.id.clone());
        child.status = minicode_connection::minicode_protocol::sessions::SessionStatus::Running;
        child.running_subagents = None;
        for row in [parent, child] {
            workspace
                .sessions
                .apply_event(
                    "p",
                    minicode_connection::minicode_protocol::sessions::SessionsListEvent::Upsert {
                        session: Box::new(row),
                    },
                )
                .expect("a synthetic session");
        }
        workspace.set_session_sort(SessionSort::Priority, cx);
    });
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let controls = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("the rendered rail")
        .controls();
    assert!(
        controls.contains(&minicode_ui::a11y::Control::new("Status", "2")),
        "{controls:?}"
    );
}

#[gpui::test]
fn machine_activity_lifts_an_unloaded_childs_parent_in_the_rail_and_tab(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = open(cx);
    cx.simulate_a11y_activation();
    workspace.update(cx, |workspace, cx| {
        let parent = workspace.sessions.rows().next().expect("a session").clone();
        let active = serde_json::from_value(serde_json::json!([{
            "id":"unloaded-child", "revision":2,
            "row":{"projectId":"unloaded-project", "title":"Worker", "status":"running", "needsInput":false,
                "createdAt":1, "parentSessionId":parent.id}
        }])).expect("machine activity");
        workspace.sessions.set_activity([(None, active)].into());
        workspace.set_session_sort(SessionSort::Priority, cx);
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let controls = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("the rendered rail")
        .controls();
    assert!(
        controls.contains(&minicode_ui::a11y::Control::new("Status", "1")),
        "{controls:?}"
    );
    workspace.read_with(cx, |workspace, _| {
        let parent = workspace.sessions.rows().next().expect("a session");
        assert_eq!(
            workspace
                .tab_statuses()
                .session(&parent.id, false)
                .expect("tab row")
                .1,
            super::tabs::TabActivity::Working
        );
    });
}

#[gpui::test]
fn a_row_with_working_agents_draws_the_working_orb_and_the_bare_count_whether_its_session_is_idle_or_working(
    cx: &mut TestAppContext,
) {
    use minicode_connection::minicode_protocol::sessions::{HostSessionSummary, SessionsListEvent};
    use serde_json::json;

    cx.update(minicode_ui::locator::start_locating);
    let (workspace, cx, _data) = open(cx);
    cx.simulate_a11y_activation();
    workspace.update(cx, |workspace, cx| {
        for (id, status) in [("idle-main", "idle"), ("working-main", "running")] {
            let row: HostSessionSummary = serde_json::from_value(json!({
                "id":id, "projectId":"p", "revision":1, "status":status, "createdAt":0,
                "updatedAt":3, "title":id, "harness":"claude", "cwd":"/work/p",
                "model":"", "runtimeMode":"supervised", "runningSubagents":2
            }))
            .expect("summary");
            workspace
                .sessions
                .apply_event(
                    "p",
                    SessionsListEvent::Upsert {
                        session: Box::new(row),
                    },
                )
                .expect("upsert");
        }
        workspace.set_session_sort(SessionSort::Priority, cx);
    });
    cx.run_until_parked();
    let frame = cx.update(minicode_ui::locator::fresh_frame);
    for id in ["idle-main", "working-main"] {
        let selector = format!("rail-orb-{id}");
        assert!(
            frame
                .iter()
                .any(|entry| entry.id.as_deref() == Some(selector.as_str())
                    && entry.label == "Working"),
            "{selector}: {frame:?}"
        );
    }
    let controls = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("the rendered rail")
        .controls();
    let counts = controls
        .iter()
        .filter(|control| *control == &minicode_ui::a11y::Control::new("Status", "2"))
        .count();
    assert_eq!(counts, 2, "{controls:?}");
    assert!(
        !controls
            .iter()
            .any(|control| control.role == "Status" && control.name.ends_with("working...")),
        "{controls:?}"
    );
}

#[gpui::test]
fn side_panel_rail_orbs_keep_the_row_state_and_busy_project_mark(cx: &mut TestAppContext) {
    use minicode_connection::minicode_protocol::sessions::{HostSessionSummary, SessionsListEvent};
    use serde_json::json;

    cx.update(minicode_ui::locator::start_locating);
    let (workspace, cx, _data) = crate::workspace::narrow::tests::open_explorer(cx);
    cx.update(|_, cx| {
        let mut prefs = cx
            .global::<crate::settings::appearance::Preferences>()
            .clone();
        prefs.vivid_status = false;
        prefs.apply(cx);
    });
    cx.simulate_a11y_activation();
    workspace.update(cx, |workspace, cx| {
        for (id, fields) in [
            ("working", json!({"status":"running", "runningSubagents":2})),
            ("needs", json!({"needsInput":true})),
            (
                "question",
                json!({"needsInput":true, "attention":{"kind":"question","title":"Which option?"}}),
            ),
            (
                "failed",
                json!({"latestTurn":{"runId":"run", "state":"failed"}}),
            ),
            (
                "unseen",
                json!({"latestTurn":{"runId":"run", "state":"settled"}, "seenAt":1}),
            ),
            ("agents", json!({"runningSubagents":2})),
            ("sending", json!({"sending":true})),
        ] {
            let mut value = json!({
                "id":id, "projectId":"p", "revision":1, "status":"idle", "createdAt":0,
                "updatedAt":2, "title":id, "harness":"claude", "cwd":"/work/p",
                "model":"", "runtimeMode":"supervised"
            });
            for (key, field) in fields.as_object().expect("fields") {
                value[key] = field.clone();
            }
            let row: HostSessionSummary = serde_json::from_value(value).expect("summary");
            workspace
                .sessions
                .apply_event(
                    "p",
                    SessionsListEvent::Upsert {
                        session: Box::new(row),
                    },
                )
                .expect("upsert");
        }
        workspace.set_session_sort(SessionSort::Project, cx);
    });
    cx.run_until_parked();
    let frame = cx.update(minicode_ui::locator::fresh_frame);
    for (id, state) in [
        ("working", "Working"),
        ("needs", "Attention"),
        ("question", "Question"),
        ("failed", "Error"),
        ("unseen", "Done"),
        ("agents", "Working"),
        ("sending", "Sending"),
    ] {
        let selector = format!("rail-orb-{id}");
        let orb = frame
            .iter()
            .find(|entry| entry.id.as_deref() == Some(selector.as_str()))
            .unwrap_or_else(|| panic!("{selector} is drawn: {frame:?}"));
        assert_eq!(orb.label, state, "{selector}");
        assert!(orb.bounds.size.width > px(0.) && orb.bounds.size.height > px(0.));
    }
    assert!(
        frame.iter().any(
            |entry| entry.id.as_deref() == Some("rail-project-orb-/work/p")
                && entry.label == "Working"
        ),
        "{frame:?}"
    );
    assert!(
        !frame
            .iter()
            .any(|entry| entry.id.as_deref() == Some("rail-orb-Plan the trip")),
        "idle rows have no orb"
    );
    let controls = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("rendered rail")
        .controls();
    assert!(
        controls.contains(&minicode_ui::a11y::Control::new("Status", "2")),
        "{controls:?}"
    );
    for word in [
        "Approval",
        "Question",
        "Working...",
        "Sending…",
        "Failed",
        "Done",
        "Need approval",
    ] {
        assert!(
            !controls.contains(&minicode_ui::a11y::Control::new("Status", word)),
            "{word}: {controls:?}"
        );
    }
    workspace.update(cx, |workspace, cx| {
        let ids = ["working", "agents", "sending"];
        let rows = workspace
            .sessions
            .rows()
            .filter(|row| ids.contains(&row.id.as_str()))
            .cloned()
            .collect::<Vec<_>>();
        for mut row in rows {
            row.revision += 1;
            row.status = minicode_connection::minicode_protocol::sessions::SessionStatus::Idle;
            row.running_subagents = None;
            row.sending = false;
            workspace
                .sessions
                .apply_event(
                    "p",
                    SessionsListEvent::Upsert {
                        session: Box::new(row),
                    },
                )
                .expect("settled row");
        }
        workspace.refresh_rail(cx);
        cx.notify();
    });
    let frame = cx.update(minicode_ui::locator::fresh_frame);
    assert!(
        !frame
            .iter()
            .any(|entry| entry.id.as_deref() == Some("rail-project-orb-/work/p")),
        "idle projects restore their mark"
    );
}

#[gpui::test]
fn a_local_send_marks_the_tab_row_sending_and_working_agents_keep_the_tab_working(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, _data) = open(cx);
    workspace.update(cx, |workspace, _| {
        let parent = workspace.sessions.rows().next().expect("session").clone();
        workspace.delivery_sending.insert(parent.id.clone());
        let row = workspace.delivery_tab_row(Some(&parent)).expect("tab row");
        assert_eq!(row.status, parent.status);
        assert!(row.sending);
        let tab = |workspace: &Workspace| {
            workspace
                .tab_statuses()
                .session(&parent.id, false)
                .expect("tab row")
                .1
        };
        assert_eq!(tab(workspace), super::tabs::TabActivity::Sending);
        let active = serde_json::from_value(serde_json::json!([{
            "id":"working-child", "revision":2,
            "row":{"projectId":"p", "title":"Worker", "status":"running", "needsInput":false,
                "createdAt":1, "parentSessionId":parent.id}
        }]))
        .expect("machine activity");
        workspace.sessions.set_activity([(None, active)].into());
        assert_eq!(tab(workspace), super::tabs::TabActivity::Working);
        workspace.delivery_sending.clear();
        let row = workspace.delivery_tab_row(Some(&parent)).expect("tab row");
        assert!(!row.sending);
        assert_eq!(tab(workspace), super::tabs::TabActivity::Working);
    });
}

#[test]
#[ignore = "off-screen Orbit rail states; ORBIT_CAPTURE_OUT saves the frame"]
fn capture_orbit_rail_states() {
    use crate::session_view::scroll_perf_tests::bench;
    use serde_json::json;

    let data = tempfile::tempdir().expect("isolated preferences");
    let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
    capture.app().update(|cx| {
        crate::settings::runtime::init(data.path(), cx);
        minicode_ui::screenshot::enter_capture_mode(cx);
        minicode_ui::locator::start_locating(cx);
    });
    let settings = DeviceSettings::load(data.path());
    let window = capture
        .app()
        .open_window(bench::VIEWPORT, |_, cx| {
            cx.new(|cx| Workspace::new(None, settings, None, None, false, cx))
        })
        .expect("off-screen workspace");
    window
        .update(capture.app(), |workspace, _, cx| {
            workspace.sessions =
                crate::sessions::SessionList::new(vec![crate::sessions::ProjectRef {
                    id: "p".into(),
                    cwd: "/synthetic/orbit".into(),
                    listed: true,
                    look: Default::default(),
                }]);
            let mut rows = Vec::new();
            for (id, fields) in [
                ("working", json!({"status":"running"})),
                ("sending", json!({"sending":true})),
                ("background", json!({"backgroundTasks":1})),
                ("agents", json!({"runningSubagents":2})),
                ("attention", json!({"needsInput":true})),
                ("question", json!({"needsInput":true, "attention":{"kind":"question","title":"Which option?"}})),
                (
                    "error",
                    json!({"latestTurn":{"runId":"run","state":"failed"}}),
                ),
                (
                    "done",
                    json!({"latestTurn":{"runId":"run","state":"settled"},"seenAt":1}),
                ),
                ("idle", json!({})),
                ("draft", json!({"draft":true})),
            ] {
                let mut value = json!({
                    "id":id,"projectId":"p","revision":1,"status":"idle","createdAt":0,
                    "updatedAt":2,"title":id,"harness":"claude","cwd":"/synthetic/orbit",
                    "model":"","runtimeMode":"supervised"
                });
                for (key, field) in fields.as_object().expect("fields") {
                    value[key] = field.clone();
                }
                rows.push(value);
            }
            workspace
                .sessions
                .apply_snapshot("p", serde_json::from_value(json!(rows)).expect("rows"))
                .expect("synthetic project");
            workspace.set_session_sort(SessionSort::Priority, cx);
            cx.notify();
        })
        .expect("seed rail");
    bench::settle(&mut capture, window.into());
    capture
        .app()
        .update_window(window.into(), |_, window, cx| {
            let frame = minicode_ui::locator::fresh_frame(window, cx);
            for (id, state) in [
                ("working", "Working"),
                ("sending", "Sending"),
                ("background", "Background"),
                ("agents", "Working"),
                ("attention", "Attention"),
                ("question", "Question"),
                ("error", "Error"),
                ("done", "Done"),
            ] {
                let selector = format!("rail-orb-{id}");
                assert!(
                    frame
                        .iter()
                        .any(|entry| entry.id.as_deref() == Some(selector.as_str())
                            && entry.label == state),
                    "{selector}: {frame:?}"
                );
            }
        })
        .expect("rail states reached");
    let image = capture
        .app()
        .capture_screenshot(window.into())
        .expect("rail image");
    if let Some(out) = std::env::var_os("ORBIT_CAPTURE_OUT") {
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).expect("capture directory");
        image
            .save(out.join("orbit-rail-states.png"))
            .expect("save rail");
    }
}

#[gpui::test]
fn the_rail_heads_its_sessions_with_filter_and_sort_and_has_no_search_field(
    cx: &mut TestAppContext,
) {
    cx.update(minicode_ui::locator::start_locating);
    let (workspace, cx, _data) = open(cx);
    cx.simulate_a11y_activation();
    let header = drawn(cx, "rail-sessions-header").expect("the rail's sessions header");
    for button in ["filter-sessions", "group-sessions"] {
        let bounds = located(cx, button).unwrap_or_else(|| panic!("{button} is drawn"));
        assert!(
            header.contains(&bounds.center()),
            "{button} sits in the header"
        );
        assert!(
            bounds.left() > header.center().x,
            "{button} sits on the right"
        );
    }
    assert!(
        grouped(cx, "Projects"),
        "the rail groups by project until a grouping is chosen"
    );
    let row = drawn(cx, "rail-session-project:/work/p-Plan the trip").expect("the session row");
    let rail = workspace.read_with(cx, |workspace, _| workspace.layout.sessions_width);
    assert!(row.right() <= gpui::px(rail), "the row sits in the rail");
    assert!(drawn(cx, "rail-header-project:/work/p").is_some());
    assert!(!labelled(cx, "Search conversations"));
    assert!(
        drawn(cx, "tab-sessions").is_none(),
        "no Sessions tab in rail mode"
    );
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Priority, cx)
    });
    assert!(
        grouped(cx, "Sessions"),
        "priority grouping titles the rail Sessions"
    );
    assert!(drawn(cx, "rail-session-priority-Plan the trip").is_some());
}

#[gpui::test]
fn the_title_bar_toggle_docks_a_full_height_three_tab_explorer_on_the_right(
    cx: &mut TestAppContext,
) {
    cx.update(minicode_ui::locator::start_locating);
    let (workspace, cx, data) = open(cx);
    cx.simulate_a11y_activation();
    let viewport = cx.update(|window, _| window.viewport_size());
    assert!(drawn(cx, "side-panel").is_none(), "the panel starts closed");
    assert!(
        located(cx, "rail-explorer").is_none(),
        "the rail has no Explorer item"
    );
    let closed = located(cx, "toggle-explorer").expect("the closed panel's toggle");
    assert!(
        closed.right() > viewport.width - px(40.) && closed.bottom() <= px(nav::HEADER_HEIGHT),
        "{closed:?} sits at the title bar's right end"
    );
    cx.simulate_click(closed.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        DeviceSettings::load(data.path()).get(SIDE_PANEL_OPEN),
        Some("1")
    );
    let panel = drawn(cx, "side-panel").expect("the docked panel");
    assert_eq!(panel.right(), viewport.width, "it docks on the right");
    assert_eq!(panel.top(), px(0.), "it runs from the title bar");
    assert_eq!(panel.size.height, viewport.height, "to the bottom");
    assert_eq!(panel.size.width, px(PANEL_DEFAULT_WIDTH));
    let open = located(cx, "toggle-explorer").expect("the open panel's toggle");
    assert!(panel.contains(&open.center()));
    assert!(
        (open.right() - closed.right()).abs() < px(1.)
            && (open.center().y - closed.center().y).abs() < px(1.),
        "the toggle keeps its spot: {closed:?} then {open:?}"
    );
    for tab in ["tab-explorer", "tab-changes", "tab-history"] {
        let bounds = drawn(cx, tab).unwrap_or_else(|| panic!("{tab} is drawn"));
        assert!(
            bounds.bottom() <= px(nav::HEADER_HEIGHT),
            "{tab} sits in the title-bar row"
        );
    }
    assert!(drawn(cx, "tab-sessions").is_none());
    let explorer = drawn(cx, "tab-explorer").expect("the Explorer tab");
    cx.update(|window, cx| window.blur(cx));
    cx.simulate_click(explorer.center(), Modifiers::none());
    cx.run_until_parked();
    let sidebar =
        |cx: &mut VisualTestContext| workspace.read_with(cx, |workspace, _| workspace.sidebar);
    for (key, tab, name) in [
        ("right", Sidebar::Changes, "Changes"),
        ("right", Sidebar::History, "History"),
        ("right", Sidebar::Explorer, "Explorer"),
        ("left", Sidebar::History, "History"),
        ("home", Sidebar::Explorer, "Explorer"),
    ] {
        press(cx, key);
        assert_eq!(sidebar(cx), tab, "{key}");
        assert_eq!(focused_name(cx).as_deref(), Some(name), "{key}");
    }
    workspace.update(cx, |workspace, cx| workspace.toggle_session_sidebar(cx));
    assert!(
        drawn(cx, "side-panel").is_none(),
        "Toggle Session Sidebar closes the panel"
    );
    assert_eq!(
        DeviceSettings::load(data.path()).get(SIDE_PANEL_OPEN),
        Some("0")
    );
}

#[gpui::test]
fn explorer_mode_has_no_right_panel_or_toggle(cx: &mut TestAppContext) {
    cx.update(minicode_ui::locator::start_locating);
    let (workspace, cx, _data) = open(cx);
    workspace.update(cx, |workspace, cx| workspace.toggle_session_sidebar(cx));
    assert!(drawn(cx, "side-panel").is_some());
    cx.update(|_, cx| lay_out_sessions_in(SESSIONS_IN_EXPLORER, cx));
    assert!(drawn(cx, "side-panel").is_none());
    assert!(located(cx, "toggle-explorer").is_none());
    assert!(
        drawn(cx, "tab-sessions").is_some(),
        "its column has the tabs"
    );
}

#[gpui::test]
fn explorer_mode_heads_the_rail_with_filter_and_sort_and_leaves_no_row_under_the_tabs(
    cx: &mut TestAppContext,
) {
    cx.update(minicode_ui::locator::start_locating);
    let (workspace, cx, _data) = open(cx);
    cx.update(|_, cx| lay_out_sessions_in(SESSIONS_IN_EXPLORER, cx));
    let rail = workspace.read_with(cx, |workspace, _| workspace.layout.rail_width);
    for sort in [SessionSort::Priority, SessionSort::Project] {
        workspace.update(cx, |workspace, cx| workspace.set_session_sort(sort, cx));
        for button in ["filter-sessions", "group-sessions"] {
            let bounds = located(cx, button).unwrap_or_else(|| panic!("{button} is drawn"));
            assert!(
                bounds.right() <= px(rail),
                "{button} sits in the rail's {sort:?} header: {bounds:?}"
            );
        }
        let tabs = drawn(cx, "tab-sessions").expect("the Sessions tab");
        let list = drawn(cx, "rail-session-list").expect("the session list");
        assert!(
            list.top() < tabs.top() + px(nav::HEADER_HEIGHT),
            "the list starts under the tab row: {tabs:?} {list:?}"
        );
    }
}

#[gpui::test]
fn with_the_rail_collapsed_the_sessions_dock_beside_the_icon_rail(cx: &mut TestAppContext) {
    cx.update(minicode_ui::locator::start_locating);
    let (workspace, cx, _data) = open(cx);
    workspace.update(cx, |workspace, cx| workspace.toggle_project_rail(cx));
    let icons = drawn(cx, "compact-rail").expect("the icon rail");
    let header = drawn(cx, "rail-sessions-header").expect("the docked column's header");
    assert_eq!(
        header.left(),
        icons.right(),
        "the column docks beside the rail"
    );
    for button in ["filter-sessions", "group-sessions"] {
        let bounds = located(cx, button).unwrap_or_else(|| panic!("{button} is drawn"));
        assert!(
            header.contains(&bounds.center()),
            "{button} sits in its header"
        );
    }
    for gone in ["compact-explorer", "compact-bucket"] {
        assert!(located(cx, gone).is_none(), "{gone} is not drawn");
    }
    assert!(drawn(cx, "project-picker").is_none());
    let row = drawn(cx, "rail-session-project:/work/p-Plan the trip").expect("the session row");
    assert!(row.left() >= icons.right());
    workspace.update(cx, |workspace, cx| {
        workspace.layout.sessions_open = false;
        cx.notify();
    });
    assert!(
        drawn(cx, "rail-sessions-header").is_some(),
        "the docked column follows the Sessions destination, not the Explorer column's saved flag"
    );
}

#[gpui::test]
fn collapsed_explorer_mode_heads_the_sessions_tab_and_lists_every_session(cx: &mut TestAppContext) {
    use minicode_app_client::rules::navigator::{NavigatorBucket, StatusBucket};
    cx.update(minicode_ui::locator::start_locating);
    let (workspace, cx, _data) = open(cx);
    cx.update(|_, cx| lay_out_sessions_in(SESSIONS_IN_EXPLORER, cx));
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.pick_bucket(NavigatorBucket::Status(StatusBucket::Working), window, cx)
    });
    let row = "rail-session-priority-Plan the trip";
    assert!(drawn(cx, row).is_none(), "the Working bucket hides it");
    workspace.update(cx, |workspace, cx| workspace.toggle_project_rail(cx));
    let tabs = drawn(cx, "tab-sessions").expect("the Sessions tab");
    let header = drawn(cx, "rail-sessions-header").expect("the tab's header");
    assert!(header.top() >= tabs.bottom());
    for button in ["filter-sessions", "group-sessions"] {
        let bounds = located(cx, button).unwrap_or_else(|| panic!("{button} is drawn"));
        assert!(
            header.contains(&bounds.center()),
            "{button} sits in its header"
        );
    }
    assert!(
        drawn(cx, row).is_some(),
        "no hidden bucket narrows the collapsed list"
    );
}

#[gpui::test]
fn the_sessions_in_setting_moves_the_list_between_the_rail_and_the_sessions_tab_live(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, _data) = open(cx);
    assert!(drawn(cx, "rail-sessions-header").is_some());
    let sort =
        |cx: &mut VisualTestContext| workspace.read_with(cx, |workspace, _| workspace.narrow.sort);
    assert_eq!(sort(cx), SessionSort::Project);
    cx.update(|_, cx| lay_out_sessions_in(SESSIONS_IN_EXPLORER, cx));
    assert_eq!(
        sort(cx),
        SessionSort::Priority,
        "React's grouping in its layout"
    );
    assert!(drawn(cx, "rail-sessions-header").is_none());
    assert!(
        drawn(cx, "tab-sessions").is_some(),
        "Explorer mode has the Sessions tab"
    );
    assert!(drawn(cx, "tab-history").is_some(), "and the History tab");
    assert_eq!(
        workspace.read_with(cx, |workspace, _| workspace.sidebar),
        Sidebar::Sessions,
        "leaving the rail shows the list where it moved"
    );
    let row = drawn(cx, "rail-session-priority-Plan the trip").expect("the session row");
    let rail = workspace.read_with(cx, |workspace, _| workspace.layout.rail_width);
    assert!(
        row.left() >= gpui::px(rail),
        "the row sits in the Sessions column"
    );
    cx.update(|_, cx| lay_out_sessions_in(SESSIONS_IN_RAIL, cx));
    assert!(drawn(cx, "rail-sessions-header").is_some());
    assert_eq!(
        workspace.read_with(cx, |workspace, _| workspace.sidebar),
        Sidebar::Explorer,
        "the panel never shows a Sessions tab in rail mode"
    );
}

#[gpui::test]
fn a_project_header_click_only_folds_and_its_menu_offers_appearance(cx: &mut TestAppContext) {
    cx.update(minicode_ui::locator::start_locating);
    let (workspace, cx, _data) = open(cx);
    cx.update(|_, cx| {
        cx.set_global(minicode_files::desktop_os::DesktopOs {
            copy_file: std::sync::Arc::new(|_| Ok(())),
            list_editors: std::sync::Arc::new(Vec::new),
            open_editor: std::sync::Arc::new(|_, _| Ok(())),
        })
    });
    let runtime = minicode_connection::runtime().expect("isolated test runtime");
    workspace.update(cx, |workspace, cx| {
        workspace.machine = Some(crate::machine::Machine {
            machines: cx.new(|_| {
                minicode_connection::machines::Machines::new(
                    runtime.handle().clone(),
                    crate::app::client_options(),
                )
            }),
            id: minicode_connection::machines::MachineId::local(),
        });
        workspace.set_session_sort(SessionSort::Project, cx);
    });
    let header = drawn(cx, "rail-header-project:/work/p").expect("the project header");
    let shown = |cx: &mut VisualTestContext| {
        drawn(cx, "rail-session-project:/work/p-Plan the trip").is_some()
    };
    assert!(shown(cx));
    assert!(
        drawn(cx, "rail-header-project:/work/p-open").is_none(),
        "the header has no hover Open project button"
    );
    let opened = |workspace: &Workspace| workspace.decks.active_id().map(str::to_owned);
    let before = workspace.read_with(cx, |workspace, _| opened(workspace));
    cx.simulate_click(header.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(!shown(cx), "a click folds the project");
    assert_eq!(
        workspace.read_with(cx, |workspace, _| opened(workspace)),
        before,
        "folding opens nothing"
    );
    cx.simulate_click(header.center(), Modifiers::none());
    cx.run_until_parked();
    assert!(shown(cx), "a second click unfolds it");
    cx.simulate_mouse_down(header.center(), gpui::MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
    assert!(labelled(cx, "Appearance"));
    assert!(!labelled(cx, "Open project"));
    assert!(!labelled(cx, "Notification settings…"));
}

#[test]
fn the_four_explorer_tabs_fit_the_default_panel_with_whole_labels() {
    use gpui::PlatformTextSystem;
    let text = gpui_apple::AppleTextSystem::new();
    text.add_fonts(vec![std::borrow::Cow::Borrowed(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../crates/ui/tests/fixtures/inter-latin-opsz-normal.ttf"
    )))])
    .expect("the labels measure with the shared Inter test font");
    let mut context = TestAppContext::build_with_text_system(
        gpui::TestDispatcher::new(0),
        None,
        std::sync::Arc::new(text),
    );
    let (workspace, cx, _data) = open(&mut context);
    cx.update(|_, cx| lay_out_sessions_in(SESSIONS_IN_EXPLORER, cx));
    let labels = [
        "tab-sessions-label",
        "tab-explorer-label",
        "tab-changes-label",
        "tab-history-label",
    ];
    let widths = |cx: &mut VisualTestContext| {
        labels.map(|label| drawn(cx, label).unwrap_or_else(|| panic!("{label} is drawn")))
    };
    assert_eq!(
        workspace.read_with(cx, |workspace, _| workspace.layout.width),
        super::layout::DEFAULT_WIDTH
    );
    let default = widths(cx);
    for label in default {
        assert!(
            label.size.height >= gpui::px(12. * minicode_ui::type_scale::LABEL_LEADING),
            "the label's line box holds its descenders: {label:?}"
        );
    }
    workspace.update(cx, |workspace, cx| {
        workspace.layout.width = super::layout::MAX_WIDTH;
        cx.notify();
    });
    let wide = widths(cx);
    for (index, label) in labels.iter().enumerate() {
        assert_eq!(
            default[index].size.width, wide[index].size.width,
            "{label} is not truncated at the default width"
        );
    }
}

pub(super) fn two_long_projects(workspace: &gpui::Entity<Workspace>, cx: &mut VisualTestContext) {
    workspace.update(cx, |workspace, cx| {
        let project = |id: &str| crate::sessions::ProjectRef {
            id: id.into(),
            cwd: format!("/work/{id}"),
            listed: true,
            look: crate::sessions::ProjectLook::default(),
        };
        workspace
            .sessions
            .set_projects(None, vec![project("p"), project("q")]);
        let seed = workspace.sessions.rows().next().expect("a row").clone();
        for index in 0..40 {
            let mut row = seed.clone();
            row.id = format!("long-{index}");
            row.title = row.id.clone();
            let id = if index < 20 { "p" } else { "q" };
            row.project_id = id.into();
            row.cwd = format!("/work/{id}");
            workspace
                .sessions
                .apply_event(
                    id,
                    minicode_connection::minicode_protocol::sessions::SessionsListEvent::Upsert {
                        session: Box::new(row),
                    },
                )
                .expect("row");
        }
        workspace.set_session_sort(SessionSort::Project, cx)
    });
}

fn sticky_never_leaves_the_list(workspace: &gpui::Entity<Workspace>, cx: &mut VisualTestContext) {
    let headers = workspace.read_with(cx, |workspace, _| {
        workspace
            .rail_items
            .iter()
            .enumerate()
            .filter(|(_, item)| matches!(item.key, crate::rail::RailKey::Header(_)))
            .map(|(index, _)| index)
            .collect::<Vec<_>>()
    });
    assert!(headers.len() >= 2, "two project groups: {headers:?}");
    let mut pushed = 0;
    let before = headers[1] - 1;
    let scroll = |cx: &mut VisualTestContext, offset: f32| {
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.rail.state().scroll_to(gpui::ListOffset {
                item_ix: before,
                offset_in_item: gpui::px(offset),
            });
            window.refresh();
            cx.notify();
        });
        cx.run_until_parked();
    };
    scroll(cx, 0.);
    let height = workspace
        .read_with(cx, |workspace, _| {
            workspace.rail.state().bounds_for_item(before)
        })
        .expect("the row above the next group")
        .size
        .height;
    for left in [4., 12., 20., 28.] {
        scroll(cx, f32::from(height) - left);
        let sticky = drawn(cx, "sticky-session-heading").expect("a sticky heading");
        let list = drawn(cx, "rail-session-list").expect("the list");
        if sticky.top() >= list.top() {
            continue;
        }
        pushed += 1;
        let shown = cx
            .update(|window, _| minicode_ui::a11y::Tree::read(window))
            .expect("the reader tree")
            .measurements()
            .into_iter()
            .filter(|control| {
                control.bounds[1] as f32 >= f32::from(sticky.top()) - 1.
                    && control.bounds[0] as f32 >= f32::from(sticky.left()) - 1.
                    && (control.bounds[1] + control.bounds[3]) as f32
                        <= f32::from(sticky.bottom()) + 1.
            })
            .collect::<Vec<_>>();
        assert!(
            !shown.is_empty(),
            "the sticky heading is read at {sticky:?}"
        );
        for control in shown {
            assert!(
                control.clip[1] as f32 >= f32::from(list.top()) - 0.5,
                "the pushed heading is clipped under the list's top edge: {control:?} above {list:?}"
            );
        }
    }
    assert!(pushed > 0, "the next group pushes the sticky heading up");
}

#[gpui::test]
fn a_pushed_sticky_project_heading_stays_under_the_list_top_in_both_layouts(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, _data) = open(cx);
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(560.)));
    cx.simulate_a11y_activation();
    two_long_projects(&workspace, cx);
    sticky_never_leaves_the_list(&workspace, cx);
    cx.update(|_, cx| lay_out_sessions_in(SESSIONS_IN_EXPLORER, cx));
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Project, cx)
    });
    sticky_never_leaves_the_list(&workspace, cx);
}
