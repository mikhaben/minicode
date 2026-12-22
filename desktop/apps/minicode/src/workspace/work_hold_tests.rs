use std::time::Duration;

use gpui::{Entity, TestAppContext, VisualTestContext};
use minicode_app_client::rules::session_list::RowIndicatorKind;
use minicode_connection::minicode_protocol::sessions::SessionsListSnapshot;
use serde_json::{Value, json};

use super::Workspace;
use super::narrow::tests::open;
use super::tabs::TabActivity;
use crate::rail::Item;

const OWNERS_LONGEST_AGENT_PAUSE: Duration = Duration::from_millis(2607);
const PAST_EVERY_HOLD: Duration = Duration::from_secs(4);

fn session(id: &str, fields: Value) -> Value {
    let mut row = json!({
        "id": id, "projectId": "p", "revision": 1, "status": "idle", "createdAt": 1,
        "updatedAt": 100, "title": id, "harness": "claude", "cwd": "/work/p",
        "model": "", "runtimeMode": "supervised"
    });
    row.as_object_mut()
        .expect("a session")
        .extend(fields.as_object().expect("fields").clone());
    row
}

fn running(id: &str, started_at: i64) -> Value {
    session(
        id,
        json!({
            "status": "running",
            "latestTurn": { "runId": format!("{id}-{started_at}"), "state": "running", "startedAt": started_at }
        }),
    )
}

fn ended(id: &str, state: &str, started_at: i64, ended_at: i64) -> Value {
    session(
        id,
        json!({
            "latestTurn": {
                "runId": format!("{id}-{started_at}"), "state": state,
                "startedAt": started_at, "endedAt": ended_at
            }
        }),
    )
}

fn list(workspace: &Entity<Workspace>, cx: &mut VisualTestContext, rows: &[Value]) {
    let rows = serde_json::from_value(json!(rows)).expect("sessions");
    workspace.update(cx, |workspace, cx| {
        workspace
            .sessions
            .apply_snapshot("p", SessionsListSnapshot::List(rows))
            .expect("a session list");
        workspace.refresh_rail(cx);
        cx.notify();
    });
    cx.run_until_parked();
}

fn pass(time: Duration, cx: &mut VisualTestContext) {
    cx.executor().advance_clock(time);
    cx.run_until_parked();
}

