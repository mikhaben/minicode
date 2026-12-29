use std::sync::Arc;

use super::*;
use crate::subagent_tab::OpenSubagent;
use crate::transcript::{
    AGENTS_HEAD, AgentTarget, FAILED_AGENT_SHOWN, HeadAgent, HeadLine, MORE_WORKING,
    agent_selector, problem_first,
};
use minicode_ui::OrbState;

const CHAR: f32 = 8.;

fn measure(text: &str) -> gpui::Pixels {
    px(text.chars().count() as f32 * CHAR)
}

fn agent(name: &str, state: OrbState) -> HeadAgent {
    HeadAgent {
        target: Some(AgentTarget::Session(name.to_owned())),
        name: name.to_owned(),
        state,
        question: false,
        reason: None,
        failed_at: None,
        failed_by: None,
    }
}

fn working(count: usize) -> Vec<HeadAgent> {
    (0..count)
        .map(|at| agent(&format!("agent-{at:02}"), OrbState::Working))
        .collect()
}

fn names(line: &HeadLine) -> Vec<&str> {
    line.named.iter().map(|agent| agent.name.as_str()).collect()
}

#[test]
fn agents_head_names_every_working_agent_when_the_line_has_room() {
    let agents = vec![
        agent("alpha", OrbState::Working),
        agent("bravo", OrbState::Working),
    ];
    let line = problem_first(&agents, px(1000.), measure);
    assert_eq!(names(&line), ["alpha", "bravo"]);
    assert_eq!((line.more_working, line.more_problems), (0, 0));
}

#[test]
fn agents_head_counts_working_agents_past_the_width_into_more_working() {
    let line = problem_first(&working(20), px(300.), measure);
    assert_eq!(names(&line), ["agent-00", "agent-01"]);
    assert_eq!((line.more_working, line.more_problems), (18, 0));
}

#[test]
fn agents_head_names_a_failed_agent_before_any_working_one() {
    let mut agents = working(19);
    agents.push(agent("docs-sweep", OrbState::Error));
    let line = problem_first(&agents, px(300.), measure);
    assert_eq!(names(&line), ["docs-sweep"]);
    assert_eq!((line.more_working, line.more_problems), (19, 0));
    let wider = problem_first(&agents, px(450.), measure);
    assert_eq!(names(&wider), ["docs-sweep", "agent-00", "agent-01"]);
    assert_eq!((wider.more_working, wider.more_problems), (17, 0));
}

#[test]
fn agents_head_never_counts_an_agent_waiting_on_the_user_as_working() {
    let mut agents = working(5);
    agents.insert(2, agent("parity", OrbState::Attention));
    agents.push(agent("review", OrbState::Attention));
    let line = problem_first(&agents, px(120.), measure);
    assert_eq!(names(&line), ["parity"]);
    assert_eq!((line.more_working, line.more_problems), (5, 1));
}

#[test]
fn agents_head_counts_problems_that_do_not_fit_into_more_problems() {
    let agents: Vec<HeadAgent> = (0..3)
        .map(|at| agent(&format!("agent-{at:02}"), OrbState::Attention))
        .collect();
    let line = problem_first(&agents, px(350.), measure);
    assert_eq!(names(&line), ["agent-00"]);
    assert_eq!((line.more_working, line.more_problems), (0, 2));
}

#[test]
fn agents_head_counts_failures_that_do_not_fit_into_their_own_failed_group() {
    let mut agents = working(3);
    agents.push(agent("review", OrbState::Attention));
    agents.extend((0..3).map(|at| agent(&format!("lint-{at}"), OrbState::Error)));
    let line = problem_first(&agents, px(300.), measure);
    assert_eq!(names(&line), ["review"]);
    assert_eq!(
        (line.more_working, line.more_problems, line.more_failed),
        (3, 0, 3),
        "failures fold into a failed count, apart from the agents that need the user"
    );
    let failed_first = problem_first(&agents[4..], px(100.), measure);
    assert_eq!(names(&failed_first), ["lint-0"]);
    assert_eq!(
        (failed_first.more_problems, failed_first.more_failed),
        (0, 2)
    );
}

