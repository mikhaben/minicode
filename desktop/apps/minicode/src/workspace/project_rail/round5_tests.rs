use super::*;
use crate::sessions::Feed;
use crate::workspace::narrow::tests::{listed, open};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use minicode_app_client::rules::navigator::SessionSort;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::Topic;
use minicode_connection::minicode_protocol::organization::PinsView;
use serde_json::json;

fn snapshot<T: Topic>(data: T::Snapshot) -> Result<Step<T>, String> {
    Ok(Step::Snapshot {
        data,
        cursor: "2".into(),
    })
}

pub(in crate::workspace) fn two_projects(
    cx: &mut TestAppContext,
) -> (Entity<Workspace>, &mut VisualTestContext, tempfile::TempDir) {
    let (workspace, cx, data) = open(cx);
    let summary = |id: &str, updated_at: i64| {
        json!({
            "id": id, "projectId": "q", "revision": 1, "status": "idle", "createdAt": 0,
            "updatedAt": updated_at, "title": id, "harness": "claude", "cwd": "/work/q",
            "model": "", "runtimeMode": "supervised"
        })
    };
    let world = vec![
        Feed::Projects {
            env: None,
            step: snapshot(
                serde_json::from_value(json!([
                    { "id": "p", "cwd": "/work/p", "name": "p" },
                    { "id": "q", "cwd": "/work/q", "name": "q" }
                ]))
                .expect("projects"),
            ),
        },
        Feed::Sessions {
            project_id: "q".into(),
            step: snapshot(
                serde_json::from_value(json!([summary("Ship the docs", 3)])).expect("sessions"),
            ),
        },
        Feed::Folders {
            project_id: "q".into(),
            step: snapshot(
                serde_json::from_value(json!({ "revision": 1, "folders": [] })).expect("folders"),
            ),
        },
        Feed::Pins {
            project_id: "q".into(),
            step: snapshot(PinsView {
                project_id: "q".into(),
                session_ids: Vec::new(),
            }),
        },
    ];
    workspace.update(cx, |workspace, cx| {
        for item in world {
            workspace.apply(item, cx);
        }
        workspace.set_session_sort(SessionSort::Project, cx);
    });
    cx.run_until_parked();
    (workspace, cx, data)
}

pub(super) fn located(
    cx: &mut VisualTestContext,
    id: &str,
) -> Option<minicode_ui::locator::Located> {
    cx.update(|window, cx| {
        minicode_ui::locator::start_locating(cx);
        let frame = minicode_ui::locator::fresh_frame(window, cx);
        minicode_ui::locator::find(&frame, &minicode_ui::locator::Find::Id(id.into()), None)
            .cloned()
    })
}

fn press(cx: &mut VisualTestContext, id: &str) {
    let found = located(cx, id).unwrap_or_else(|| panic!("{id} is drawn"));
    cx.simulate_click(found.bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

fn fold_label(cx: &mut VisualTestContext) -> Option<String> {
    located(cx, "fold-projects").map(|found| found.label.to_string())
}

#[gpui::test]
fn collapse_all_folds_every_project_and_then_expands_them_all(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = two_projects(cx);
    assert_eq!(
        listed(&workspace, cx),
        ["Plan the trip", "Weekly sync", "Ship the docs"]
    );
    let button = located(cx, "fold-projects").expect("Collapse all sits in the Projects header");
    let header = cx
        .debug_bounds("rail-sessions-header")
        .expect("the Projects header");
    let filter = located(cx, "filter-sessions").expect("Filter sessions");
    assert!(
        button.bounds.right() <= filter.bounds.left(),
        "Collapse all sits left of Filter and Sort: {:?} {:?}",
        button.bounds,
        filter.bounds
    );
    assert!(header.contains(&button.bounds.center()));
    assert_eq!(fold_label(cx).as_deref(), Some(crate::rail::COLLAPSE_ALL));
    press(cx, "fold-projects");
    assert!(
        listed(&workspace, cx).is_empty(),
        "every project group folds"
    );
    assert_eq!(fold_label(cx).as_deref(), Some(crate::rail::EXPAND_ALL));
    press(cx, "fold-projects");
    assert_eq!(
        listed(&workspace, cx),
        ["Plan the trip", "Weekly sync", "Ship the docs"],
        "Expand all opens every project group"
    );
    assert_eq!(fold_label(cx).as_deref(), Some(crate::rail::COLLAPSE_ALL));
}

#[gpui::test]
fn collapse_all_collapses_the_rest_when_one_project_is_still_open(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = two_projects(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.toggle_section("project:/work/p", cx)
    });
    cx.run_until_parked();
    assert_eq!(listed(&workspace, cx), ["Ship the docs"]);
    assert_eq!(fold_label(cx).as_deref(), Some(crate::rail::COLLAPSE_ALL));
    press(cx, "fold-projects");
    assert!(listed(&workspace, cx).is_empty());
}

#[gpui::test]
fn collapse_all_shows_only_while_sessions_are_grouped_by_project(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = two_projects(cx);
    assert!(located(cx, "fold-projects").is_some());
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Priority, cx)
    });
    cx.run_until_parked();
    assert!(
        located(cx, "fold-projects").is_none(),
        "Priority has no project groups to fold"
    );
}

