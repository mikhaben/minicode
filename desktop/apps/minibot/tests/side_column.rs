use minibot_native::settings::appearance::SideChats;
use minibot_native::side_chats::{
    DEFAULT_SHARE, MAIN_FLOOR, SIDE_FLOOR, SideKey, Sides, column_bounds, new_side_chat,
    stored_share,
};
use minibot_native::subagents::{StepLine, reported_receipt, step_lines, subagents_by_turn};
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::minibot::MinibotSideChatAgent;
use minicode_connection::minicode_protocol::sessions::{HostSession, RuntimeMode};
use minicode_minibot_logic::rules::subagents::{subagent_panel, subagent_run_view};
use serde_json::json;
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
struct View(&'static str);

impl SideKey for View {
    fn key(&self) -> String {
        self.0.to_owned()
    }
}

fn keys(views: &[View]) -> Vec<&'static str> {
    views.iter().map(|view| view.0).collect()
}

#[test]
fn closing_the_last_tab_collapses_the_column() {
    let mut sides = Sides::default();
    sides.show(View("a"), SideChats::Tabs);
    sides.show(View("b"), SideChats::Tabs);
    sides.close("b");
    assert_eq!(
        sides.active(),
        None,
        "closing the front tab returns to Mini"
    );
    assert!(sides.tabbed(SideChats::Tabs));
    sides.close("a");
    assert!(!sides.is_open());
    assert!(!sides.tabbed(SideChats::Tabs));
}

#[test]
fn a_tab_shown_again_keeps_its_place_while_a_column_moves_to_the_newest() {
    let mut tabs = Sides::default();
    let mut columns = Sides::default();
    for name in ["a", "b", "c"] {
        tabs.show(View(name), SideChats::Tabs);
        columns.show(View(name), SideChats::Columns);
    }
    tabs.show(View("a"), SideChats::Tabs);
    columns.show(View("a"), SideChats::Columns);
    assert_eq!(keys(tabs.views()), ["a", "b", "c"]);
    assert_eq!(tabs.active(), Some(&View("a")));
    assert_eq!(keys(columns.views()), ["b", "c", "a"]);
    assert!(!columns.tabbed(SideChats::Columns));
}

#[test]
fn columns_beyond_the_newest_two_fold_into_strips() {
    let mut sides = Sides::default();
    for name in ["a", "b", "c", "d"] {
        sides.show(View(name), SideChats::Columns);
    }
    assert_eq!(keys(sides.strips()), ["a", "b"]);
    assert_eq!(keys(sides.expanded()), ["c", "d"]);
    sides.close("c");
    sides.close("d");
    assert!(sides.strips().is_empty());
    assert_eq!(keys(sides.expanded()), ["a", "b"]);
}

#[test]
fn the_column_floors_hold_only_when_both_fit_beside_the_gutter() {
    let wide = column_bounds(1208., 0.9);
    assert_eq!(wide.available, 1200.);
    assert_eq!((wide.min, wide.max), (MAIN_FLOOR, 1200. - SIDE_FLOOR));
    assert_eq!(wide.value, 1200. - SIDE_FLOOR, "the side keeps its floor");
    assert_eq!(column_bounds(1208., 0.1).value, MAIN_FLOOR);
    assert_eq!(column_bounds(1208., 0.5).value, 600.);
    let narrow = column_bounds(600., 0.5);
    assert_eq!((narrow.min, narrow.max, narrow.value), (0., 592., 296.));
}

#[test]
fn a_stored_share_outside_zero_to_one_reads_as_the_default() {
    assert_eq!(stored_share(0.3), 0.3);
    for broken in [f32::NAN, -0.1, 1.5, f32::INFINITY] {
        assert_eq!(stored_share(broken), DEFAULT_SHARE);
    }
}

fn home() -> HostSession {
    serde_json::from_value(json!({
        "projectId": "p-home", "app": "minibot", "revision": 1, "createdAt": 0, "updatedAt": 0, "status": "idle",
        "session": { "id": "home-1", "title": "Mini", "cwd": "/synthetic", "harness": "claude",
            "model": "claude:opus", "modelSettings": { "effort": "high" }, "runtimeMode": "full-access", "blocks": [] }
    }))
    .expect("a synthetic home session")
}

