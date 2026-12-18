use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};
use minicode_app_client::rules::navigator::SessionSort;
use minicode_ui::reorder::MAKE_ROOM;
use serde_json::{Value, json};

use super::*;
use crate::workspace::narrow::tests::{listed, open};

fn row(
    id: &str,
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> gpui::Bounds<Pixels> {
    let key = workspace.read_with(cx, |workspace, _| {
        workspace
            .rail_items
            .iter()
            .find(|item| matches!(&item.key, RailKey::Session { id: own, .. } if own == id))
            .expect("a listed session")
            .key
            .clone()
    });
    let selector = crate::rail::selector(&key);
    minicode_launch::testing::render_frame(cx);
    cx.debug_bounds(selector.leak())
        .unwrap_or_else(|| panic!("session {id:?} is drawn"))
}

pub(super) fn start_drag(
    source: &str,
    target: &str,
    after: bool,
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> Point<Pixels> {
    let from = row(source, workspace, cx).center();
    let bounds = row(target, workspace, cx);
    let to = point(
        bounds.center().x,
        if after {
            bounds.bottom() - px(2.)
        } else {
            bounds.top() + px(2.)
        },
    );
    let none = Modifiers::none();
    cx.simulate_mouse_down(from, MouseButton::Left, none);
    cx.simulate_mouse_move(from + point(px(0.), px(6.)), MouseButton::Left, none);
    cx.run_until_parked();
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    cx.run_until_parked();
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    cx.run_until_parked();
    assert!(
        cx.read(|cx| cx.has_active_drag()),
        "the pointer starts a real drag"
    );
    to
}

fn settle(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(MAKE_ROOM.duration);
    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
}

pub(super) fn drag(
    source: &str,
    target: &str,
    after: bool,
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) {
    let to = start_drag(source, target, after, workspace, cx);
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    settle(cx);
}

pub(super) fn by_project(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Project, cx)
    });
    cx.run_until_parked();
}

#[gpui::test]
fn dragging_a_session_inside_its_project_band_reorders_without_creating_a_folder(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, data) = open(cx);
    by_project(&workspace, cx);
    assert_eq!(listed(&workspace, cx), ["Plan the trip", "Weekly sync"]);
    let to = start_drag("Plan the trip", "Weekly sync", true, &workspace, cx);
    workspace.read_with(cx, |workspace, cx| {
        let target = workspace
            .rail_items
            .iter()
            .find(|item| matches!(&item.item, Item::Session(card) if card.id == "Weekly sync"))
            .expect("drop target");
        let source = workspace
            .rail_items
            .iter()
            .find(|item| matches!(&item.item, Item::Session(card) if card.id == "Plan the trip"))
            .expect("source");
        assert_eq!(workspace.dragging.slot(), Some((0, 1)));
        assert!(
            workspace.dragging.aim_of(&target.key) < 0.,
            "the target makes room upward"
        );
        assert!(workspace.row_drag(source, cx).lifted);
    });
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    settle(cx);
    assert_eq!(listed(&workspace, cx), ["Weekly sync", "Plan the trip"]);
    workspace.read_with(cx, |workspace, _| {
        assert!(workspace.sessions.projects()[0].folders.is_empty());
    });
    let saved = crate::device::DeviceSettings::load(data.path());
    assert!(saved.get(session_order::SESSION_ORDER).is_some());
    let restarted = cx.new(|cx| Workspace::new(None, saved, None, None, false, cx));
    restarted.update(cx, |workspace, cx| {
        workspace.refresh_rail(cx);
        assert!(
            workspace
                .settings
                .get(session_order::SESSION_ORDER)
                .is_some(),
            "incomplete startup cannot prune saved order"
        );
        workspace.sessions.set_projects(
            None,
            vec![crate::sessions::ProjectRef {
                id: "p".into(),
                cwd: "/work/p".into(),
                listed: true,
                look: Default::default(),
            }],
        );
    });
    replace(
        &restarted,
        cx,
        vec![
            summary("Plan the trip", 2, json!({})),
            summary("Weekly sync", 1, json!({})),
        ],
    );
    assert_eq!(listed(&restarted, cx), ["Weekly sync", "Plan the trip"]);
}

