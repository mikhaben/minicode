use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};
use minicode_app_client::rules::navigator::SessionSort;
use minicode_ui::reorder::MAKE_ROOM;
use serde_json::json;

use super::*;
use crate::workspace::narrow::tests::{listed, open};

fn key_of(id: &str, workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> RailKey {
    workspace.read_with(cx, |workspace, _| {
        workspace
            .rail_items
            .iter()
            .find(|item| matches!(&item.key, RailKey::Session { id: own, .. } if own == id))
            .expect("a listed session")
            .key
            .clone()
    })
}

fn top(selector: &str, cx: &mut VisualTestContext) -> f32 {
    minicode_launch::testing::render_frame(cx);
    f32::from(
        cx.debug_bounds(selector.to_owned().leak())
            .unwrap_or_else(|| panic!("{selector} is drawn"))
            .top(),
    )
}

fn bounds(selector: &str, cx: &mut VisualTestContext) -> gpui::Bounds<Pixels> {
    minicode_launch::testing::render_frame(cx);
    cx.debug_bounds(selector.to_owned().leak())
        .unwrap_or_else(|| panic!("{selector} is drawn"))
}

fn redraw_after(cx: &mut VisualTestContext, elapsed: std::time::Duration) {
    cx.executor().advance_clock(elapsed);
    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
}

fn three_sessions(
    cx: &mut TestAppContext,
) -> (Entity<Workspace>, &mut VisualTestContext, tempfile::TempDir) {
    let (workspace, cx, data) = open(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Project, cx);
        let summary = |id: &str, updated: i64| {
            json!({"id": id, "projectId": "p", "revision": 1, "status": "idle", "createdAt": 0,
                "updatedAt": updated, "title": id, "harness": "claude", "cwd": "/work/p",
                "model": "", "runtimeMode": "supervised"})
        };
        workspace
            .sessions
            .apply_snapshot(
                "p",
                serde_json::from_value(json!([summary("a", 3), summary("b", 2), summary("c", 1)]))
                    .expect("summaries"),
            )
            .expect("project p");
        workspace.refresh_rail(cx);
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(listed(&workspace, cx), ["a", "b", "c"]);
    (workspace, cx, data)
}

fn lift(
    source: &str,
    to: gpui::Point<Pixels>,
    modifiers: Modifiers,
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) {
    let from = bounds(&crate::rail::selector(&key_of(source, workspace, cx)), cx).center();
    cx.simulate_mouse_down(from, MouseButton::Left, modifiers);
    cx.simulate_mouse_move(from + point(px(0.), px(6.)), MouseButton::Left, modifiers);
    cx.run_until_parked();
    cx.simulate_mouse_move(to, MouseButton::Left, modifiers);
    cx.run_until_parked();
    assert!(cx.read(|cx| cx.has_active_drag()), "a real drag starts");
    minicode_launch::testing::render_frame(cx);
}

#[gpui::test]
fn rows_make_room_with_an_eased_gap_and_the_dropped_row_settles_into_it(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = three_sessions(cx);
    let (a, b, c) = (
        crate::rail::selector(&key_of("a", &workspace, cx)),
        crate::rail::selector(&key_of("b", &workspace, cx)),
        crate::rail::selector(&key_of("c", &workspace, cx)),
    );
    let (a_rest, b_rest, c_rest) = (top(&a, cx), top(&b, cx), top(&c, cx));
    let a_height = f32::from(bounds(&a, cx).size.height) + 1.;
    let hold = f32::from(bounds(&a, cx).center().y) + 6. - a_rest;
    let over_c = bounds(&c, cx).center();
    lift("a", over_c, Modifiers::none(), &workspace, cx);
    workspace.read_with(cx, |workspace, _| {
        assert_eq!(workspace.dragging.slot(), Some((0, 2)));
    });
    assert!(
        cx.debug_bounds("lifted-session").is_some(),
        "the lifted row rides the pointer"
    );
    assert!(
        (top(&b, cx) - b_rest).abs() < 0.5,
        "b starts moving from rest: {}",
        top(&b, cx)
    );
    redraw_after(cx, MAKE_ROOM.duration / 4);
    let quarter = b_rest - top(&b, cx);
    let eased = a_height * MAKE_ROOM.ease.at(0.25);
    assert!(
        quarter > 0.5 && quarter < a_height && (quarter - eased).abs() < a_height * 0.2,
        "a quarter in, b moved {quarter} of {a_height}; the curve says {eased}"
    );
    redraw_after(cx, MAKE_ROOM.duration);
    assert!(
        (top(&b, cx) - a_rest).abs() < 0.5 && (top(&c, cx) - b_rest).abs() < 0.5,
        "b and c made room in a's slot: {} {}",
        top(&b, cx),
        top(&c, cx)
    );
    assert!(
        (top(&a, cx) - c_rest).abs() < 0.5,
        "the dimmed placeholder waits in c's old slot: {}",
        top(&a, cx)
    );
    cx.simulate_mouse_up(over_c, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(listed(&workspace, cx), ["b", "c", "a"]);
    let held = f32::from(over_c.y) - hold;
    assert!(
        (top(&a, cx) - held).abs() < 0.5,
        "a settles from where it was held ({held}): {}",
        top(&a, cx)
    );
    assert!(cx.debug_bounds("lifted-session").is_none());
    redraw_after(cx, MAKE_ROOM.duration);
    assert!(
        (top(&a, cx) - c_rest).abs() < 0.5 && (top(&b, cx) - a_rest).abs() < 0.5,
        "every row rests in the new order: a {} b {}",
        top(&a, cx),
        top(&b, cx)
    );
    workspace.read_with(cx, |workspace, _| {
        assert!(!workspace.dragging.is_lifting() && !workspace.dragging.is_settling());
    });
}

#[gpui::test]
fn escape_flies_the_lifted_row_home_and_the_gap_closes(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = three_sessions(cx);
    let (a, b) = (
        crate::rail::selector(&key_of("a", &workspace, cx)),
        crate::rail::selector(&key_of("b", &workspace, cx)),
    );
    let (a_rest, b_rest) = (top(&a, cx), top(&b, cx));
    let hold = f32::from(bounds(&a, cx).center().y) + 6. - a_rest;
    let over_c = bounds(&crate::rail::selector(&key_of("c", &workspace, cx)), cx).center();
    lift("a", over_c, Modifiers::none(), &workspace, cx);
    redraw_after(cx, MAKE_ROOM.duration);
    assert!((top(&b, cx) - a_rest).abs() < 0.5);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!cx.read(|cx| cx.has_active_drag()));
    let held = f32::from(over_c.y) - hold;
    assert!(
        (top(&a, cx) - held).abs() < 0.5,
        "a starts home from the held spot {held}: {}",
        top(&a, cx)
    );
    redraw_after(cx, MAKE_ROOM.duration);
    assert!((top(&a, cx) - a_rest).abs() < 0.5 && (top(&b, cx) - b_rest).abs() < 0.5);
    cx.simulate_mouse_up(over_c, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(listed(&workspace, cx), ["a", "b", "c"]);
}

#[gpui::test]
fn a_drop_outside_the_list_cancels_the_lift(cx: &mut TestAppContext) {
    let (workspace, cx, data) = three_sessions(cx);
    let over_c = bounds(&crate::rail::selector(&key_of("c", &workspace, cx)), cx).center();
    lift("a", over_c, Modifiers::none(), &workspace, cx);
    let outside = point(px(900.), over_c.y);
    cx.simulate_mouse_move(outside, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_mouse_up(outside, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(listed(&workspace, cx), ["a", "b", "c"]);
    assert!(
        crate::device::DeviceSettings::load(data.path())
            .get(session_order::SESSION_ORDER)
            .is_none()
    );
    redraw_after(cx, MAKE_ROOM.duration);
    workspace.read_with(cx, |workspace, _| {
        assert!(!workspace.dragging.is_lifting() && !workspace.dragging.is_settling());
    });
}

#[gpui::test]
fn holding_command_over_a_folder_lights_it_and_the_drop_joins_it(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = three_sessions(cx);
    workspace.update(cx, |workspace, cx| {
        workspace
            .sessions
            .apply_folders(
                "p",
                serde_json::from_value(json!({"revision":1,"folders":[
                    {"id":"f","projectId":"p","name":"Folder","collapsed":false,"sort":0,"sessionIds":["c"]}
                ]}))
                .expect("synthetic folders"),
            )
            .expect("listed project");
        workspace.refresh_rail(cx);
        cx.notify();
    });
    cx.run_until_parked();
    let machine = crate::workspace::tests::unconnected_machine(cx);
    workspace.update(cx, |workspace, _| workspace.machine = Some(machine));
    let header = crate::rail::selector(&RailKey::Header("folder:/work/p:f".into()));
    let over_header = bounds(&header, cx).center();
    lift("a", over_header, Modifiers::command(), &workspace, cx);
    workspace.read_with(cx, |workspace, cx| {
        assert_eq!(workspace.dragging.mode(), Some(Mode::Folder));
        assert_eq!(
            workspace.dragging.over(),
            Some(ListDrop::Folder("f".into()))
        );
        let header = workspace
            .rail_items
            .iter()
            .find(|item| item.key == RailKey::Header("folder:/work/p:f".into()))
            .expect("the folder header");
        assert!(
            workspace.row_drag(header, cx).target,
            "the folder lights up as the target"
        );
        assert!(
            workspace
                .rail_items
                .iter()
                .all(|item| workspace.dragging.aim_of(&item.key) == 0.),
            "nothing makes room in folder mode"
        );
    });
    cx.simulate_mouse_up(over_header, MouseButton::Left, Modifiers::command());
    workspace.read_with(cx, |workspace, cx| {
        assert!(!workspace.dragging.is_lifting());
        assert!(workspace.problems.is_empty(), "{:?}", workspace.problems);
        assert_eq!(
            workspace.cards.action_keys(cx),
            ["save-folders-p"],
            "the drop files the session on the machine, which this test cannot reach"
        );
    });
}

fn located(cx: &mut VisualTestContext, id: &str) -> gpui::Bounds<Pixels> {
    minicode_launch::testing::locate(cx, &minicode_ui::locator::Find::Id(id.into()), None)
        .unwrap_or_else(|| panic!("{id} is drawn"))
        .bounds
}

#[gpui::test]
fn lateral_pointer_travel_keeps_the_lifted_session_in_its_column(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = three_sessions(cx);
    let source = bounds(&crate::rail::selector(&key_of("b", &workspace, cx)), cx);
    let last = bounds(&crate::rail::selector(&key_of("c", &workspace, cx)), cx);
    let right = point(source.right() + source.size.width, last.center().y);
    let left = point(px(0.), last.center().y);
    lift("b", right, Modifiers::none(), &workspace, cx);
    assert_eq!(bounds("lifted-session", cx).left(), source.left());
    cx.simulate_mouse_move(left, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(bounds("lifted-session", cx).left(), source.left());
    cx.simulate_mouse_up(left, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(listed(&workspace, cx), ["a", "c", "b"]);
}

#[gpui::test]
fn a_session_dragged_into_the_nav_stays_in_its_band(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = three_sessions(cx);
    cx.update(|_, cx| minicode_ui::locator::start_locating(cx));
    let (a, b) = (
        crate::rail::selector(&key_of("a", &workspace, cx)),
        crate::rail::selector(&key_of("b", &workspace, cx)),
    );
    let header = crate::rail::selector(&RailKey::Header("project:/work/p".into()));
    let (a_rest, b_rest, header_rest) = (top(&a, cx), top(&b, cx), top(&header, cx));
    let new = located(cx, "rail-new");
    let inbox = located(cx, "rail-inbox");
    assert!(new.bottom() < px(a_rest), "the nav sits above the sessions");
    let over_new = new.center();
    lift("b", over_new, Modifiers::none(), &workspace, cx);
    let ghost = bounds("lifted-session", cx);
    assert!(
        (f32::from(ghost.top()) - a_rest).abs() < 0.5,
        "the ghost stops at the band's top row: {:?} vs {a_rest}",
        ghost.top()
    );
    workspace.read_with(cx, |workspace, _| {
        assert_eq!(workspace.dragging.slot(), Some((1, 0)));
        let header = RailKey::Header("project:/work/p".into());
        assert_eq!(
            workspace.dragging.aim_of(&header),
            0.,
            "the project header never makes room"
        );
    });
    redraw_after(cx, MAKE_ROOM.duration);
    assert_eq!(located(cx, "rail-new"), new, "New never moves");
    assert_eq!(located(cx, "rail-inbox"), inbox, "Inbox never moves");
    assert!(
        (top(&header, cx) - header_rest).abs() < 0.5,
        "the project header never moves"
    );
    assert!((top(&a, cx) - b_rest).abs() < 0.5, "a made room below");
    cx.simulate_mouse_up(over_new, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(listed(&workspace, cx), ["b", "a", "c"]);
    assert!(
        (top(&b, cx) - a_rest).abs() < 0.5,
        "b lands from the band's top, never from the nav: {}",
        top(&b, cx)
    );
    redraw_after(cx, MAKE_ROOM.duration);
    assert_eq!(located(cx, "rail-new"), new);
    assert!((top(&b, cx) - a_rest).abs() < 0.5 && (top(&a, cx) - b_rest).abs() < 0.5);
}

#[gpui::test]
fn a_session_dragged_above_the_docked_column_stops_at_its_first_drawn_row(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = three_sessions(cx);
    workspace.update(cx, |workspace, cx| workspace.toggle_project_rail(cx));
    cx.run_until_parked();
    let a = crate::rail::selector(&key_of("a", &workspace, cx));
    let a_bounds = bounds(&a, cx);
    let a_rest = f32::from(a_bounds.top());
    let list = bounds("rail-session-list", cx);
    assert!(
        a_bounds.top() > list.top(),
        "the docked column pads its first row: {a_bounds:?} in {list:?}"
    );
    let above = point(a_bounds.center().x, a_bounds.top() + px(2.));
    lift("b", above, Modifiers::none(), &workspace, cx);
    let ghost = bounds("lifted-session", cx);
    assert!(
        (f32::from(ghost.top()) - a_rest).abs() < 0.5,
        "the ghost stops at the first row as drawn: {:?} vs {a_rest}",
        ghost.top()
    );
    workspace.read_with(cx, |workspace, _| {
        assert_eq!(workspace.dragging.slot(), Some((1, 0)));
    });
    cx.simulate_mouse_up(above, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(listed(&workspace, cx), ["b", "a", "c"]);
    assert!(
        (top(&crate::rail::selector(&key_of("b", &workspace, cx)), cx) - a_rest).abs() < 0.5,
        "b lands from the first drawn row"
    );
    redraw_after(cx, MAKE_ROOM.duration);
}

#[gpui::test]
fn a_project_group_lifts_by_its_header_and_the_rows_below_make_room_for_the_whole_group(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, data) = crate::workspace::project_rail::round5_tests::two_projects(cx);
    let (p, q) = (
        crate::rail::selector(&RailKey::Header("project:/work/p".into())),
        crate::rail::selector(&RailKey::Header("project:/work/q".into())),
    );
    let plan = crate::rail::selector(&key_of("Plan the trip", &workspace, cx));
    let ship = crate::rail::selector(&key_of("Ship the docs", &workspace, cx));
    let (p_rest, q_rest, plan_rest, ship_rest) =
        (top(&p, cx), top(&q, cx), top(&plan, cx), top(&ship, cx));
    let q_height = workspace.read_with(cx, |workspace, _| {
        let ship = workspace
            .rail_items
            .iter()
            .position(
                |item| matches!(&item.key, RailKey::Session { id, .. } if id == "Ship the docs"),
            )
            .expect("the listed row");
        f32::from(
            workspace
                .rail
                .state()
                .bounds_for_item(ship)
                .expect("a drawn row")
                .bottom(),
        ) - q_rest
    });
    let original = bounds(&q, cx);
    let from = original.center();
    let to = point(original.right() + original.size.width, px(p_rest + 2.));
    let none = Modifiers::none();
    cx.simulate_mouse_down(from, MouseButton::Left, none);
    cx.simulate_mouse_move(from + point(px(0.), px(6.)), MouseButton::Left, none);
    cx.run_until_parked();
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    cx.run_until_parked();
    assert_eq!(bounds("lifted-header", cx).left(), original.left());
    workspace.read_with(cx, |workspace, _| {
        assert_eq!(workspace.dragging.slot(), Some((1, 0)));
        let plan_key = RailKey::Session {
            section: "project:/work/p".into(),
            id: "Plan the trip".into(),
        };
        assert!(
            (workspace.dragging.aim_of(&plan_key) - q_height).abs() < 0.5,
            "p's rows make room for the whole q group: {}",
            workspace.dragging.aim_of(&plan_key)
        );
    });
    redraw_after(cx, MAKE_ROOM.duration);
    assert!(
        (top(&p, cx) - (p_rest + q_height)).abs() < 0.5
            && (top(&plan, cx) - (plan_rest + q_height)).abs() < 0.5,
        "p and its sessions moved down together: {} {}",
        top(&p, cx),
        top(&plan, cx)
    );
    let inside = point(from.x, to.y);
    cx.simulate_mouse_move(inside, MouseButton::Left, none);
    cx.simulate_mouse_up(inside, MouseButton::Left, none);
    cx.run_until_parked();
    assert!(
        (top(&q, cx) - p_rest).abs() < 0.5,
        "q lands from the band's top, above which its ghost never went: {} vs {p_rest}",
        top(&q, cx)
    );
    redraw_after(cx, MAKE_ROOM.duration);
    assert_eq!(
        listed(&workspace, cx),
        ["Ship the docs", "Plan the trip", "Weekly sync"]
    );
    assert!(
        (top(&q, cx) - p_rest).abs() < 0.5
            && (top(&ship, cx) - (ship_rest - (q_rest - p_rest))).abs() < 0.5,
        "q's group rests at the top: {} {}",
        top(&q, cx),
        top(&ship, cx)
    );
    assert_eq!(
        crate::workspace::project_rail::read_paths(
            crate::device::DeviceSettings::load(data.path())
                .get(crate::workspace::project_rail::RAIL_ORDER)
        ),
        ["/work/q", "/work/p"]
    );
}

#[gpui::test]
fn reduced_motion_puts_rows_in_place_at_once(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = three_sessions(cx);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    let (a, b) = (
        crate::rail::selector(&key_of("a", &workspace, cx)),
        crate::rail::selector(&key_of("b", &workspace, cx)),
    );
    let a_rest = top(&a, cx);
    let over_c = bounds(&crate::rail::selector(&key_of("c", &workspace, cx)), cx).center();
    lift("a", over_c, Modifiers::none(), &workspace, cx);
    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
    assert!(
        (top(&b, cx) - a_rest).abs() < 0.5,
        "b jumps into a's slot: {}",
        top(&b, cx)
    );
    cx.simulate_mouse_up(over_c, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(listed(&workspace, cx), ["b", "c", "a"]);
    workspace.read_with(cx, |workspace, _| {
        assert!(
            !workspace.dragging.is_settling(),
            "nothing is left to animate"
        );
    });
}

#[gpui::test]
fn machine_repository_headers_drag_and_persist_without_any_previously_saved_group_keys(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, data) = crate::workspace::project_rail::round5_tests::two_projects(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.projects.order.clear();
        workspace.sessions.set_projects(Some("studio"), ["p", "q"].map(|name| crate::sessions::ProjectRef {
            id: format!("remote-{name}"), cwd: format!("remote://studio/work/{name}"), listed: true, look: Default::default(),
        }).to_vec());
        for name in ["p", "q"] {
            let remote = format!("remote-{name}");
            let cwd = format!("remote://studio/work/{name}");
            for path in [format!("/work/{name}"), cwd.clone()] {
                workspace.sessions.repository_keys.insert(path, format!("host/team/{name}"));
            }
            workspace.sessions.apply_snapshot(&remote, serde_json::from_value(json!([{
                "id":remote,"projectId":remote,"revision":1,"status":"idle","createdAt":0,"updatedAt":1,
                "title":name,"harness":"claude","cwd":cwd,"model":"","runtimeMode":"supervised"
            }])).expect("rows")).expect("snapshot");
        }
        workspace.refresh_rail(cx);
    });
    cx.run_until_parked();
    let p_key = "project:[\"repository\",\"host/team/p\"]";
    let q_key = "project:[\"repository\",\"host/team/q\"]";
    let p = crate::rail::selector(&RailKey::Header(p_key.into()));
    let q = crate::rail::selector(&RailKey::Header(q_key.into()));
    let from = bounds(&q, cx).center();
    let to = point(from.x, bounds(&p, cx).top() + px(2.));
    let none = Modifiers::none();
    cx.simulate_mouse_down(from, MouseButton::Left, none);
    cx.simulate_mouse_move(from + point(px(0.), px(6.)), MouseButton::Left, none);
    cx.run_until_parked();
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    cx.run_until_parked();
    assert!(cx.read(|cx| cx.has_active_drag()));
    cx.simulate_mouse_up(to, MouseButton::Left, none);
    cx.run_until_parked();
    redraw_after(cx, MAKE_ROOM.duration);
    workspace.update(cx, |workspace, cx| workspace.refresh_rail(cx));
    let headers = workspace.read_with(cx, |workspace, _| {
        workspace
            .rail_items
            .iter()
            .filter_map(|item| match &item.key {
                RailKey::Header(key) if key.starts_with("project:") => Some(key.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(headers, [q_key, p_key]);
    let saved = crate::device::DeviceSettings::load(data.path());
    let order = crate::workspace::project_rail::read_paths(
        saved.get(crate::workspace::project_rail::RAIL_ORDER),
    );
    assert!(
        order
            .iter()
            .position(|key| key == &q_key[8..])
            .expect("saved q")
            < order
                .iter()
                .position(|key| key == &p_key[8..])
                .expect("saved p")
    );
}