#[gpui::test]
fn the_collapsed_docked_column_heads_its_project_groups_with_collapse_all(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = two_projects(cx);
    workspace.update(cx, |workspace, cx| workspace.toggle_project_rail(cx));
    cx.run_until_parked();
    let button = located(cx, "fold-projects").expect("the docked column has Collapse all");
    let icons = cx.debug_bounds("compact-rail").expect("the icon rail");
    assert!(button.bounds.left() >= icons.right());
    press(cx, "fold-projects");
    assert!(listed(&workspace, cx).is_empty());
}

fn headers(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<String> {
    workspace.read_with(cx, |workspace, _| {
        workspace
            .rail_items
            .iter()
            .filter_map(|item| match (&item.key, &item.item) {
                (
                    crate::rail::RailKey::Header(section),
                    crate::rail::Item::Header {
                        kind: crate::rail::SectionKind::Project { .. },
                        ..
                    },
                ) => Some(section.clone()),
                _ => None,
            })
            .collect()
    })
}

fn header_bounds(cx: &mut VisualTestContext, section: &str) -> gpui::Bounds<gpui::Pixels> {
    let selector = format!("rail-header-{section}");
    minicode_launch::testing::render_frame(cx);
    cx.debug_bounds(selector.clone().leak())
        .unwrap_or_else(|| panic!("{selector} is drawn"))
}

fn drag_header(cx: &mut VisualTestContext, section: &str, to: gpui::Point<gpui::Pixels>) {
    let from = header_bounds(cx, section).center();
    let none = Modifiers::none();
    cx.simulate_mouse_down(from, gpui::MouseButton::Left, none);
    cx.simulate_mouse_move(
        from + gpui::point(gpui::px(0.), gpui::px(6.)),
        gpui::MouseButton::Left,
        none,
    );
    cx.run_until_parked();
    for _ in 0..2 {
        cx.simulate_mouse_move(to, gpui::MouseButton::Left, none);
        cx.run_until_parked();
    }
    assert!(
        cx.read(|cx| cx.has_active_drag()),
        "the header starts a real drag"
    );
    cx.simulate_mouse_up(to, gpui::MouseButton::Left, none);
    cx.run_until_parked();
}

fn saved_order(data: &tempfile::TempDir) -> Vec<String> {
    crate::workspace::project_rail::read_paths(
        crate::device::DeviceSettings::load(data.path()).get(RAIL_ORDER),
    )
}

#[gpui::test]
fn collapsed_projects_drag_into_a_new_order_that_both_lists_keep(cx: &mut TestAppContext) {
    let (workspace, cx, data) = two_projects(cx);
    press(cx, "fold-projects");
    assert_eq!(
        headers(&workspace, cx),
        ["project:/work/p", "project:/work/q"]
    );
    let above = header_bounds(cx, "project:/work/p").top() + gpui::px(2.);
    let point = gpui::point(header_bounds(cx, "project:/work/p").center().x, above);
    drag_header(cx, "project:/work/q", point);
    assert_eq!(
        headers(&workspace, cx),
        ["project:/work/q", "project:/work/p"],
        "the dropped project moves above the other"
    );
    assert_eq!(saved_order(&data), ["/work/q", "/work/p"]);
    let rail = workspace.read_with(cx, |workspace, cx| workspace.rail_model(cx));
    assert_eq!(
        rail.projects
            .iter()
            .map(|project| project.path.as_str())
            .collect::<Vec<_>>(),
        ["/work/q", "/work/p"],
        "Explorer mode's project list reads the same saved order"
    );
}

#[gpui::test]
fn an_open_project_drags_below_the_next_one(cx: &mut TestAppContext) {
    let (workspace, cx, data) = two_projects(cx);
    let below = header_bounds(cx, "project:/work/q").bottom() + gpui::px(20.);
    let point = gpui::point(header_bounds(cx, "project:/work/q").center().x, below);
    drag_header(cx, "project:/work/p", point);
    assert_eq!(
        headers(&workspace, cx),
        ["project:/work/q", "project:/work/p"]
    );
    assert_eq!(
        listed(&workspace, cx),
        ["Ship the docs", "Plan the trip", "Weekly sync"],
        "the sessions move with their project"
    );
    assert_eq!(saved_order(&data), ["/work/q", "/work/p"]);
}
