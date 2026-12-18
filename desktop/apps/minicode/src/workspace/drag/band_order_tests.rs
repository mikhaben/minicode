use gpui::{Entity, TestAppContext, VisualTestContext};
use minicode_ui::reorder::{ENTER, GLIDE, ReorderMotion};
use serde_json::json;

use super::session_order_tests::{by_project, drag, replace, summary};
use crate::workspace::Workspace;
use crate::workspace::narrow::tests::{listed, open};

fn working(id: &str, updated: i64) -> serde_json::Value {
    summary(id, updated, json!({"status": "running"}))
}

fn streaming(id: &str, started: i64, updated: i64) -> serde_json::Value {
    summary(
        id,
        updated,
        json!({"status": "running", "createdAt": started}),
    )
}

#[gpui::test]
fn a_working_session_dropped_third_keeps_that_spot_while_it_keeps_working(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = open(cx);
    by_project(&workspace, cx);
    replace(
        &workspace,
        cx,
        vec![working("a", 300), working("b", 200), working("c", 100)],
    );
    assert_eq!(listed(&workspace, cx), ["a", "b", "c"]);
    drag("a", "c", true, &workspace, cx);
    assert_eq!(listed(&workspace, cx), ["b", "c", "a"]);
    replace(
        &workspace,
        cx,
        vec![
            streaming("a", 300, 400),
            streaming("b", 200, 410),
            streaming("c", 100, 420),
        ],
    );
    assert_eq!(
        listed(&workspace, cx),
        ["b", "c", "a"],
        "output in the Working group does not undo a drop"
    );
}

#[gpui::test]
fn a_neighbours_output_never_moves_a_dropped_working_session(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = open(cx);
    by_project(&workspace, cx);
    replace(
        &workspace,
        cx,
        vec![working("a", 300), working("b", 200), working("c", 100)],
    );
    drag("c", "b", false, &workspace, cx);
    assert_eq!(listed(&workspace, cx), ["a", "c", "b"]);
    replace(
        &workspace,
        cx,
        vec![
            working("a", 300),
            streaming("b", 200, 500),
            working("c", 100),
        ],
    );
    assert_eq!(
        listed(&workspace, cx),
        ["a", "c", "b"],
        "b's output keeps every Working row in place"
    );
}

#[gpui::test]
fn background_and_working_share_one_group_without_reordering(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = open(cx);
    by_project(&workspace, cx);
    let background = |id: &str, updated: i64| {
        summary(id, updated, json!({"status": "idle", "backgroundTasks": 1}))
    };
    replace(
        &workspace,
        cx,
        vec![working("a", 300), background("b", 200), working("c", 100)],
    );
    assert_eq!(listed(&workspace, cx), ["a", "b", "c"]);
    drag("a", "b", true, &workspace, cx);
    assert_eq!(listed(&workspace, cx), ["b", "a", "c"]);
    replace(
        &workspace,
        cx,
        vec![
            working("a", 300),
            working("b", 20 * 60_000),
            background("c", 100),
        ],
    );
    assert_eq!(
        listed(&workspace, cx),
        ["b", "a", "c"],
        "switching between Background and Working keeps every place"
    );
}

fn drawn_top(workspace: &Entity<Workspace>, cx: &mut VisualTestContext, id: &str) -> f32 {
    let selector = workspace.read_with(cx, |workspace, _| {
        let item = workspace
            .rail_items
            .iter()
            .find(|item| matches!(&item.item, crate::rail::Item::Session(card) if card.id == id))
            .expect("the row is listed");
        crate::rail::selector(&item.key)
    });
    let selector: &'static str = Box::leak(selector.into_boxed_str());
    f32::from(cx.debug_bounds(selector).expect("the row is drawn").top())
}

fn advance(workspace: &Entity<Workspace>, cx: &mut VisualTestContext, by: std::time::Duration) {
    cx.executor().advance_clock(by);
    workspace.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
}

#[gpui::test]
fn a_rail_row_that_starts_working_glides_to_the_top_raised_over_the_rows_it_passes(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, _data) = open(cx);
    by_project(&workspace, cx);
    workspace.update(cx, |workspace, _| {
        workspace.rail_motion = ReorderMotion::gliding()
    });
    let idle = |id: &str, at: i64| summary(id, at, json!({}));
    replace(
        &workspace,
        cx,
        vec![idle("a", 300), idle("b", 200), idle("c", 100)],
    );
    advance(&workspace, cx, ENTER.max(GLIDE));
    let (a, c) = (
        drawn_top(&workspace, cx, "a"),
        drawn_top(&workspace, cx, "c"),
    );
    replace(
        &workspace,
        cx,
        vec![idle("a", 300), idle("b", 200), working("c", 400)],
    );
    assert_eq!(listed(&workspace, cx), ["c", "a", "b"]);
    assert_eq!(drawn_top(&workspace, cx, "c"), c, "it starts where it was");
    let raised = |workspace: &Entity<Workspace>, cx: &mut VisualTestContext, id: &str| {
        workspace.read_with(cx, |workspace, _| {
            let item = workspace
                .rail_items
                .iter()
                .find(
                    |item| matches!(&item.item, crate::rail::Item::Session(card) if card.id == id),
                )
                .expect("the row is listed");
            workspace
                .rail_motion
                .lifted(&crate::rail::selector(&item.key))
        })
    };
    assert!(raised(&workspace, cx, "c"));
    assert!(!raised(&workspace, cx, "a"));
    advance(&workspace, cx, GLIDE);
    assert_eq!(drawn_top(&workspace, cx, "c"), a, "it lands at the top");
    assert!(!raised(&workspace, cx, "c"));
}