#[test]
fn a_new_side_chat_uses_side_chat_agents_pick() {
    let home = home();
    let picked = MinibotSideChatAgent {
        harness: HarnessId::new("codex"),
        model: "codex:gpt".into(),
        model_settings: [("effort".to_owned(), "low".to_owned())].into(),
    };
    let params = new_side_chat(&home, Some(&picked), None, "  tidy the notes \n");
    assert_eq!(
        (params.harness, params.model.as_str()),
        (HarnessId::new("codex"), "codex:gpt"),
        "a side chat starts with the agent Settings picked, not the home's"
    );
    assert_eq!(params.model_settings, picked.model_settings);
    assert_eq!(params.project_id, "p-home");
    assert_eq!(params.runtime_mode, RuntimeMode::FullAccess);
    assert_eq!(
        params
            .initial_message
            .map(|message| message.text)
            .as_deref(),
        Some("tidy the notes")
    );
    let inherited = new_side_chat(&home, None, None, "go");
    assert_eq!(
        (inherited.harness, inherited.model.as_str()),
        (HarnessId::new("claude"), "claude:opus"),
        "without a pick a side chat starts with the home's agent"
    );
    assert_eq!(inherited.model_settings, home.session.model_settings);
}

#[test]
fn a_fixed_default_model_starts_a_side_chat_instead_of_minis_current_one() {
    let home = home();
    let pinned = minicode_minibot_logic::rules::agent_options::HomeAgent {
        harness: HarnessId::new("codex"),
        model: "codex:gpt".into(),
        model_settings: [("reasoningEffort".to_owned(), "xhigh".to_owned())].into(),
    };
    let params = new_side_chat(&home, None, Some(&pinned), "go");
    assert_eq!(
        (params.harness, params.model.as_str()),
        (HarnessId::new("codex"), "codex:gpt")
    );
    assert_eq!(params.model_settings, pinned.model_settings);
}

#[test]
fn a_runs_steps_show_in_turn_order() {
    let home: HostSession = serde_json::from_value(json!({
        "projectId": "p-home", "app": "minibot", "revision": 1, "createdAt": 0, "updatedAt": 0, "status": "running",
        "session": { "id": "home-1", "title": "Mini", "cwd": "/synthetic", "harness": "claude",
            "model": "claude:opus", "modelSettings": {}, "runtimeMode": "supervised", "busy": true, "blocks": [
                { "id": "a1", "role": "user", "text": "Check the repos", "turn": { "runId": "a1", "state": "running" }, "startedAt": 100 },
                { "id": "t1", "role": "tool", "title": "Task: list the repos", "kind": "task", "status": "in_progress", "callId": "call-t1",
                  "agentRun": { "name": "Task: list the repos", "model": "claude-haiku-4-5", "steps": [
                      { "id": "s1", "kind": "message", "text": "Looking at the map first." },
                      { "id": "s2", "kind": "tool", "text": "Read MAP.md", "toolKind": "read", "status": "completed" },
                      { "id": "s3", "kind": "message", "text": "   " },
                      { "id": "s4", "kind": "reasoning", "text": "Thinking" },
                      { "id": "s5", "kind": "tool", "text": "git log", "toolKind": "execute", "status": "failed" },
                      { "id": "s6", "kind": "message", "text": "Now the remotes." },
                      { "id": "s7", "kind": "tool", "text": "Read remotes.txt", "toolKind": "read", "status": "in_progress" }
                  ] } }
            ] }
    }))
    .expect("a synthetic home with a running built-in run");
    let panel = subagent_panel(&home, None, &HashMap::new(), &[], None);
    let row = panel.builtin.first().expect("the built-in run is listed");
    let view = subagent_run_view(&home, row).expect("its run view");
    let lines = step_lines(&view.steps, row.view.work.live);
    let ids: Vec<&str> = lines
        .iter()
        .map(|line| match line {
            StepLine::Said { id, .. } | StepLine::Tool { id, .. } => id.as_str(),
        })
        .collect();
    assert_eq!(
        ids,
        ["s1", "s2", "s5", "s6", "s7"],
        "messages and tools keep the order the run took them, without blank messages or reasoning"
    );
    let now: Vec<bool> = lines
        .iter()
        .map(|line| match line {
            StepLine::Said { now, .. } | StepLine::Tool { now, .. } => *now,
        })
        .collect();
    assert_eq!(
        now,
        [false, false, false, false, true],
        "only the latest step is live"
    );
    assert!(matches!(&lines[2], StepLine::Tool { failed: true, .. }));
}

