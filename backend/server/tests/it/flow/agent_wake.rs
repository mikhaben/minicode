use minicode_protocol::sessions::{
    AgentMessageKind, Block, SessionsCancel, SessionsCreate, TurnState,
};
use serde_json::json;

use super::agents::{agent_blocks, cli_args, reached, release};
use super::{Flow, Follower, command, create, idle, send, summary, texts};
use crate::support::fake::{Fake, stdin};

#[tokio::test(flavor = "multi_thread")]
async fn a_parents_follow_up_after_a_stop_lets_the_childs_own_turn_run_and_report() {
    let fake = Fake::claude(&["agents/wake-parent.jsonl", "agents/wake-child-claude.jsonl"])
        .with_catalog("claude/22-catalog.jsonl");
    let flow = Flow::with_fake(
        fake,
        &[(
            "MINICODE_TEST_PAUSE",
            "agents.parent_turn,agents.child_background",
        )],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let parent = create(&client, "create-parent", &project).await;
    let mut parent_follower = Follower::new(&client, &parent).await;
    send(&client, "send-parent", &parent, "Coordinate the build")
        .await
        .unwrap();
    reached(&flow, "agents.parent_turn");
    let env = flow.fake.starts()[0].env.clone();
    let (started, ok) = cli_args(&flow, &env, &["sessions", "start", "--prompt", "Build it"]).await;
    assert!(ok, "{started}");
    let child = started["result"]["sessionId"].as_str().unwrap().to_owned();
    let mut follower = Follower::new(&client, &child).await;
    follower
        .until("the child's first turn", |v| {
            texts(v, "assistant") == ["Working"]
        })
        .await;

    command::<SessionsCancel>(&client, "stop", json!({"sessionId": child}))
        .await
        .unwrap();
    follower.until("the owner's stop", idle).await;
    let (sent, ok) = cli_args(
        &flow,
        &env,
        &[
            "sessions",
            "send",
            "--sessionId",
            &child,
            "--prompt",
            "Go on",
        ],
    )
    .await;
    assert!(ok, "{sent}");
    let waiting = follower
        .until("the child's turn ends over its background command", |v| {
            idle(v) && v.session.background_tasks == ["Run C2"]
        })
        .await;
    assert!(
        texts(waiting, "assistant")
            .iter()
            .any(|text| text.starts_with("C1 passed.")),
        "{:?}",
        texts(waiting, "assistant")
    );

    release(&flow, "agents.parent_turn");
    parent_follower
        .until(
            "the parent hears the stop and the follow-up's outcome",
            |v| {
                idle(v)
                    && texts(v, "assistant")
                        .iter()
                        .any(|text| text.contains("Heard both"))
            },
        )
        .await;

    release(&flow, "agents.child_background");
    let woke = follower
        .until("the child's own turn over the finished command", |v| {
            idle(v)
                && v.session.background_tasks.is_empty()
                && texts(v, "assistant").last().map(String::as_str) == Some("C2 passed.")
        })
        .await;
    let own = woke
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::User(user) if user.wake.is_some() => Some(user.clone()),
            _ => None,
        })
        .expect("the child's own turn has a wake block");
    assert_eq!(
        own.turn.as_ref().map(|turn| turn.state),
        Some(TurnState::Settled)
    );

    let heard = parent_follower
        .until("the child's own turn reaches the parent", |v| {
            idle(v)
                && texts(v, "assistant")
                    .iter()
                    .any(|text| text == "The build passed.")
        })
        .await;
    let outcomes: Vec<String> = agent_blocks(heard)
        .into_iter()
        .flat_map(|block| block.agent_messages)
        .filter(|message| message.kind == AgentMessageKind::Outcome && message.from == child)
        .map(|message| message.body)
        .collect();
    assert!(
        outcomes
            .last()
            .is_some_and(|body| body.contains("C2 passed.")),
        "{outcomes:?}"
    );
    let interrupts = stdin(&flow.fake.log())
        .iter()
        .filter(|line| line["request"]["subtype"] == "interrupt")
        .count();
    assert_eq!(interrupts, 1, "only the owner's stop interrupts the child");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_report_that_restarts_a_stopped_parent_lets_the_parents_own_turn_run() {
    let fake = Fake::claude(&[
        "agents/wake-stopped-parent.jsonl",
        "agents/wake-report-child.jsonl",
    ])
    .with_catalog("claude/22-catalog.jsonl");
    let flow = Flow::with_fake(
        fake,
        &[(
            "MINICODE_TEST_PAUSE",
            "agents.parent_turn,agents.parent_stopped,agents.child_turn,agents.parent_background",
        )],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let parent = create(&client, "create-parent", &project).await;
    let mut parent_follower = Follower::new(&client, &parent).await;
    send(&client, "send-parent", &parent, "Coordinate the build")
        .await
        .unwrap();
    reached(&flow, "agents.parent_turn");
    let env = flow.fake.starts()[0].env.clone();
    let (started, ok) = cli_args(&flow, &env, &["sessions", "start", "--prompt", "Build it"]).await;
    assert!(ok, "{started}");
    let child = started["result"]["sessionId"].as_str().unwrap().to_owned();
    reached(&flow, "agents.child_turn");

    release(&flow, "agents.parent_turn");
    command::<SessionsCancel>(&client, "stop", json!({"sessionId": parent}))
        .await
        .unwrap();
    parent_follower.until("the owner's stop", idle).await;
    reached(&flow, "agents.parent_stopped");
    release(&flow, "agents.parent_stopped");

    release(&flow, "agents.child_turn");
    let waiting = parent_follower
        .until("the report's turn ends over its background command", |v| {
            idle(v) && v.session.background_tasks == ["Check the build"]
        })
        .await;
    let reports: Vec<AgentMessageKind> = agent_blocks(waiting)
        .into_iter()
        .flat_map(|block| block.agent_messages)
        .filter(|message| message.from == child)
        .map(|message| message.kind)
        .collect();
    assert_eq!(reports, [AgentMessageKind::Outcome]);

    release(&flow, "agents.parent_background");
    let woke = parent_follower
        .until("the parent's own turn over the finished command", |v| {
            idle(v)
                && v.session.background_tasks.is_empty()
                && texts(v, "assistant").last().map(String::as_str)
                    == Some("The build check passed.")
        })
        .await;
    let own = woke
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::User(user) if user.wake.is_some() => Some(user.clone()),
            _ => None,
        })
        .expect("the parent's own turn has a wake block");
    let turn = own.turn.expect("the wake block's turn");
    assert_eq!(turn.state, TurnState::Settled);
    let listed = summary(&client, &project, &parent)
        .await
        .latest_turn
        .expect("the listed latest turn");
    assert_eq!(
        (listed.run_id, listed.state),
        (turn.run_id, TurnState::Settled)
    );
    let interrupts = stdin(&flow.fake.log())
        .iter()
        .filter(|line| line["request"]["subtype"] == "interrupt")
        .count();
    assert_eq!(interrupts, 1, "only the owner's stop interrupts the parent");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wake_a_stop_holds_back_is_logged_at_info_for_its_session() {
    let flow = Flow::start(&["claude/44-stop-between-turns.jsonl"]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create", &project).await;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "send", &session, "Run sleep in the background")
        .await
        .unwrap();
    follower
        .until("the turn ends over its background command", |v| {
            idle(v) && !v.session.background_tasks.is_empty()
        })
        .await;
    command::<SessionsCancel>(&client, "stop", json!({"sessionId": session}))
        .await
        .unwrap();
    let record = crate::support::logs::wait_in_folder(
        &flow.daemon.data("logs"),
        "harness.wake_suppressed",
        |record| record["session_id"] == session.as_str(),
    );
    assert_eq!(record["level"], "info", "{record}");
}

#[tokio::test(flavor = "multi_thread")]
async fn codex_held_background_news_is_logged_at_info_for_its_session_once() {
    held_wake_is_logged(
        "codex",
        "codex/44-stop-between-turns.jsonl",
        "codex:gpt-5.6",
        false,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pi_held_wake_is_logged_at_info_for_its_session_once() {
    held_wake_is_logged(
        "pi",
        "pi/held-wake-log.jsonl",
        "pi:anthropic/claude-sonnet-5",
        true,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn codex_held_news_keeps_its_session_when_termination_is_confirmed_before_the_end_event() {
    held_wake_is_logged(
        "codex",
        "codex/held-wake-response-first.jsonl",
        "codex:gpt-5.6",
        true,
    )
    .await;
}

async fn held_wake_is_logged(harness: &str, scenario: &str, model: &str, paused: bool) {
    let flow = Flow::with_fake(
        Fake::new(harness, &[scenario]),
        &[("MINICODE_TEST_PAUSE", "wake.logged")],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = command::<SessionsCreate>(
        &client,
        "create",
        json!({"projectId": project.id, "harness": harness, "model": model, "runtimeMode": "supervised"}),
    )
    .await
    .unwrap()
    .session_id;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "send", &session, "Fix it in the background")
        .await
        .unwrap();
    follower
        .until("background work after the turn", |v| {
            idle(v) && !v.session.background_tasks.is_empty()
        })
        .await;
    let logs = flow.daemon.data("logs");
    let (_, record) = tokio::join!(
        async {
            command::<SessionsCancel>(&client, "stop", json!({"sessionId": session}))
                .await
                .unwrap();
        },
        async {
            let folder = logs.clone();
            let id = session.clone();
            let record = tokio::task::spawn_blocking(move || {
                match std::panic::catch_unwind(|| {
                    crate::support::logs::wait_in_folder(
                        &folder,
                        "harness.wake_suppressed",
                        |record| record["session_id"] == id.as_str(),
                    )
                }) {
                    Ok(record) => record,
                    Err(panic) => {
                        eprintln!(
                            "held-wake records: {:?}",
                            crate::support::logs::of(
                                &crate::support::logs::read_folder(&folder),
                                "harness.wake_suppressed"
                            )
                        );
                        std::panic::resume_unwind(panic)
                    }
                }
            })
            .await
            .unwrap();
            if paused {
                release(&flow, "wake.logged");
            }
            record
        }
    );
    assert_eq!(record["level"], "info", "{record}");
    assert_eq!(record["subsystem"], harness, "{record}");
    if harness == "codex" && paused {
        follower
            .until(
                "the end notification and following context report",
                |value| {
                    value
                        .session
                        .context
                        .as_ref()
                        .and_then(|context| context.window)
                        == Some(321_000)
                },
            )
            .await;
    }
    let held: Vec<_> = crate::support::logs::read_folder(&logs)
        .into_iter()
        .filter(|record| {
            record["event"] == "harness.wake_suppressed" && record["session_id"] == session.as_str()
        })
        .collect();
    assert_eq!(held.len(), 1, "{held:?}");
}