pub(super) fn summary(id: &str, updated: i64, extra: Value) -> Value {
    let mut row = json!({
        "id": id, "projectId": "p", "revision": 1, "status": "idle", "createdAt": updated,
        "updatedAt": updated, "title": id, "harness": "claude", "cwd": "/work/p",
        "model": "", "runtimeMode": "supervised"
    });
    row.as_object_mut()
        .expect("row")
        .extend(extra.as_object().expect("fields").clone());
    row
}

#[gpui::test]
fn machine_group_drag_order_is_saved_under_the_repository_and_survives_refresh(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, data) = open(cx);
    by_project(&workspace, cx);
    replace(&workspace, cx, vec![summary("a", 200, json!({}))]);
    workspace.update(cx, |workspace, cx| {
        workspace.sessions.set_projects(
            Some("studio"),
            vec![crate::sessions::ProjectRef {
                id: "remote".into(),
                cwd: "remote://studio/work/p".into(),
                listed: true,
                look: Default::default(),
            }],
        );
        for path in ["/work/p", "remote://studio/work/p"] {
            workspace
                .sessions
                .repository_keys
                .insert(path.into(), "host/team/repo".into());
        }
        workspace
            .sessions
            .apply_snapshot(
                "remote",
                serde_json::from_value(json!([summary(
                    "b",
                    100,
                    json!({"projectId":"remote", "cwd":"remote://studio/work/p"})
                )]))
                .expect("rows"),
            )
            .expect("remote snapshot");
        workspace
            .sessions
            .apply_folders("remote", Default::default())
            .expect("folders");
        workspace
            .sessions
            .apply_pins("remote", Default::default())
            .expect("pins");
        assert!(
            workspace.sessions.is_loaded(),
            "pruning must run in this regression"
        );
        workspace.refresh_rail(cx);
    });
    cx.run_until_parked();
    assert_eq!(listed(&workspace, cx), ["a", "b"]);
    drag("a", "b", true, &workspace, cx);
    assert_eq!(listed(&workspace, cx), ["b", "a"]);
    workspace.update(cx, |workspace, cx| workspace.refresh_rail(cx));
    assert_eq!(listed(&workspace, cx), ["b", "a"]);
    let saved = crate::device::DeviceSettings::load(data.path());
    let value: Value = serde_json::from_str(
        saved
            .get(session_order::SESSION_ORDER)
            .expect("saved order"),
    )
    .expect("json");
    assert!(value.get("[\"repository\",\"host/team/repo\"]").is_some());
    workspace.update(cx, |workspace, cx| {
        let keys = std::mem::take(&mut workspace.sessions.repository_keys);
        workspace.refresh_rail(cx);
        assert_eq!(
            workspace.settings.get(session_order::SESSION_ORDER),
            saved.get(session_order::SESSION_ORDER),
            "a keyless catalog cannot erase saved repository row order"
        );
        workspace.sessions.repository_keys = keys;
        workspace.refresh_rail(cx);
    });
    assert_eq!(listed(&workspace, cx), ["b", "a"]);
}

pub(super) fn replace(workspace: &Entity<Workspace>, cx: &mut VisualTestContext, rows: Vec<Value>) {
    workspace.update(cx, |workspace, cx| {
        workspace
            .sessions
            .apply_snapshot("p", serde_json::from_value(json!(rows)).expect("sessions"))
            .expect("snapshot");
        workspace.work_holds.clear();
        workspace.refresh_rail(cx);
        if let Some(held) = &mut workspace.held {
            while let Some(due) = held.next_deadline_ms() {
                held.advance(due);
            }
        }
        workspace.refresh_rail(cx);
        cx.notify();
    });
    cx.run_until_parked();
}