#[test]
fn agents_head_names_agents_waiting_on_the_user_before_failed_ones() {
    let agents = vec![
        agent("lint", OrbState::Error),
        agent("explore", OrbState::Working),
        agent("docs", OrbState::Attention),
    ];
    let line = problem_first(&agents, px(1000.), measure);
    assert_eq!(names(&line), ["docs", "lint", "explore"]);
}

#[test]
fn agents_head_keeps_one_entry_wider_than_the_line_for_truncation() {
    let long = "a".repeat(60);
    let line = problem_first(&[agent(&long, OrbState::Working)], px(100.), measure);
    assert_eq!(names(&line), [long.as_str()]);
    assert_eq!((line.more_working, line.more_problems), (0, 0));
}

fn host(
    revision: u64,
    running: bool,
    natives: serde_json::Value,
) -> minicode_connection::minicode_protocol::sessions::HostSession {
    let (status, turn) = if running {
        ("running", "running")
    } else {
        ("idle", "settled")
    };
    serde_json::from_value(json!({
        "projectId": "p", "app": "minicode", "revision": revision,
        "status": status,
        "createdAt": 0, "updatedAt": revision,
        "session": {
            "id": "s-1", "harness": "claude", "model": "", "modelSettings": {},
            "runtimeMode": "supervised", "title": "S", "cwd": "/work/atlas", "busy": running,
            "blocks": [
                { "role": "user", "id": "u1", "text": "Split the work", "durationMs": 65000,
                  "turn": { "runId": "r1", "state": turn } },
                { "role": "tool", "id": "g1", "title": "Task: review", "kind": "task",
                  "status": "completed", "callId": "call-a" },
                { "role": "assistant", "id": "a1", "text": "The agents are on it." }
            ],
            "nativeAgents": natives
        }
    }))
    .expect("a synthetic session")
}

fn step(opened: &mut Opened, host: minicode_connection::minicode_protocol::sessions::HostSession) {
    opened.view.update(opened.cx, |view, cx| {
        view.step(
            Ok(Step::Snapshot {
                data: serde_json::from_value(json!({ "kind": "snapshot", "value": host }))
                    .expect("a session snapshot"),
                cursor: "c1".into(),
            }),
            cx,
        )
    });
    settle(opened.cx);
}

fn child(id: &str, created_at: i64, extra: serde_json::Value) -> serde_json::Value {
    let mut row = json!({
        "projectId": "p", "title": id, "status": "idle", "needsInput": false,
        "createdAt": created_at, "parentSessionId": "s-1"
    });
    row.as_object_mut()
        .expect("object")
        .extend(extra.as_object().expect("extra").clone());
    json!({ "sessionId": id, "relation": "child", "reports": true, "row": row })
}

fn with_children(opened: &mut Opened, children: Vec<serde_json::Value>) {
    opened.view.update(opened.cx, |view, cx| {
        view.set_agent_listing(
            AgentListing {
                paths: HashMap::from([("p".to_owned(), "/work/atlas".to_owned())]),
                ..AgentListing::default()
            },
            cx,
        );
        let watched = serde_json::from_value(json!(children)).expect("watched sessions");
        view.take_agent_feeds(Some(watched), None, cx);
    });
    settle(opened.cx);
}

fn running_reviewer() -> serde_json::Value {
    json!([{ "id": "n1", "name": "Reviewer", "sourceCallIds": ["call-a"], "profile": "stop_only",
        "availability": "addressable", "execution": { "id": "exec-n1", "state": "running" } }])
}

#[gpui::test]
fn agents_head_opens_a_child_session_from_its_name(cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    step(&mut opened, host(1, false, json!([])));
    with_children(
        &mut opened,
        vec![
            child("busy", 2, json!({ "status": "running" })),
            child(
                "asking",
                3,
                json!({ "needsInput": true, "attention": { "kind": "question", "title": "Which gate?" } }),
            ),
            child("quiet", 4, json!({})),
        ],
    );
    assert!(
        opened.cx.debug_bounds("head-orb-agents").is_some(),
        "a main agent whose children still work shows the Agents orb, not rest or a command"
    );
    assert!(
        opened
            .cx
            .debug_bounds(agent_selector("quiet").leak())
            .is_none(),
        "an idle agent is not on the line"
    );
    click(opened.cx, agent_selector("asking").leak());
    assert!(matches!(
        opened.events.borrow().last(),
        Some(SessionEvent::OpenSession(id)) if id == "asking"
    ));
    click(opened.cx, agent_selector("busy").leak());
    assert!(matches!(
        opened.events.borrow().last(),
        Some(SessionEvent::OpenSession(id)) if id == "busy"
    ));
}

