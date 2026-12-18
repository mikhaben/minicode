use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext};
use minicode_app_client::rules::navigator::SessionSort;
use minicode_app_client::rules::session_filters::SessionSidebarFilters;
use minicode_connection::minicode_protocol::{HarnessId, organization::PinsView};
use serde_json::json;

use super::session_order_tests::{drag, replace, start_drag, summary};
use crate::workspace::Workspace;
use crate::workspace::narrow::tests::{listed, open};

fn set_sort(sort: SessionSort, workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    workspace.update(cx, |workspace, cx| workspace.set_session_sort(sort, cx));
    cx.run_until_parked();
}

fn pinned(ids: &[&str], workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    workspace.update(cx, |workspace, cx| {
        workspace
            .sessions
            .apply_pins(
                "p",
                PinsView {
                    project_id: "p".into(),
                    session_ids: ids.iter().map(|id| (*id).into()).collect(),
                },
            )
            .expect("pinned sessions");
        workspace.refresh_rail(cx);
        cx.notify();
    });
    cx.run_until_parked();
}

fn folder(ids: &[&str], workspace: &Entity<Workspace>, cx: &mut VisualTestContext) {
    folder_at_revision(ids, 1, workspace, cx);
}

fn folder_at_revision(
    ids: &[&str],
    revision: u64,
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) {
    workspace.update(cx, |workspace, cx| {
        workspace
            .sessions
            .apply_folders(
                "p",
                serde_json::from_value(json!({"revision":revision,"folders":[
                    {"id":"f","projectId":"p","name":"Folder","collapsed":false,"sort":0,"sessionIds":ids}
                ]}))
                .expect("synthetic folder"),
            )
            .expect("project folder");
        workspace.refresh_rail(cx);
        cx.notify();
    });
    cx.run_until_parked();
}

#[gpui::test]
fn a_project_folder_drag_does_not_save_using_a_newer_folder_snapshot(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = open(cx);
    set_sort(SessionSort::Project, &workspace, cx);
    replace(
        &workspace,
        cx,
        vec![
            summary("a", 300, json!({})),
            summary("b", 200, json!({})),
            summary("hidden", 400, json!({"harness":"codex"})),
        ],
    );
    folder(&["a", "b"], &workspace, cx);
    let machine = crate::workspace::tests::unconnected_machine(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.machine = Some(machine);
        workspace.set_session_filters(
            SessionSidebarFilters {
                hidden_harnesses: vec![HarnessId::new("codex")],
                ..Default::default()
            },
            cx,
        );
    });
    cx.run_until_parked();
    let to = start_drag("a", "b", true, &workspace, cx);
    folder_at_revision(&["hidden", "a", "b"], 2, &workspace, cx);
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    workspace.read_with(cx, |workspace, cx| {
        assert_eq!(workspace.cards.action_keys(cx), ["folder-order-changed-p"]);
        assert_eq!(
            workspace.sessions.projects()[0].folders[0].session_ids,
            ["hidden", "a", "b"]
        );
    });
}

#[gpui::test]
fn pinned_idle_sessions_lift_and_reorder_within_their_band(cx: &mut TestAppContext) {
    let (workspace, cx, data) = open(cx);
    set_sort(SessionSort::Priority, &workspace, cx);
    replace(
        &workspace,
        cx,
        vec![
            summary("outside", 500, json!({})),
            summary("a", 300, json!({})),
            summary("b", 200, json!({})),
            summary("working", 100, json!({"status":"running"})),
        ],
    );
    pinned(&["a", "b", "working"], &workspace, cx);
    assert_eq!(listed(&workspace, cx), ["working", "a", "b", "outside"]);
    drag("a", "b", true, &workspace, cx);
    assert_eq!(listed(&workspace, cx), ["working", "b", "a", "outside"]);
    workspace.update(cx, |workspace, cx| {
        workspace.projects.session_order =
            super::SessionOrder::load(&crate::device::DeviceSettings::load(data.path()));
        workspace.refresh_rail(cx);
    });
    assert_eq!(listed(&workspace, cx), ["working", "b", "a", "outside"]);
    replace(
        &workspace,
        cx,
        vec![
            summary("outside", 500, json!({})),
            summary("a", 600, json!({"status":"running"})),
            summary("b", 200, json!({})),
            summary("working", 100, json!({"status":"running"})),
        ],
    );
    assert_eq!(listed(&workspace, cx), ["a", "working", "b", "outside"]);
}