#[gpui::test]
fn manual_places_keep_status_bands_and_return_when_a_session_returns_to_its_band(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, _data) = open(cx);
    by_project(&workspace, cx);
    let world = |running| {
        vec![
            summary(
                "a",
                300,
                json!({"status": if running {"running"} else {"idle"}}),
            ),
            summary("b", 200, json!({})),
            summary("work-a", 100, json!({"status": "running"})),
            summary("work-b", 90, json!({"status": "running"})),
            summary("needs", 80, json!({"needsInput": true})),
            summary(
                "done",
                70,
                json!({"latestTurn": {"runId": "run", "state": "settled"}}),
            ),
        ]
    };
    replace(&workspace, cx, world(false));
    assert_eq!(
        listed(&workspace, cx),
        ["needs", "work-a", "work-b", "a", "b", "done"]
    );
    drag("a", "b", true, &workspace, cx);
    drag("work-a", "work-b", true, &workspace, cx);
    assert_eq!(
        listed(&workspace, cx),
        ["needs", "work-b", "work-a", "b", "a", "done"]
    );
    replace(&workspace, cx, world(true));
    assert_eq!(
        listed(&workspace, cx),
        ["needs", "a", "work-b", "work-a", "b", "done"]
    );
    replace(&workspace, cx, world(false));
    assert_eq!(
        listed(&workspace, cx),
        ["needs", "work-b", "work-a", "b", "a", "done"]
    );
}

#[gpui::test]
fn a_session_cannot_drop_across_status_bands_or_project_groups(cx: &mut TestAppContext) {
    let (workspace, cx, data) = open(cx);
    by_project(&workspace, cx);
    replace(
        &workspace,
        cx,
        vec![
            summary("idle", 2, json!({})),
            summary("working", 1, json!({"status":"running"})),
        ],
    );
    for (source, target) in [("idle", "working"), ("working", "idle")] {
        let before = listed(&workspace, cx);
        let to = start_drag(source, target, true, &workspace, cx);
        workspace.read_with(cx, |workspace, _| {
            assert!(
                workspace
                    .rail_items
                    .iter()
                    .all(|item| workspace.dragging.aim_of(&item.key) == 0.)
            )
        });
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        settle(cx);
        assert_eq!(listed(&workspace, cx), before);
    }
    workspace.update(cx, |workspace, cx| {
        workspace.sessions.set_projects(
            None,
            ["p", "q"]
                .map(|id| crate::sessions::ProjectRef {
                    id: id.into(),
                    cwd: format!("/work/{id}"),
                    listed: true,
                    look: Default::default(),
                })
                .to_vec(),
        );
        workspace
            .sessions
            .apply_snapshot(
                "q",
                serde_json::from_value(json!([summary(
                    "other",
                    1,
                    json!({"projectId":"q", "cwd":"/work/q"})
                )]))
                .expect("other sessions"),
            )
            .expect("other snapshot");
        workspace.refresh_rail(cx);
        cx.notify();
    });
    cx.run_until_parked();
    let before = listed(&workspace, cx);
    let to = start_drag("idle", "other", true, &workspace, cx);
    workspace.read_with(cx, |workspace, _| {
        assert!(
            workspace
                .rail_items
                .iter()
                .all(|item| workspace.dragging.aim_of(&item.key) == 0.)
        )
    });
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    settle(cx);
    assert_eq!(listed(&workspace, cx), before);
    assert!(
        crate::device::DeviceSettings::load(data.path())
            .get(session_order::SESSION_ORDER)
            .is_none()
    );
    workspace.read_with(cx, |workspace, _| {
        assert!(
            workspace
                .sessions
                .projects()
                .iter()
                .all(|project| project.folders.is_empty())
        )
    });
}