#[gpui::test]
fn agents_head_opens_a_built_in_sub_agent_from_its_name(cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    step(&mut opened, host(1, false, running_reviewer()));
    click(opened.cx, agent_selector("n1").leak());
    assert_eq!(
        opened.events.borrow().last(),
        Some(&SessionEvent::OpenSubagent(OpenSubagent {
            block_id: "g1".into(),
            agent_id: Some("n1".into()),
            title: "Reviewer".into(),
        }))
    );
}

#[gpui::test]
fn agents_head_stays_one_line_in_a_narrow_pane_and_more_opens_the_agents(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.cx.simulate_resize(gpui::size(px(420.), px(2000.)));
    step(&mut opened, host(1, false, json!([])));
    let ids: Vec<String> = (0..20).map(|at| format!("agent-{at:02}")).collect();
    with_children(
        &mut opened,
        ids.iter()
            .enumerate()
            .map(|(at, id)| child(id, at as i64 + 2, json!({ "status": "running" })))
            .collect(),
    );
    let line = opened
        .cx
        .debug_bounds(AGENTS_HEAD)
        .expect("the agents line is drawn");
    assert!(line.size.height <= px(24.5), "{line:?}");
    let drawn: Vec<gpui::Bounds<gpui::Pixels>> = ids
        .iter()
        .filter_map(|id| opened.cx.debug_bounds(agent_selector(id).leak()))
        .collect();
    assert!(
        (1..ids.len()).contains(&drawn.len()),
        "{} of {} names drawn",
        drawn.len(),
        ids.len()
    );
    let more = opened
        .cx
        .debug_bounds(MORE_WORKING)
        .expect("the rest are counted");
    for entry in drawn.iter().chain([&more]) {
        assert!(
            entry.left() >= line.left()
                && entry.right() <= line.right() + px(0.5)
                && entry.top() >= line.top() - px(0.5)
                && entry.bottom() <= line.bottom() + px(0.5),
            "{entry:?} leaves the line {line:?}"
        );
    }
    click(opened.cx, MORE_WORKING);
    assert!(matches!(
        opened.events.borrow().last(),
        Some(SessionEvent::ShowAgents)
    ));
    opened.overview.update(opened.cx, |overview, cx| {
        overview.show_section(crate::overview::Section::Agents, cx)
    });
    settle(opened.cx);
    assert!(
        opened.cx.debug_bounds("overview-agent-agent-19").is_some(),
        "the Overview opens on its Agents"
    );
}

#[gpui::test]
fn agents_head_orb_follows_the_turn_and_plays_done_once_it_ends(cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    let mut streaming = host(1, true, json!([]));
    let Some(Block::Assistant(reply)) = streaming.session.blocks.last_mut().map(Arc::make_mut)
    else {
        panic!("the streaming reply");
    };
    reply.streaming = true;
    step(&mut opened, streaming);
    assert!(
        opened.cx.debug_bounds("head-orb-writing").is_some(),
        "the live orb shows what the turn is doing: it is writing its reply"
    );
    assert!(
        opened.cx.debug_bounds(AGENTS_HEAD).is_none(),
        "a working main agent keeps its status words"
    );
    step(&mut opened, host(2, true, json!([])));
    opened
        .cx
        .executor()
        .advance_clock(minicode_ui::orb::hold::STATUS_HOLD);
    settle(opened.cx);
    assert!(
        opened.cx.debug_bounds("head-orb-working").is_some(),
        "the live orb returns to Working after the reply stops streaming"
    );
    step(&mut opened, host(3, false, running_reviewer()));
    assert!(
        opened.cx.debug_bounds("head-orb-done").is_some(),
        "a turn that ended while shown plays Done"
    );
    assert!(opened.cx.debug_bounds(AGENTS_HEAD).is_some());
    opened.cx.executor().advance_clock(
        std::time::Duration::from_secs_f64(minicode_ui::orb::MORPH + minicode_ui::orb::HOLD)
            + std::time::Duration::from_millis(100),
    );
    settle(opened.cx);
    assert!(
        opened.cx.debug_bounds("head-orb-idle").is_some(),
        "the head rests at idle after the hold"
    );
}