#[gpui::test]
fn priority_folder_members_follow_status_and_recency_before_manual_order(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = open(cx);
    set_sort(SessionSort::Priority, &workspace, cx);
    replace(
        &workspace,
        cx,
        vec![
            summary("outside", 500, json!({})),
            summary("a", 300, json!({})),
            summary("b", 200, json!({})),
            summary("working", 100, json!({"status":"running"})),
        ],
    );
    folder(&["a", "working", "b"], &workspace, cx);
    assert_eq!(listed(&workspace, cx), ["working", "a", "b", "outside"]);
    drag("a", "b", true, &workspace, cx);
    assert_eq!(listed(&workspace, cx), ["working", "b", "a", "outside"]);
    replace(
        &workspace,
        cx,
        vec![
            summary("outside", 500, json!({})),
            summary("a", 300, json!({})),
            summary("b", 200, json!({})),
            summary("working", 100, json!({"status":"running"})),
            summary("new", 400, json!({})),
        ],
    );
    folder(&["a", "working", "b", "new"], &workspace, cx);
    assert_eq!(
        listed(&workspace, cx),
        ["working", "new", "b", "a", "outside"]
    );
    set_sort(SessionSort::Project, &workspace, cx);
    assert_eq!(
        listed(&workspace, cx),
        ["working", "a", "b", "new", "outside"]
    );
    set_sort(SessionSort::Priority, &workspace, cx);
    replace(
        &workspace,
        cx,
        vec![
            summary("outside", 500, json!({})),
            summary("a", 600, json!({})),
            summary("b", 200, json!({})),
            summary("working", 100, json!({"status":"running"})),
            summary("new", 400, json!({})),
        ],
    );
    assert_eq!(
        listed(&workspace, cx),
        ["working", "a", "new", "b", "outside"]
    );
}

#[gpui::test]
fn project_folder_drag_only_lifts_among_visible_members_of_the_same_band(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = open(cx);
    set_sort(SessionSort::Project, &workspace, cx);
    replace(
        &workspace,
        cx,
        vec![
            summary("a", 300, json!({})),
            summary("b", 200, json!({})),
            summary("hidden", 400, json!({"harness":"codex"})),
            summary("working", 100, json!({"status":"running"})),
        ],
    );
    folder(&["b", "working", "hidden", "a"], &workspace, cx);
    assert_eq!(listed(&workspace, cx), ["working", "b", "hidden", "a"]);
    let machine = crate::workspace::tests::unconnected_machine(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.machine = Some(machine);
        workspace.set_session_filters(
            SessionSidebarFilters {
                hidden_harnesses: vec![HarnessId::new("codex")],
                ..Default::default()
            },
            cx,
        );
    });
    cx.run_until_parked();
    let to = start_drag("b", "a", true, &workspace, cx);
    workspace.read_with(cx, |workspace, _| {
        assert_eq!(workspace.dragging.slot(), Some((0, 1)));
    });
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    workspace.read_with(cx, |workspace, cx| {
        assert_eq!(workspace.cards.action_keys(cx), ["save-folders-p"]);
    });
}

#[test]
fn saving_a_project_folder_drag_preserves_hidden_and_other_band_slots() {
    let remote = crate::scope::Scope::of(r#"["studio","seed"]"#);
    let mut members = ["b", "working", "hidden", "a", "other"].map(|id| remote.id(id));
    let order = ["a", "b"].map(|id| remote.id(id));
    assert!(super::reorder_folder_members(&mut members, &order));
    assert_eq!(
        members,
        ["a", "working", "hidden", "b", "other"].map(|id| remote.id(id))
    );
}