#[gpui::test]
fn holding_command_names_a_folder_target_and_releasing_it_returns_to_reordering(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, data) = open(cx);
    by_project(&workspace, cx);
    let from = row("Plan the trip", &workspace, cx).center();
    let to = row("Weekly sync", &workspace, cx).center();
    let none = Modifiers::none();
    cx.simulate_mouse_down(from, MouseButton::Left, none);
    cx.simulate_mouse_move(from + point(px(0.), px(6.)), MouseButton::Left, none);
    cx.run_until_parked();
    cx.simulate_mouse_move(to, MouseButton::Left, none);
    cx.run_until_parked();
    workspace.read_with(cx, |workspace, _| {
        assert_eq!(workspace.dragging.mode(), Some(Mode::Reorder));
        assert_eq!(workspace.dragging.over(), None);
        assert_eq!(
            workspace.dragging.slot(),
            Some((0, 1)),
            "a plain drag reorders"
        );
    });
    cx.simulate_modifiers_change(Modifiers::command());
    cx.run_until_parked();
    workspace.read_with(cx, |workspace, _| {
        assert_eq!(workspace.dragging.mode(), Some(Mode::Folder));
        assert_eq!(
            workspace.dragging.over(),
            Some(ListDrop::Session("Weekly sync".into())),
            "with the key held the session under the pointer is the folder target"
        );
        assert_eq!(
            workspace.dragging.slot(),
            Some((0, 0)),
            "rows stop making room"
        );
        let target = workspace
            .rail_items
            .iter()
            .find(|item| matches!(&item.item, Item::Session(card) if card.id == "Weekly sync"))
            .expect("the target row");
        assert_eq!(workspace.dragging.aim_of(&target.key), 0.);
    });
    cx.simulate_modifiers_change(none);
    cx.run_until_parked();
    workspace.read_with(cx, |workspace, _| {
        assert_eq!(workspace.dragging.mode(), Some(Mode::Reorder));
        assert_eq!(workspace.dragging.over(), None);
        assert_eq!(workspace.dragging.slot(), Some((0, 1)));
    });
    cx.simulate_mouse_up(to, MouseButton::Left, none);
    cx.run_until_parked();
    settle(cx);
    assert_eq!(listed(&workspace, cx), ["Weekly sync", "Plan the trip"]);
    workspace.read_with(cx, |workspace, _| {
        assert!(
            workspace.sessions.projects()[0].folders.is_empty(),
            "a drop without the key never makes a folder"
        );
    });
    assert!(
        crate::device::DeviceSettings::load(data.path())
            .get(session_order::SESSION_ORDER)
            .is_some()
    );
}

#[gpui::test]
fn a_drop_with_command_held_makes_a_folder_of_both_sessions(cx: &mut TestAppContext) {
    let (workspace, cx, data) = open(cx);
    by_project(&workspace, cx);
    let machine = crate::workspace::tests::unconnected_machine(cx);
    workspace.update(cx, |workspace, _| workspace.machine = Some(machine));
    let from = row("Plan the trip", &workspace, cx).center();
    let to = row("Weekly sync", &workspace, cx).center();
    let command = Modifiers::command();
    cx.simulate_mouse_down(from, MouseButton::Left, command);
    cx.simulate_mouse_move(from + point(px(0.), px(6.)), MouseButton::Left, command);
    cx.run_until_parked();
    cx.simulate_mouse_move(to, MouseButton::Left, command);
    cx.run_until_parked();
    workspace.read_with(cx, |workspace, cx| {
        assert_eq!(workspace.dragging.mode(), Some(Mode::Folder));
        let target = workspace
            .rail_items
            .iter()
            .find(|item| matches!(&item.item, Item::Session(card) if card.id == "Weekly sync"))
            .expect("the target row");
        assert!(
            workspace.row_drag(target, cx).target,
            "the target row lights up"
        );
    });
    minicode_launch::testing::render_frame(cx);
    cx.simulate_mouse_up(to, MouseButton::Left, command);
    workspace.read_with(cx, |workspace, cx| {
        assert!(!workspace.dragging.is_lifting());
        assert!(workspace.problems.is_empty(), "{:?}", workspace.problems);
        assert_eq!(
            workspace.cards.action_keys(cx),
            ["save-folders-p"],
            "the drop makes the folder on the machine, which this test cannot reach"
        );
    });
    assert!(
        crate::device::DeviceSettings::load(data.path())
            .get(session_order::SESSION_ORDER)
            .is_none()
    );
}