fn failed_child(id: &str, created_at: i64) -> serde_json::Value {
    child(
        id,
        created_at,
        json!({ "latestTurn": { "runId": format!("{id}-run"), "state": "failed" } }),
    )
}

fn on_the_line(opened: &mut Opened, id: &str) -> bool {
    opened.cx.debug_bounds(agent_selector(id).leak()).is_some()
}

#[gpui::test]
fn agents_head_keeps_a_failed_agent_after_the_last_worker_finishes(cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    step(&mut opened, host(1, false, json!([])));
    with_children(
        &mut opened,
        vec![
            failed_child("lint", 2),
            child("busy", 3, json!({ "status": "running" })),
        ],
    );
    assert!(on_the_line(&mut opened, "lint") && on_the_line(&mut opened, "busy"));
    with_children(
        &mut opened,
        vec![failed_child("lint", 2), child("busy", 3, json!({}))],
    );
    assert!(
        on_the_line(&mut opened, "lint"),
        "the failed agent stays on the line once the last worker finishes"
    );
    assert!(!on_the_line(&mut opened, "busy"));
    with_children(&mut opened, vec![failed_child("solo", 4)]);
    assert!(
        opened.cx.debug_bounds(AGENTS_HEAD).is_some() && on_the_line(&mut opened, "solo"),
        "a lone failed agent still gets the line"
    );
}

fn failed_ended(id: &str, run: &str, ended_at: i64) -> serde_json::Value {
    child(
        id,
        2,
        json!({ "latestTurn": { "runId": run, "state": "failed", "endedAt": ended_at } }),
    )
}

fn now_ms(opened: &mut Opened) -> i64 {
    opened
        .view
        .read_with(opened.cx, |view, cx| view.agent_feeds.clock.now_ms(cx))
}

fn wait(opened: &mut Opened, time: std::time::Duration) {
    opened.cx.executor().advance_clock(time);
    settle(opened.cx);
}

const MS: std::time::Duration = std::time::Duration::from_millis(1);

#[gpui::test]
fn a_failed_agent_leaves_the_line_a_minute_after_it_failed_and_stays_listed(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    step(&mut opened, host(1, false, json!([])));
    let agents = || {
        vec![
            failed_child("lint", 2),
            child("busy", 3, json!({ "status": "running" })),
        ]
    };
    with_children(&mut opened, agents());
    assert!(on_the_line(&mut opened, "lint"));
    wait(&mut opened, FAILED_AGENT_SHOWN / 2);
    step(&mut opened, host(2, false, json!([])));
    with_children(&mut opened, agents());
    wait(&mut opened, FAILED_AGENT_SHOWN / 2 - MS);
    assert!(
        on_the_line(&mut opened, "lint"),
        "a new snapshot or redraw inside the minute neither restarts nor ends it"
    );
    wait(&mut opened, MS);
    assert!(
        !on_the_line(&mut opened, "lint"),
        "the failure leaves the line once its minute is up"
    );
    assert!(
        on_the_line(&mut opened, "busy"),
        "the remaining agents keep the line"
    );
    let listed = opened.view.read_with(opened.cx, |view, _| {
        view.agents().children.iter().any(|row| row.title == "lint")
    });
    assert!(listed, "the agents overview still lists the failed agent");
}

#[gpui::test]
fn a_failure_counts_its_minute_from_when_it_failed_not_from_when_it_was_drawn(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    step(&mut opened, host(1, false, json!([])));
    let now = now_ms(&mut opened);
    with_children(
        &mut opened,
        vec![
            failed_ended("review", "r1", now - 45_000),
            failed_ended("old", "o1", now - 60_000),
        ],
    );
    assert!(on_the_line(&mut opened, "review"));
    assert!(
        !on_the_line(&mut opened, "old"),
        "a failure from more than a minute ago, as after a reload, stays off the line"
    );
    wait(&mut opened, std::time::Duration::from_secs(15) - MS);
    assert!(on_the_line(&mut opened, "review"));
    wait(&mut opened, MS);
    assert!(!on_the_line(&mut opened, "review"));
    assert!(opened.cx.debug_bounds(AGENTS_HEAD).is_none());
}

