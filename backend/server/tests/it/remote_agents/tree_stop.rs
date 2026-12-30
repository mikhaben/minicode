use minicode_protocol::remote_agents::RemoteChildState;
use minicode_protocol::sessions::{AgentMessageStatus, Block, HostSession, SessionsCancel};
use serde_json::json;
use std::collections::BTreeMap;

use super::{
    enable_remote_agents, reached_daemon, release_daemon, run_agent_cli_json, wait_for_link_state,
};
use crate::flow::agents::{HELD_TURNS, release};
use crate::flow::{Flow, Follower, command, idle, send, texts};
use crate::jobs::two_daemon::{allow_project, bridged_flow, start_held_session};
use crate::remote::gateway::until_connected;
use crate::support::daemon::{Daemon, TestClient};
use crate::support::fake::Fake;
use crate::support::sandbox::Sandbox;

struct RunningChild {
    runner: Daemon,
    flow: Flow,
    client: TestClient,
    parent: String,
    captain: BTreeMap<String, String>,
    child: String,
    fixtures: (Fake, Sandbox),
}

async fn running_child() -> RunningChild {
    let runner_fake = Fake::claude(&["jobs/held-full.jsonl"]);
    let mut options = runner_fake.options();
    options
        .env
        .push(("MINICODE_TEST_PAUSE".to_owned(), HELD_TURNS[0].to_owned()));
    let runner = Daemon::start(options);
    let runner_client = runner.connect().await;
    let runner_env = runner_client.welcome().environment_id.clone();
    enable_remote_agents(&runner_client, 1).await;
    let (tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &[
            "jobs/held-full.jsonl",
            "jobs/turn-full.jsonl",
            "jobs/turn-full.jsonl",
        ],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let client = flow.daemon.connect_desktop(None).await;
    until_connected(&client).await;
    let project = flow.open_project(&client).await;
    allow_project(&client, &project.id, &runner_env).await;
    let (parent, captain) =
        start_held_session(&flow, &client, &project, "full-access", "parent", 0).await;
    let (ok, started, stderr) = run_agent_cli_json(
        &flow,
        &captain,
        &[
            "sessions",
            "start",
            "--on",
            "box",
            "--prompt",
            "Remote work",
        ],
    );
    assert!(ok, "{stderr}");
    let child = started["sessionId"].as_str().unwrap().to_owned();
    wait_for_link_state(&client, &child, |s| s == RemoteChildState::Running).await;
    RunningChild {
        runner,
        flow,
        client,
        parent,
        captain,
        child,
        fixtures: (runner_fake, tools),
    }
}

fn reported_stopped(value: &HostSession, child: &str) -> bool {
    value.session.blocks.iter().any(|block| match &**block {
        Block::User(user) => user.agent_messages.iter().any(|message| {
            message.from == child && message.status == Some(AgentMessageStatus::Stopped)
        }),
        _ => false,
    })
}

async fn stays_quiet(client: &TestClient, parent: &str) {
    super::edge_cases::settle_monitor_ticks(500).await;
    let value = Follower::new(client, parent).await.value;
    assert_eq!(texts(&value, "user").len(), 1, "the parent was woken");
    assert!(idle(&value));
}

#[tokio::test(flavor = "multi_thread")]
async fn pausing_the_tree_stops_a_remote_child_and_holds_its_outcome_until_resumed() {
    let RunningChild {
        runner,
        flow,
        client,
        parent,
        captain,
        child,
        fixtures: _fixtures,
    } = running_child().await;

    for args in [
        vec![
            "sessions", "send", "--to", &child, "--mode", "queue", "--prompt", "Later", "--after",
            "[]",
        ],
        vec![
            "sessions",
            "start",
            "--prompt",
            "Later",
            "--after",
            &format!("[\"{child}\"]"),
        ],
    ] {
        let (ok, _, stderr) = run_agent_cli_json(&flow, &captain, &args);
        assert!(!ok);
        assert!(stderr.contains("runs on another machine"), "{stderr}");
    }

    let (ok, paused, stderr) = run_agent_cli_json(&flow, &captain, &["sessions", "pause"]);
    assert!(ok, "{stderr}");
    assert_eq!(paused["stopping"], json!([child]));
    for args in [
        vec!["sessions", "send", "--to", &child, "--prompt", "More"],
        vec![
            "sessions",
            "send",
            "--sessionId",
            &child,
            "--prompt",
            "More",
        ],
        vec!["sessions", "start", "--on", "box", "--prompt", "Another"],
    ] {
        let (ok, _, stderr) = run_agent_cli_json(&flow, &captain, &args);
        assert!(!ok);
        assert!(stderr.contains("paused tree"), "{stderr}");
    }

    release_daemon(&runner, HELD_TURNS[0]);
    wait_for_link_state(&client, &child, |s| s == RemoteChildState::Stopped).await;
    release(&flow, HELD_TURNS[0]);
    let mut follower = Follower::new(&client, &parent).await;
    follower.until("the parent's turn ends", idle).await;
    stays_quiet(&client, &parent).await;

    send(&client, "resume", &parent, "Resume").await.unwrap();
    follower
        .until("the held outcome arrives", |value| {
            reported_stopped(value, &child)
        })
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stopping_an_idle_parent_with_its_agents_stops_its_remote_child_quietly() {
    let runner_fake = Fake::claude(&["jobs/held-full.jsonl"]);
    let mut runner_opts = runner_fake.options();
    runner_opts
        .env
        .push(("MINICODE_TEST_PAUSE".to_owned(), HELD_TURNS[0].to_owned()));
    let runner = Daemon::start(runner_opts);
    let runner_client = runner.connect().await;
    let runner_env = runner_client.welcome().environment_id.clone();
    enable_remote_agents(&runner_client, 1).await;

    let (_tools, mut flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl", "jobs/turn-full.jsonl"],
        &[(
            "MINICODE_TEST_PAUSE",
            &format!("{},sessions.stop_all.after_pending", HELD_TURNS[0]),
        )],
    );
    let client = flow.daemon.connect_desktop(None).await;
    until_connected(&client).await;
    let project = flow.open_project(&client).await;
    allow_project(&client, &project.id, &runner_env).await;
    let (parent, captain) =
        start_held_session(&flow, &client, &project, "full-access", "parent", 0).await;
    let (ok, started, stderr) = run_agent_cli_json(
        &flow,
        &captain,
        &[
            "sessions",
            "start",
            "--on",
            "box",
            "--prompt",
            "Remote work",
        ],
    );
    assert!(ok, "{stderr}");
    let child = started["sessionId"].as_str().unwrap().to_owned();
    wait_for_link_state(&client, &child, |s| s == RemoteChildState::Running).await;

    release(&flow, HELD_TURNS[0]);
    Follower::new(&client, &parent)
        .await
        .until("the parent's turn ends", idle)
        .await;

    let stop_client = flow.daemon.connect_desktop(None).await;
    let stop_parent = parent.clone();
    let stop_task = tokio::spawn(async move {
        let _ = command::<SessionsCancel>(
            &stop_client,
            "stop",
            json!({ "sessionId": stop_parent, "agents": true }),
        )
        .await;
    });

    reached_daemon(&flow.daemon, "sessions.stop_all.after_pending").await;
    flow.daemon.kill9();
    let _ = stop_task.await;
    release_daemon(&flow.daemon, "sessions.stop_all.after_pending");
    flow.daemon.restart();

    let client = flow.daemon.connect_desktop(None).await;
    until_connected(&client).await;

    release_daemon(&runner, HELD_TURNS[0]);
    wait_for_link_state(&client, &child, |s| s == RemoteChildState::Stopped).await;
    stays_quiet(&client, &parent).await;

    send(&client, "resume", &parent, "Resume").await.unwrap();
    let mut follower = Follower::new(&client, &parent).await;
    follower
        .until("the held stopped outcome arrives", |value| {
            reported_stopped(value, &child)
        })
        .await;
    let stopped_count: usize = follower
        .value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) => Some(
                user.agent_messages
                    .iter()
                    .filter(|m| m.from == child && m.status == Some(AgentMessageStatus::Stopped))
                    .count(),
            ),
            _ => None,
        })
        .sum();
    assert_eq!(stopped_count, 1);

    let replayed = command::<SessionsCancel>(
        &client,
        "stop",
        json!({ "sessionId": parent, "agents": true }),
    )
    .await
    .unwrap();
    assert_eq!(replayed.session_id, parent);
}