#[gpui::test]
fn arrivals_keep_recency_slots_priority_sort_ignores_manual_order_and_deleted_sessions_are_pruned(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, data) = open(cx);
    by_project(&workspace, cx);
    let world = || {
        vec![
            summary("a", 300, json!({})),
            summary("b", 200, json!({})),
            summary("c", 100, json!({})),
        ]
    };
    replace(&workspace, cx, world());
    drag("a", "c", true, &workspace, cx);
    assert_eq!(listed(&workspace, cx), ["b", "c", "a"]);
    let mut arrival = world();
    arrival.push(summary("new", 250, json!({})));
    replace(&workspace, cx, arrival);
    assert_eq!(listed(&workspace, cx), ["new", "b", "c", "a"]);
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Priority, cx)
    });
    cx.run_until_parked();
    assert_eq!(listed(&workspace, cx), ["a", "new", "b", "c"]);
    by_project(&workspace, cx);
    replace(
        &workspace,
        cx,
        vec![summary("b", 200, json!({})), summary("c", 100, json!({}))],
    );
    let saved = crate::device::DeviceSettings::load(data.path());
    let stored: Value = serde_json::from_str(
        saved
            .get(session_order::SESSION_ORDER)
            .expect("saved order"),
    )
    .expect("order");
    assert_eq!(stored, json!({}));
}

#[gpui::test]
fn escape_cancels_a_session_reorder_without_saving(cx: &mut TestAppContext) {
    let (workspace, cx, data) = open(cx);
    by_project(&workspace, cx);
    let to = start_drag("Plan the trip", "Weekly sync", true, &workspace, cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    settle(cx);
    assert!(!cx.read(|cx| cx.has_active_drag()));
    workspace.read_with(cx, |workspace, _| assert!(!workspace.dragging.is_lifting()));
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    settle(cx);
    assert_eq!(listed(&workspace, cx), ["Plan the trip", "Weekly sync"]);
    assert!(
        crate::device::DeviceSettings::load(data.path())
            .get(session_order::SESSION_ORDER)
            .is_none()
    );
}

#[gpui::test]
fn an_unpinned_drag_leaves_pinned_rows_and_filtered_ranks_intact(cx: &mut TestAppContext) {
    use minicode_app_client::rules::session_filters::SessionSidebarFilters;
    use minicode_connection::minicode_protocol::HarnessId;

    let (workspace, cx, data) = open(cx);
    by_project(&workspace, cx);
    replace(
        &workspace,
        cx,
        vec![
            summary("pin", 400, json!({})),
            summary("a", 300, json!({})),
            summary("b", 200, json!({"harness":"codex"})),
            summary("c", 100, json!({})),
        ],
    );
    workspace.update(cx, |workspace, cx| {
        workspace
            .sessions
            .apply_pins(
                "p",
                minicode_connection::minicode_protocol::organization::PinsView {
                    project_id: "p".into(),
                    session_ids: vec!["pin".into()],
                },
            )
            .expect("pins");
        workspace.refresh_rail(cx);
        cx.notify();
    });
    cx.run_until_parked();
    let to = start_drag("a", "c", true, &workspace, cx);
    workspace.read_with(cx, |workspace, cx| {
        let pinned = workspace
            .rail_items
            .iter()
            .find(|item| matches!(&item.item, Item::Session(card) if card.id == "pin"))
            .expect("pinned row");
        assert_eq!(
            workspace.dragging.aim_of(&pinned.key),
            0.,
            "the pinned row is outside the band and never makes room"
        );
        assert!(!workspace.row_drag(pinned, cx).lifted);
        assert_eq!(workspace.dragging.slot(), Some((0, 2)));
    });
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    settle(cx);
    assert_eq!(listed(&workspace, cx), ["pin", "b", "c", "a"]);
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_filters(
            SessionSidebarFilters {
                hidden_harnesses: vec![HarnessId::new("codex")],
                ..Default::default()
            },
            cx,
        )
    });
    cx.run_until_parked();
    drag("a", "c", false, &workspace, cx);
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_filters(Default::default(), cx)
    });
    cx.run_until_parked();
    assert_eq!(listed(&workspace, cx), ["pin", "b", "a", "c"]);
    let saved = crate::device::DeviceSettings::load(data.path());
    let stored: Value =
        serde_json::from_str(saved.get(session_order::SESSION_ORDER).expect("order"))
            .expect("JSON");
    assert_eq!(
        stored,
        json!({"/work/p": {"a": {"sortsAt": 101.0, "activityAt": 300}}})
    );
}