fn failed_call(turn: serde_json::Value, started_at: i64) -> serde_json::Value {
    json!([
        { "role": "user", "id": "u1", "text": "Continue it", "startedAt": started_at, "turn": turn },
        { "role": "tool", "id": "g1", "title": "Mock overview", "kind": "agent", "status": "failed" },
        { "role": "user", "id": "steer", "text": "And the header" },
        { "role": "tool", "id": "g2", "title": "Desktop lane", "kind": "agent", "status": "failed" }
    ])
}

fn with_blocks(
    revision: u64,
    running: bool,
    blocks: serde_json::Value,
) -> minicode_connection::minicode_protocol::sessions::HostSession {
    let mut shown = serde_json::to_value(host(revision, running, json!([]))).expect("a session");
    shown["session"]["blocks"] = blocks;
    serde_json::from_value(shown).expect("a session with the blocks")
}

#[gpui::test]
fn an_undated_failed_call_from_an_ended_turn_stays_off_the_line_when_the_session_opens(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    let now = now_ms(&mut opened);
    let ended = json!({ "runId": "r1", "state": "settled", "endedAt": now - 60_000 });
    step(
        &mut opened,
        with_blocks(1, false, failed_call(ended, now - 90_000)),
    );
    assert!(!on_the_line(&mut opened, "g1") && !on_the_line(&mut opened, "g2"));
}

#[gpui::test]
fn an_undated_failed_call_keeps_its_one_minute_when_its_turn_ends_meanwhile(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    let start = now_ms(&mut opened);
    let running = json!({ "runId": "r1", "state": "running" });
    step(
        &mut opened,
        with_blocks(1, true, failed_call(running, start)),
    );
    assert!(on_the_line(&mut opened, "g1") && on_the_line(&mut opened, "g2"));
    wait(&mut opened, FAILED_AGENT_SHOWN / 2);
    let ended = json!({ "runId": "r1", "state": "settled", "endedAt": start + 30_000 });
    step(
        &mut opened,
        with_blocks(2, false, failed_call(ended, start)),
    );
    assert!(on_the_line(&mut opened, "g1"));
    wait(&mut opened, FAILED_AGENT_SHOWN / 2);
    assert!(!on_the_line(&mut opened, "g1") && !on_the_line(&mut opened, "g2"));
}

#[gpui::test]
fn each_later_failure_gets_its_own_minute_on_the_line(cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    step(&mut opened, host(1, false, json!([])));
    let half = FAILED_AGENT_SHOWN / 2;
    let start = now_ms(&mut opened);
    let review = failed_ended("review", "r1", start);
    let lint = failed_ended("lint", "l1", start + 30_000);
    with_children(&mut opened, vec![review.clone()]);
    wait(&mut opened, half);
    with_children(&mut opened, vec![review, lint.clone()]);
    assert!(on_the_line(&mut opened, "review") && on_the_line(&mut opened, "lint"));
    wait(&mut opened, half);
    assert!(!on_the_line(&mut opened, "review"));
    assert!(
        on_the_line(&mut opened, "lint"),
        "a failure half a minute later keeps its own minute"
    );
    with_children(
        &mut opened,
        vec![failed_ended("review", "r2", start + 60_000), lint],
    );
    assert!(
        on_the_line(&mut opened, "review"),
        "the same agent failing again returns for a new minute"
    );
    wait(&mut opened, half);
    assert!(!on_the_line(&mut opened, "lint") && on_the_line(&mut opened, "review"));
    wait(&mut opened, half);
    assert!(opened.cx.debug_bounds(AGENTS_HEAD).is_none());
}