fn rail(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> Vec<(String, RowIndicatorKind)> {
    workspace.read_with(cx, |workspace, _| {
        workspace
            .rail_items
            .iter()
            .filter_map(|item| match &item.item {
                Item::Session(card) => Some((card.id.clone(), card.indicator.kind)),
                _ => None,
            })
            .collect()
    })
}

fn rows<const N: usize>(rows: [(&str, RowIndicatorKind); N]) -> Vec<(String, RowIndicatorKind)> {
    rows.map(|(id, kind)| (id.to_owned(), kind)).to_vec()
}

#[gpui::test]
fn a_session_between_two_turns_shows_its_outcome_at_once_and_keeps_its_place(
    cx: &mut TestAppContext,
) {
    use RowIndicatorKind::{Failed, Unseen, Working};
    let (workspace, cx, _data) = open(cx);
    let (top, idle) = (running("top", 30), ended("idle", "settled", 1, 2));
    let lower = |kind| rows([("top", Working), ("lower", kind), ("idle", Unseen)]);
    let working = lower(Working);
    list(
        &workspace,
        cx,
        &[top.clone(), running("lower", 20), idle.clone()],
    );
    pass(PAST_EVERY_HOLD, cx);
    assert_eq!(rail(&workspace, cx), working);

    for (state, outcome, tab) in [
        ("settled", Unseen, TabActivity::Done),
        ("failed", Failed, TabActivity::Error),
    ] {
        list(
            &workspace,
            cx,
            &[top.clone(), ended("lower", state, 20, 40), idle.clone()],
        );
        let ended = lower(outcome);
        assert_eq!(rail(&workspace, cx), ended, "as the turn ends {state}");
        let shown = workspace.read_with(cx, |workspace, _| {
            workspace
                .tab_statuses()
                .session("lower", false)
                .expect("a tab")
                .1
        });
        assert_eq!(shown, tab, "its tab as the turn ends {state}");
        pass(OWNERS_LONGEST_AGENT_PAUSE, cx);
        assert_eq!(rail(&workspace, cx), ended, "before the next turn");
        list(
            &workspace,
            cx,
            &[top.clone(), running("lower", 50), idle.clone()],
        );
        assert_eq!(rail(&workspace, cx), working, "as the next turn starts");
        pass(PAST_EVERY_HOLD, cx);
        assert_eq!(rail(&workspace, cx), working, "well into the next turn");
    }
}

#[gpui::test]
fn a_finished_session_leaves_its_place_after_the_buffer_without_another_event(
    cx: &mut TestAppContext,
) {
    use RowIndicatorKind::{Failed, Unseen, Working};
    let (workspace, cx, _data) = open(cx);
    for (state, outcome, held, places) in [
        ("settled", Unseen, ["lower", "top"], ["top", "lower"]),
        ("failed", Failed, ["top", "lower"], ["lower", "top"]),
    ] {
        let lower_started = if held[0] == "lower" { 40 } else { 20 };
        list(
            &workspace,
            cx,
            &[running("top", 30), running("lower", lower_started)],
        );
        pass(PAST_EVERY_HOLD, cx);
        list(
            &workspace,
            cx,
            &[running("top", 30), ended("lower", state, lower_started, 50)],
        );
        let kind = |id| if id == "lower" { outcome } else { Working };
        pass(Duration::from_millis(2_999), cx);
        assert_eq!(
            rail(&workspace, cx),
            rows(held.map(|id| (id, kind(id)))),
            "{state} within the buffer"
        );
        pass(Duration::from_millis(1), cx);
        assert_eq!(
            rail(&workspace, cx),
            rows(places.map(|id| (id, kind(id)))),
            "{state}"
        );
    }
}

#[gpui::test]
fn a_session_that_needs_the_user_or_was_stopped_never_waits_for_the_buffer(
    cx: &mut TestAppContext,
) {
    use RowIndicatorKind::{Needs, Unseen, Working};
    let (workspace, cx, _data) = open(cx);
    let needs = session(
        "lower",
        json!({ "needsInput": true, "latestTurn": { "runId": "r", "state": "running", "startedAt": 20 } }),
    );
    let stopped = ended("lower", "stopped", 20, 40);
    for (next, shown) in [
        (needs, rows([("lower", Needs), ("top", Working)])),
        (stopped, rows([("top", Working), ("lower", Unseen)])),
    ] {
        for already_buffered in [false, true] {
            list(&workspace, cx, &[running("top", 30), running("lower", 20)]);
            pass(PAST_EVERY_HOLD, cx);
            if already_buffered {
                list(
                    &workspace,
                    cx,
                    &[running("top", 30), ended("lower", "settled", 20, 40)],
                );
                pass(Duration::from_secs(1), cx);
            }
            list(&workspace, cx, &[running("top", 30), next.clone()]);
            assert_eq!(rail(&workspace, cx), shown, "buffered {already_buffered}");
        }
    }
}

fn drawn_tab(id: &str, cx: &mut VisualTestContext) -> String {
    cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("an accessible window")
            .controls()
            .into_iter()
            .find(|control| control.name.starts_with(&format!("p · {id}")))
            .unwrap_or_else(|| panic!("no drawn tab names {id}"))
            .name
            .clone()
    })
}

#[gpui::test]
fn the_drawn_tab_follows_a_finished_turn_an_open_question_and_a_limit(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = open(cx);
    cx.simulate_a11y_activation();
    list(&workspace, cx, &[running("top", 30), running("lower", 20)]);
    workspace.update(cx, |workspace, cx| {
        workspace.decks.open_agent("lower");
        workspace.decks.open_agent("top");
        workspace.refresh_rail(cx);
        cx.notify();
    });
    pass(PAST_EVERY_HOLD, cx);
    assert_eq!(drawn_tab("lower", cx), "p · lower");

    let finished = ended("lower", "settled", 20, 40);
    list(&workspace, cx, &[running("top", 30), finished]);
    assert_eq!(
        drawn_tab("lower", cx),
        "p · lower · Response complete",
        "as the turn ends"
    );

    let mut asks = ended("lower", "settled", 20, 40);
    asks["openAsk"] = json!({ "kind": "question", "title": "Keep the export?" });
    list(&workspace, cx, &[running("top", 30), asks]);
    assert_eq!(drawn_tab("lower", cx), "p · lower", "an open question");

    let mut limited = ended("lower", "settled", 50, 60);
    limited["latestTurn"]["quota"] = json!({ "reason": "usageLimit" });
    for agents in [2, 0] {
        limited["runningSubagents"] = json!(agents);
        list(&workspace, cx, &[running("top", 30), limited.clone()]);
        assert_eq!(
            drawn_tab("lower", cx),
            "p · lower · Limit reached",
            "{agents} agents still work"
        );
    }
}