fn by_priority_with_other_project(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    workspace.update(cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Priority, cx);
        workspace.sessions.set_projects(
            None,
            ["p", "q"]
                .map(|id| crate::sessions::ProjectRef {
                    id: id.into(),
                    cwd: format!("/work/{id}"),
                    listed: true,
                    look: Default::default(),
                })
                .to_vec(),
        );
        workspace
            .sessions
            .apply_snapshot(
                "q",
                serde_json::from_value(json!([summary(
                    "other",
                    150,
                    json!({"projectId":"q", "cwd":"/work/q"})
                )]))
                .expect("other sessions"),
            )
            .expect("other snapshot");
    });
    replace(
        workspace,
        cx,
        vec![
            summary("a", 300, json!({})),
            summary("b", 200, json!({})),
            summary("working", 100, json!({"status": "running"})),
        ],
    );
}

#[gpui::test]
fn priority_groups_reorder_by_hand_across_projects_and_keep_the_order(cx: &mut TestAppContext) {
    let (workspace, cx, data) = open(cx);
    by_priority_with_other_project(&workspace, cx);
    assert_eq!(listed(&workspace, cx), ["working", "a", "b", "other"]);
    drag("a", "b", true, &workspace, cx);
    assert_eq!(listed(&workspace, cx), ["working", "b", "a", "other"]);
    drag("other", "b", false, &workspace, cx);
    assert_eq!(
        listed(&workspace, cx),
        ["working", "other", "b", "a"],
        "a session of another project moves inside the same Idle group"
    );
    workspace.read_with(cx, |workspace, _| {
        assert!(
            workspace
                .sessions
                .projects()
                .iter()
                .all(|project| project.folders.is_empty())
        )
    });
    let saved = crate::device::DeviceSettings::load(data.path());
    let stored: Value = serde_json::from_str(
        saved
            .get(session_order::SESSION_ORDER)
            .expect("saved order"),
    )
    .expect("order");
    assert_eq!(
        stored,
        json!({"*": {
            "a": {"sortsAt": 175.0, "activityAt": 300},
            "other": {"sortsAt": 201.0, "activityAt": 150}
        }})
    );
    by_project(&workspace, cx);
    assert_eq!(
        listed(&workspace, cx),
        ["working", "a", "b", "other"],
        "the Priority order leaves project groups alone"
    );
}