#[gpui::test]
fn agents_head_holds_an_agent_that_flips_straight_back_to_work(cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.cx.simulate_a11y_activation();
    step(&mut opened, host(1, false, json!([])));
    let running = || child("busy", 2, json!({ "status": "running" }));
    let asking = |opened: &mut Opened| {
        minicode_launch::testing::render_frame(opened.cx);
        opened.cx.update(|window, _| {
            minicode_ui::a11y::Tree::read(window)
                .expect("the accessibility tree")
                .controls()
                .iter()
                .any(|control| control.name == "Open busy needs approval")
        })
    };
    with_children(&mut opened, vec![running()]);
    assert!(on_the_line(&mut opened, "busy"));
    assert!(!asking(&mut opened));
    with_children(
        &mut opened,
        vec![child(
            "busy",
            2,
            json!({ "needsInput": true, "attention": { "kind": "approval", "title": "Run it?" } }),
        )],
    );
    assert!(asking(&mut opened), "an approval reaches the line at once");
    with_children(&mut opened, vec![running()]);
    assert!(
        asking(&mut opened),
        "work resumed inside the hold leaves the approval shown"
    );
    opened
        .cx
        .executor()
        .advance_clock(minicode_ui::orb::hold::STATUS_HOLD);
    settle(opened.cx);
    assert!(
        !asking(&mut opened),
        "after the hold the agent is back among the working names"
    );
    assert!(on_the_line(&mut opened, "busy"));
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen capture of the feed head; ORBIT_CAPTURE_OUT saves the frames"]
fn capture_orbit_feed_head() {
    use crate::session_view::scroll_perf_tests::bench;
    let runtime = minicode_connection::runtime().expect("isolated runtime");
    let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
    let data = tempfile::tempdir().expect("isolated preferences");
    capture.app().update(|cx| {
        crate::settings::runtime::init(data.path(), cx);
        minicode_ui::screenshot::enter_capture_mode(cx);
    });
    let window = feed_head_window(&mut capture, &runtime, 900.);
    let out = std::env::var_os("ORBIT_CAPTURE_OUT").map(std::path::PathBuf::from);
    let busy = |id: &str, at: i64| child(id, at, json!({ "title": id, "status": "running" }));
    let ended = |id: &str, at: i64| child(id, at, json!({ "title": id }));
    let idle_with_agents = || {
        vec![
            child(
                "docs-sweep",
                2,
                json!({ "title": "docs-sweep",
                        "latestTurn": { "runId": "r9", "state": "failed" } }),
            ),
            child(
                "review",
                3,
                json!({ "title": "review", "needsInput": true }),
            ),
            busy("parity-fixes", 4),
            busy("explore", 5),
            busy("lint-sweep", 6),
            busy("api-types", 7),
        ]
    };
    let none = std::time::Duration::ZERO;
    let states = [
        (
            "main-working",
            true,
            vec![busy("parity-fixes", 2), busy("explore", 3)],
            none,
        ),
        ("main-idle-with-agents", false, idle_with_agents(), none),
        (
            "main-idle-a-minute-later",
            false,
            idle_with_agents(),
            FAILED_AGENT_SHOWN,
        ),
        (
            "all-done",
            false,
            vec![ended("parity-fixes", 2), ended("explore", 3)],
            none,
        ),
    ];
    let mut frames = Vec::new();
    for (revision, (name, running, children, later)) in states.into_iter().enumerate() {
        window
            .update(capture.app(), |view, _, cx| {
                view.seed(host(revision as u64 + 1, running, json!([])), cx);
                view.error = None;
                view.set_agent_listing(
                    AgentListing {
                        paths: HashMap::from([("p".to_owned(), "/work/atlas".to_owned())]),
                        ..AgentListing::default()
                    },
                    cx,
                );
                let watched = serde_json::from_value(json!(children)).expect("watched sessions");
                view.take_agent_feeds(Some(watched), None, cx);
                cx.notify();
            })
            .expect("seed the feed head");
        bench::settle(&mut capture, window.into());
        capture.app().advance_clock(
            std::time::Duration::from_secs_f64(
                minicode_ui::orb::MORPH + minicode_ui::orb::HOLD + 1.,
            ) + later,
        );
        window
            .update(capture.app(), |_, _, cx| cx.notify())
            .expect("redraw after the Done hold");
        bench::settle(&mut capture, window.into());
        let image = capture
            .app()
            .capture_screenshot(window.into())
            .expect("feed head image");
        if let Some(dir) = &out {
            std::fs::create_dir_all(dir).expect("capture folder");
            image
                .save(dir.join(format!("orbit-feed-head-{name}.png")))
                .expect("save capture");
        }
        frames.push(image);
    }
    assert!(
        frames[0] != frames[1],
        "the agents line replaces the status"
    );
    assert!(
        frames[1] != frames[2],
        "the failed agent leaves the line after its minute"
    );
    assert!(frames[2] != frames[3], "finished agents leave the line");
}

#[cfg(target_os = "macos")]
fn feed_head_window(
    capture: &mut minicode_launch::headless::Capture,
    runtime: &tokio::runtime::Runtime,
    width: f32,
) -> gpui::WindowHandle<SessionView> {
    let machines = capture.app().new(|_| {
        minicode_connection::machines::Machines::new(
            runtime.handle().clone(),
            crate::app::client_options(),
        )
    });
    let window = capture
        .app()
        .open_window(gpui::size(px(width), px(560.)), |_, cx| {
            let machine = Machine {
                machines,
                id: minicode_connection::machines::MachineId("synthetic".into()),
            };
            let composer = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
            cx.new(|cx| {
                SessionView::new(
                    DraftKey {
                        environment_id: "synthetic".into(),
                        session_id: "s-1".into(),
                    },
                    "s-1".into(),
                    composer,
                    machine,
                    Rc::new(Clock::system()),
                    cx,
                )
            })
        })
        .expect("off-screen SessionView");
    crate::session_view::scroll_perf_tests::bench::settle(capture, window.into());
    window
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen capture of twenty agents on the feed head; ORBIT_CAPTURE_OUT saves the frames"]
fn capture_twenty_agents_on_the_feed_head_at_a_wide_and_a_narrow_width() {
    use crate::session_view::scroll_perf_tests::bench;
    let runtime = minicode_connection::runtime().expect("isolated runtime");
    let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
    let data = tempfile::tempdir().expect("isolated preferences");
    capture.app().update(|cx| {
        crate::settings::runtime::init(data.path(), cx);
        minicode_ui::screenshot::enter_capture_mode(cx);
    });
    let out = std::env::var_os("ORBIT_CAPTURE_OUT").map(std::path::PathBuf::from);
    let children: Vec<serde_json::Value> = (1..=16)
        .map(|at| {
            let id = format!("worker-{at:02}");
            child(&id, at, json!({ "title": id, "status": "running" }))
        })
        .chain((1..=2).map(|at| {
            let id = format!("review-{at}");
            child(&id, 20 + at, json!({ "title": id, "needsInput": true }))
        }))
        .chain((1..=2).map(|at| {
            let id = format!("lint-{at}");
            child(
                &id,
                30 + at,
                json!({ "title": id, "latestTurn": { "runId": "r9", "state": "failed" } }),
            )
        }))
        .collect();
    let mut frames = Vec::new();
    for (name, width) in [("wide", 900.), ("narrow", 480.)] {
        let window = feed_head_window(&mut capture, &runtime, width);
        window
            .update(capture.app(), |view, _, cx| {
                view.seed(host(1, true, json!([])), cx);
                view.error = None;
                view.set_agent_listing(
                    AgentListing {
                        paths: HashMap::from([("p".to_owned(), "/work/atlas".to_owned())]),
                        ..AgentListing::default()
                    },
                    cx,
                );
                let watched =
                    serde_json::from_value(json!(children.clone())).expect("watched sessions");
                view.take_agent_feeds(Some(watched), None, cx);
                cx.notify();
            })
            .expect("seed the feed head");
        bench::settle(&mut capture, window.into());
        let image = capture
            .app()
            .capture_screenshot(window.into())
            .expect("feed head image");
        if let Some(dir) = &out {
            std::fs::create_dir_all(dir).expect("capture folder");
            image
                .save(dir.join(format!("feed-head-twenty-agents-{name}.png")))
                .expect("save capture");
        }
        frames.push(image);
    }
    assert!(frames[0] != frames[1]);
}

fn described(cx: &mut gpui::VisualTestContext, label: &str) -> Option<String> {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let tree: serde_json::Value = cx
        .update(|window, _| window.debug_a11y_tree_json())
        .and_then(|json| serde_json::from_str(&json).ok())
        .expect("an accessibility tree");
    tree["nodes"]
        .as_object()
        .expect("the tree lists its nodes")
        .values()
        .find(|node| node["aria"]["label"] == label)
        .and_then(|node| node["aria"]["description"].as_str().map(str::to_owned))
}

fn raised_frames(cx: &mut gpui::VisualTestContext) -> usize {
    let raised = cx.update(|_, cx| minicode_ui::theme(cx).surface_raise);
    cx.update(|window, _| {
        window
            .painted_quads()
            .iter()
            .filter(|quad| quad.background == gpui::solid_background(raised))
            .count()
    })
}

fn hover(cx: &mut gpui::VisualTestContext, selector: &'static str) -> usize {
    cx.simulate_mouse_move(gpui::point(px(0.), px(0.)), None, gpui::Modifiers::none());
    settle(cx);
    let before = raised_frames(cx);
    let entry = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    cx.simulate_mouse_move(entry.center(), None, gpui::Modifiers::none());
    settle(cx);
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(600));
    settle(cx);
    raised_frames(cx) - before
}

#[gpui::test]
fn agents_head_names_a_failed_child_without_its_reason_and_shows_why_on_hover(
    cx: &mut gpui::TestAppContext,
) {
    let reason = "Claude usage limit reached; it resets at 9 PM";
    let mut opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened.cx.simulate_a11y_activation();
    step(&mut opened, host(1, false, json!([])));
    with_children(
        &mut opened,
        vec![
            child(
                "review",
                2,
                json!({ "latestTurn": { "runId": "review-run", "state": "failed", "error": reason } }),
            ),
            failed_child("lint", 3),
        ],
    );
    assert_eq!(
        described(opened.cx, "Open review failed").as_deref(),
        Some(reason),
        "the failed agent carries its turn's error"
    );
    assert_eq!(
        described(opened.cx, "Open lint failed"),
        None,
        "a failure without a recorded error has nothing to add"
    );
    assert!(on_the_line(&mut opened, "review"));
    let entry = opened
        .cx
        .debug_bounds(agent_selector("review").leak())
        .expect("the failed agent is on the line");
    assert!(
        opened
            .cx
            .debug_bounds("agents-head-reason-review")
            .is_none()
            && entry.size.width < px(160.),
        "the entry holds its orb and \"review failed\", not the reason: {entry:?}"
    );
    assert_eq!(
        hover(opened.cx, agent_selector("review").leak()),
        1,
        "hovering the failed agent shows the reason"
    );
    assert_eq!(
        hover(opened.cx, agent_selector("lint").leak()),
        0,
        "no empty tooltip without a reason"
    );
}

#[test]
fn a_failed_built_in_sub_agent_carries_its_tool_error_as_the_reason() {
    use minicode_app_client::rules::builtin_runs::builtin_runs_of;
    let failed: minicode_connection::minicode_protocol::sessions::HostSession =
        serde_json::from_value(json!({
            "projectId": "p", "app": "minicode", "revision": 1, "status": "idle",
            "createdAt": 0, "updatedAt": 1,
            "session": {
                "id": "s-1", "harness": "claude", "model": "", "modelSettings": {},
                "runtimeMode": "supervised", "title": "S", "cwd": "/work/atlas", "busy": false,
                "blocks": [
                    { "role": "user", "id": "u1", "text": "Review it",
                      "turn": { "runId": "r1", "state": "settled" } },
                    { "role": "tool", "id": "g1", "title": "Task: recovery review", "kind": "task",
                      "status": "failed", "callId": "call-a",
                      "detail": "API Error: 429 rate_limit_error" }
                ]
            }
        }))
        .expect("a synthetic session");
    let runs = builtin_runs_of(&failed);
    let head = runs
        .iter()
        .find_map(crate::transcript::builtin_head_agent)
        .expect("the failed run is on the line");
    assert_eq!(head.state, OrbState::Error);
    assert_eq!(
        head.reason.as_deref(),
        Some("API Error: 429 rate_limit_error")
    );
}

#[test]
fn a_failed_native_sub_agent_dates_its_failure_from_its_run_end() {
    use minicode_app_client::rules::builtin_runs::builtin_runs_of;
    let natives = json!([{ "id": "n1", "name": "Reviewer", "sourceCallIds": ["call-a"],
        "profile": "stop_only", "availability": "addressable",
        "execution": { "id": "exec-n1", "state": "failed", "startedAt": 1000, "endedAt": 5000 } }]);
    let runs = builtin_runs_of(&host(1, false, natives));
    let head = runs
        .iter()
        .find_map(crate::transcript::builtin_head_agent)
        .expect("the failed native run is on the line");
    assert_eq!(head.state, OrbState::Error);
    assert_eq!(head.failed_at, Some(5000));
}