#[test]
fn a_turns_pill_counts_the_runs_folded_under_earlier() {
    let home: HostSession = serde_json::from_value(json!({
        "projectId": "p-home", "app": "minibot", "revision": 1, "createdAt": 0, "updatedAt": 0, "status": "running",
        "session": { "id": "home-1", "title": "Mini", "cwd": "/synthetic", "harness": "claude",
            "model": "claude:opus", "modelSettings": {}, "runtimeMode": "supervised", "busy": true, "blocks": [
                { "id": "a1", "role": "user", "text": "First", "turn": { "runId": "a1", "state": "settled" }, "startedAt": 100 },
                { "id": "t1", "role": "tool", "title": "Task: read the map", "kind": "task", "status": "completed", "callId": "call-t1",
                  "agentRun": { "name": "Task: read the map", "steps": [] } },
                { "id": "a2", "role": "user", "text": "Second", "turn": { "runId": "a2", "state": "running" }, "startedAt": 200 },
                { "id": "t2", "role": "tool", "title": "Task: list the repos", "kind": "task", "status": "in_progress", "callId": "call-t2",
                  "agentRun": { "name": "Task: list the repos", "steps": [] } }
            ] }
    }))
    .expect("a synthetic home with runs in two turns");
    let panel = subagent_panel(&home, None, &HashMap::new(), &[], None);
    assert_eq!(
        panel.earlier.len(),
        1,
        "the settled run of the older turn folds under Earlier"
    );
    let by_turn = subagents_by_turn(&panel);
    let ids = |turn: &str| -> Vec<String> {
        by_turn
            .get(turn)
            .map(|rows| rows.iter().map(|row| row.id.clone()).collect())
            .unwrap_or_default()
    };
    assert_eq!(
        ids("a1"),
        ["builtin:t1"],
        "the older turn still shows its folded run"
    );
    assert_eq!(ids("a2"), ["builtin:t2"]);
}

#[test]
fn reported_to_mini_returns_to_the_last_delivered_outcome() {
    let outcome = |from: &str| json!({ "version": 1, "kind": "outcome", "from": from, "to": "home-1", "status": "settled", "body": "Done." });
    let home: HostSession = serde_json::from_value(json!({
        "projectId": "p-home", "app": "minibot", "revision": 1, "createdAt": 0, "updatedAt": 0, "status": "idle",
        "session": { "id": "home-1", "title": "Mini", "cwd": "/synthetic", "harness": "claude",
            "model": "claude:opus", "modelSettings": {}, "runtimeMode": "supervised", "blocks": [
                { "id": "r1", "role": "user", "text": "", "agentMessages": [outcome("child-1")] },
                { "id": "r2", "role": "user", "text": "", "agentMessages": [outcome("child-2")] },
                { "id": "r3", "role": "user", "text": "", "agentMessages": [outcome("child-1")] },
                { "id": "u4", "role": "user", "text": "Thanks" }
            ],
            "queuedMessages": [{ "id": "q1", "text": "", "agentMessages": [outcome("child-1")] }] }
    }))
    .expect("a synthetic home with reports");
    assert_eq!(
        reported_receipt(&home, "child-1").as_deref(),
        Some("r3"),
        "the latest delivered report, never the first one or a queued one"
    );
    assert_eq!(reported_receipt(&home, "child-3"), None);
}