#[gpui::test]
fn a_priority_drag_stays_inside_its_group_and_never_makes_a_folder(cx: &mut TestAppContext) {
    let (workspace, cx, data) = open(cx);
    by_priority_with_other_project(&workspace, cx);
    let before = listed(&workspace, cx);
    for (source, target) in [("a", "working"), ("working", "b")] {
        let to = start_drag(source, target, true, &workspace, cx);
        workspace.read_with(cx, |workspace, _| {
            assert!(
                workspace
                    .rail_items
                    .iter()
                    .all(|item| workspace.dragging.aim_of(&item.key) == 0.),
                "{source} makes no room in another group: {:?}",
                workspace
                    .rail_items
                    .iter()
                    .map(|item| (item.key.clone(), workspace.dragging.aim_of(&item.key)))
                    .filter(|(_, aim)| *aim != 0.)
                    .collect::<Vec<_>>()
            )
        });
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
        settle(cx);
        assert_eq!(listed(&workspace, cx), before);
    }
    let from = row("a", &workspace, cx).center();
    let to = row("b", &workspace, cx).center();
    let command = Modifiers::command();
    cx.simulate_mouse_down(from, MouseButton::Left, command);
    cx.simulate_mouse_move(from + point(px(0.), px(6.)), MouseButton::Left, command);
    cx.run_until_parked();
    cx.simulate_mouse_move(to, MouseButton::Left, command);
    cx.run_until_parked();
    cx.simulate_mouse_move(to, MouseButton::Left, command);
    cx.run_until_parked();
    workspace.read_with(cx, |workspace, _| {
        assert_eq!(
            workspace.dragging.mode(),
            Some(Mode::Reorder),
            "the key is ignored in Priority"
        );
        assert_eq!(workspace.dragging.over(), None);
        assert_eq!(workspace.dragging.slot(), Some((0, 1)));
    });
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    settle(cx);
    cx.simulate_mouse_up(to, MouseButton::Left, command);
    cx.run_until_parked();
    settle(cx);
    assert_eq!(listed(&workspace, cx), before);
    workspace.read_with(cx, |workspace, _| {
        assert!(
            workspace
                .sessions
                .projects()
                .iter()
                .all(|project| project.folders.is_empty()),
            "dropping onto a session in Priority does not group them into a folder"
        )
    });
    assert!(
        crate::device::DeviceSettings::load(data.path())
            .get(session_order::SESSION_ORDER)
            .is_none()
    );
}

fn saved_order(data: &tempfile::TempDir) -> Option<String> {
    crate::device::DeviceSettings::load(data.path())
        .get(session_order::SESSION_ORDER)
        .map(str::to_owned)
}

#[gpui::test]
fn a_drag_in_idle_saves_only_the_dragged_session_and_leaves_the_others_to_recency(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, data) = open(cx);
    let world = |c_updated| {
        vec![
            summary("a", 300, json!({})),
            summary("b", 200, json!({})),
            summary("c", c_updated, json!({})),
        ]
    };
    replace(&workspace, cx, world(100));
    assert_eq!(listed(&workspace, cx), ["a", "b", "c"]);
    drag("a", "b", true, &workspace, cx);
    assert_eq!(listed(&workspace, cx), ["b", "a", "c"]);
    let stored: Value =
        serde_json::from_str(&saved_order(&data).expect("saved order")).expect("JSON");
    assert_eq!(
        stored,
        json!({"/work/p": {"a": {"sortsAt": 150.0, "activityAt": 300}}})
    );
    replace(&workspace, cx, world(1000));
    assert_eq!(
        listed(&workspace, cx),
        ["c", "b", "a"],
        "another session's activity lifts it above the dragged one, which keeps its spot"
    );
}

#[gpui::test]
fn a_dragged_session_keeps_its_spot_until_its_own_next_activity(cx: &mut TestAppContext) {
    let (workspace, cx, data) = open(cx);
    let world = |a_updated| {
        vec![
            summary("a", a_updated, json!({})),
            summary("b", 200, json!({})),
            summary("c", 100, json!({})),
        ]
    };
    replace(&workspace, cx, world(300));
    drag("a", "c", true, &workspace, cx);
    assert_eq!(listed(&workspace, cx), ["b", "c", "a"]);
    workspace.update(cx, |workspace, cx| workspace.refresh_rail(cx));
    assert_eq!(listed(&workspace, cx), ["b", "c", "a"]);
    replace(&workspace, cx, world(500));
    assert_eq!(
        listed(&workspace, cx),
        ["a", "b", "c"],
        "its next activity ends the manual spot"
    );
    replace(&workspace, cx, world(500));
    let stored: Value =
        serde_json::from_str(&saved_order(&data).expect("saved order")).expect("JSON");
    assert_eq!(stored, json!({}), "the spent position is pruned");
}

#[gpui::test]
fn an_order_saved_in_the_whole_group_format_is_ignored_and_left_unwritten(cx: &mut TestAppContext) {
    let old = r#"{"*":{"3":["c","b","a"]},"/work/p":{"3":["c","b","a"]}}"#;
    let (workspace, cx, data) = open(cx);
    workspace.update(cx, |workspace, _| {
        workspace
            .settings
            .set(session_order::SESSION_ORDER, old)
            .expect("seeded");
        workspace.projects.session_order = SessionOrder::load(&workspace.settings);
    });
    for sort in [SessionSort::Priority, SessionSort::Project] {
        workspace.update(cx, |workspace, cx| workspace.set_session_sort(sort, cx));
        replace(
            &workspace,
            cx,
            vec![
                summary("a", 300, json!({})),
                summary("b", 200, json!({})),
                summary("c", 100, json!({})),
            ],
        );
        assert_eq!(listed(&workspace, cx), ["a", "b", "c"], "{sort:?}");
    }
    assert_eq!(
        saved_order(&data).as_deref(),
        Some(old),
        "reading and pruning never rewrite the old value"
    );
}

fn minutes_ago(now: i64, minutes: i64) -> i64 {
    now - minutes * 60_000
}

#[gpui::test]
fn a_session_dropped_among_older_rows_holds_there_until_its_next_activity_then_rises_to_the_top(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, _data) = open(cx);
    let now = crate::workspace::unix_ms();
    let world = |live_at| {
        vec![
            summary("live", live_at, json!({})),
            summary("recent", minutes_ago(now, 5), json!({})),
            summary("52m", minutes_ago(now, 52), json!({})),
            summary("70m", minutes_ago(now, 70), json!({})),
        ]
    };
    replace(&workspace, cx, world(minutes_ago(now, 2)));
    assert_eq!(listed(&workspace, cx), ["live", "recent", "52m", "70m"]);
    drag("live", "52m", true, &workspace, cx);
    assert_eq!(listed(&workspace, cx), ["recent", "52m", "live", "70m"]);
    replace(&workspace, cx, world(minutes_ago(now, 2)));
    assert_eq!(listed(&workspace, cx), ["recent", "52m", "live", "70m"]);
    replace(&workspace, cx, world(now));
    assert_eq!(
        listed(&workspace, cx),
        ["live", "recent", "52m", "70m"],
        "its next activity releases the spot and puts it first"
    );
}

#[gpui::test]
fn activity_that_arrives_during_a_drag_does_not_release_the_dropped_spot(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = open(cx);
    let now = crate::workspace::unix_ms();
    let world = |dragged_at| {
        vec![
            summary("dragged", dragged_at, json!({})),
            summary("52m", minutes_ago(now, 52), json!({})),
            summary("70m", minutes_ago(now, 70), json!({})),
        ]
    };
    replace(&workspace, cx, world(minutes_ago(now, 1)));
    let to = start_drag("dragged", "52m", true, &workspace, cx);
    workspace.update(cx, |workspace, _| {
        workspace
            .sessions
            .apply_snapshot(
                "p",
                serde_json::from_value(json!(world(now))).expect("sessions"),
            )
            .expect("snapshot");
    });
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    settle(cx);
    replace(&workspace, cx, world(now));
    assert_eq!(
        listed(&workspace, cx),
        ["52m", "dragged", "70m"],
        "the drop holds past activity it arrived with"
    );
    replace(&workspace, cx, world(now + 1));
    assert_eq!(listed(&workspace, cx), ["dragged", "52m", "70m"]);
}
