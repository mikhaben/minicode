use minicode_client::{ClientOptions, Endpoint};
use minicode_protocol::remote::{MachineIdParams, MachinesConnect, MachinesDisconnect};
use minicode_protocol::remote_agents::{
    RemoteAgentListParams, RemoteAgentTurnSendParams, RemoteAgentTurnStopParams, RemoteAgentsList,
    RemoteAgentsTurnSend, RemoteAgentsTurnStop, RemoteChildState,
};
use minicode_protocol::sessions::{Block, HostSession, SessionsSend, TurnState};
use minicode_protocol::{AppId, ClientKind};
use serde_json::json;

use super::{
    enable_remote_agents, reached_daemon, release_daemon, run_agent_cli_json, wait_for_link,
    wait_for_link_state,
};
use crate::flow::agents::{HELD_TURNS, release};
use crate::flow::{Follower, command, idle};
use crate::jobs::two_daemon::{allow_project, bridged_flow, start_held_session};
use crate::remote::gateway::until_connected;
use crate::support::daemon::{Daemon, TestClient};
use crate::support::fake::Fake;

fn contains_prompt(value: &HostSession, needle: &str) -> bool {
    value.session.blocks.iter().any(|b| match &**b {
        Block::User(u) => u.text.contains(needle),
        _ => false,
    }) || value
        .session
        .queued_messages
        .iter()
        .any(|q| q.text.contains(needle))
}

#[tokio::test(flavor = "multi_thread")]
async fn h2_pausing_preparing_child_after_upload_never_starts_first_turn() {
    let runner_fake = Fake::claude(&["jobs/turn-full.jsonl"]);
    let runner = Daemon::start(runner_fake.options());
    let runner_client = runner.connect().await;
    let runner_env = runner_client.welcome().environment_id.clone();
    enable_remote_agents(&runner_client, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl"],
        &[(
            "MINICODE_TEST_PAUSE",
            &format!("{},remote_agents.origin.after_upload", HELD_TURNS[0]),
        )],
    );
    let client = flow.daemon.connect_desktop(None).await;
    until_connected(&client).await;
    let project = flow.open_project(&client).await;
    allow_project(&client, &project.id, &runner_env).await;
    let (_parent, captain) =
        start_held_session(&flow, &client, &project, "full-access", "h2-parent", 0).await;

    let (ok, started, stderr) = run_agent_cli_json(
        &flow,
        &captain,
        &["sessions", "start", "--on", "box", "--prompt", "Never run"],
    );
    assert!(ok, "{stderr}");
    let child = started["sessionId"].as_str().unwrap().to_owned();

    reached_daemon(&flow.daemon, "remote_agents.origin.after_upload").await;
    let (ok_pause, _, stderr_pause) = run_agent_cli_json(&flow, &captain, &["sessions", "pause"]);
    assert!(ok_pause, "{stderr_pause}");

    release_daemon(&flow.daemon, "remote_agents.origin.after_upload");
    wait_for_link_state(&client, &child, |s| {
        matches!(s, RemoteChildState::Stopped | RemoteChildState::Idle)
    })
    .await;
    super::edge_cases::settle_monitor_ticks(400).await;
    assert_eq!(
        runner_fake.starts().len(),
        0,
        "paused preparing child must never start its first turn on the runner"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn h3_cancelling_offline_queued_send_never_cancels_new_runner_turn() {
    let runner_fake = Fake::claude(&["jobs/turn-full.jsonl", "jobs/held-full.jsonl"]);
    let mut runner_opts = runner_fake.options();
    runner_opts
        .env
        .push(("MINICODE_TEST_PAUSE".to_owned(), HELD_TURNS[0].to_owned()));
    let runner = Daemon::start(runner_opts);
    let runner_client = runner.connect().await;
    let runner_env = runner_client.welcome().environment_id.clone();
    enable_remote_agents(&runner_client, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let client = flow.daemon.connect_desktop(None).await;
    until_connected(&client).await;
    let project = flow.open_project(&client).await;
    allow_project(&client, &project.id, &runner_env).await;
    let (_parent, captain) =
        start_held_session(&flow, &client, &project, "full-access", "h3-parent", 0).await;

    let (ok, started, stderr) = run_agent_cli_json(
        &flow,
        &captain,
        &["sessions", "start", "--on", "box", "--prompt", "Initial"],
    );
    assert!(ok, "{stderr}");
    let child = started["sessionId"].as_str().unwrap().to_owned();
    let settled = wait_for_link_state(&client, &child, |s| s == RemoteChildState::Idle).await;
    let remote_sid = settled
        .remote_session_id
        .expect("settled remote session id");

    client
        .call::<MachinesDisconnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();

    let (ok_send, _, stderr_send) = run_agent_cli_json(
        &flow,
        &captain,
        &[
            "sessions",
            "send",
            "--to",
            &child,
            "--prompt",
            "Offline queued followup",
        ],
    );
    assert!(ok_send, "{stderr_send}");

    let (ok_pause, _, stderr_pause) = run_agent_cli_json(&flow, &captain, &["sessions", "pause"]);
    assert!(ok_pause, "{stderr_pause}");

    command::<SessionsSend>(
        &runner_client,
        "direct-runner-turn",
        json!({ "sessionId": remote_sid, "text": "Direct user turn on runner" }),
    )
    .await
    .unwrap();
    let mut runner_follower = Follower::new(&runner_client, &remote_sid).await;
    runner_follower
        .until("direct runner turn starts", |v| {
            !idle(v) && contains_prompt(v, "Direct user turn on runner")
        })
        .await;

    client
        .call::<MachinesConnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    until_connected(&client).await;

    super::edge_cases::settle_monitor_ticks(600).await;
    let mid = Follower::new(&runner_client, &remote_sid).await.value;
    assert!(
        !idle(&mid),
        "direct runner turn must remain running and not be cancelled by an untargeted stop"
    );

    release_daemon(&runner, HELD_TURNS[0]);
    runner_follower
        .until("direct runner turn settles", idle)
        .await;
    let last_state = runner_follower
        .value
        .session
        .blocks
        .iter()
        .rev()
        .find_map(|b| match &**b {
            Block::User(u) => u.turn.as_ref().map(|t| t.state),
            _ => None,
        });
    assert_eq!(
        last_state,
        Some(TurnState::Settled),
        "direct runner turn must settle cleanly instead of being stopped"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn h4_pause_while_first_steer_is_in_flight_cancels_second_steer() {
    let runner_fake = Fake::claude(&["jobs/held-full.jsonl"]);
    let mut runner_opts = runner_fake.options();
    runner_opts.env.push((
        "MINICODE_TEST_PAUSE".to_owned(),
        format!("{},remote_agents.runner.after_send", HELD_TURNS[0]),
    ));
    let runner = Daemon::start(runner_opts);
    let runner_client = runner.connect().await;
    let runner_env = runner_client.welcome().environment_id.clone();
    enable_remote_agents(&runner_client, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let client = flow.daemon.connect_desktop(None).await;
    until_connected(&client).await;
    let project = flow.open_project(&client).await;
    allow_project(&client, &project.id, &runner_env).await;
    let (_parent, captain) =
        start_held_session(&flow, &client, &project, "full-access", "h4-parent", 0).await;

    let (ok, started, stderr) = run_agent_cli_json(
        &flow,
        &captain,
        &["sessions", "start", "--on", "box", "--prompt", "Initial"],
    );
    assert!(ok, "{stderr}");
    let child = started["sessionId"].as_str().unwrap().to_owned();
    let running = wait_for_link_state(&client, &child, |s| s == RemoteChildState::Running).await;
    let remote_sid = running
        .remote_session_id
        .expect("running remote session id");

    client
        .call::<MachinesDisconnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();

    for prompt in ["Steer one", "Steer two must stay cancelled"] {
        let (ok_s, _, err_s) = run_agent_cli_json(
            &flow,
            &captain,
            &["sessions", "send", "--to", &child, "--prompt", prompt],
        );
        assert!(ok_s, "{err_s}");
    }

    client
        .call::<MachinesConnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    until_connected(&client).await;

    reached_daemon(&runner, "remote_agents.runner.after_send").await;
    let (ok_pause, _, stderr_pause) = run_agent_cli_json(&flow, &captain, &["sessions", "pause"]);
    assert!(ok_pause, "{stderr_pause}");

    release_daemon(&runner, "remote_agents.runner.after_send");
    release_daemon(&runner, HELD_TURNS[0]);
    wait_for_link_state(&client, &child, |s| {
        matches!(s, RemoteChildState::Stopped | RemoteChildState::Idle)
    })
    .await;
    super::edge_cases::settle_monitor_ticks(400).await;

    let remote_val = Follower::new(&runner_client, &remote_sid).await.value;
    assert!(
        !contains_prompt(&remote_val, "Steer two must stay cancelled"),
        "second steer cancelled by pause must never be dispatched to the runner"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn h5_crash_after_send_accepted_still_recovers_running_turn_on_restart() {
    let runner_fake = Fake::claude(&["jobs/turn-full.jsonl", "jobs/held-full.jsonl"]);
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
        &[
            "jobs/held-full.jsonl",
            "jobs/turn-full.jsonl",
            "jobs/turn-full.jsonl",
        ],
        &[(
            "MINICODE_TEST_PAUSE",
            &format!("{},remote_agents.origin.after_send_marked", HELD_TURNS[0]),
        )],
    );
    let client = flow.daemon.connect_desktop(None).await;
    until_connected(&client).await;
    let project = flow.open_project(&client).await;
    allow_project(&client, &project.id, &runner_env).await;
    let (parent, captain) =
        start_held_session(&flow, &client, &project, "full-access", "h5-parent", 0).await;

    let (ok, started, stderr) = run_agent_cli_json(
        &flow,
        &captain,
        &["sessions", "start", "--on", "box", "--prompt", "Turn 1"],
    );
    assert!(ok, "{stderr}");
    let child = started["sessionId"].as_str().unwrap().to_owned();
    let settled = wait_for_link_state(&client, &child, |s| s == RemoteChildState::Idle).await;
    let first_turn = settled.last_observed_turn.clone().expect("first turn id");

    let (ok_send, _, stderr_send) = run_agent_cli_json(
        &flow,
        &captain,
        &["sessions", "send", "--to", &child, "--prompt", "Turn 2"],
    );
    assert!(ok_send, "{stderr_send}");

    reached_daemon(&flow.daemon, "remote_agents.origin.after_send_marked").await;
    let mid_link = wait_for_link(&client, &child, |_| true).await;
    assert_eq!(
        mid_link.state,
        RemoteChildState::Running,
        "link must already be durably Running once send is claimed/accepted"
    );
    release(&flow, HELD_TURNS[0]);
    Follower::new(&client, &parent)
        .await
        .until("parent finishes Turn 1 report before crash", |v| {
            idle(v) && v.session.blocks.len() >= 4
        })
        .await;
    flow.daemon.kill9();
    release_daemon(&flow.daemon, "remote_agents.origin.after_send_marked");
    flow.daemon.restart();

    let client = flow.daemon.connect_desktop(None).await;
    until_connected(&client).await;

    release_daemon(&runner, HELD_TURNS[0]);
    wait_for_link(&client, &child, |latest| {
        latest.state == RemoteChildState::Idle
            && latest.last_observed_turn.as_deref() != Some(first_turn.as_str())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn h6_replay_of_accepted_send_succeeds_even_after_another_child_takes_slot() {
    let runner_fake = Fake::claude(&[
        "jobs/turn-full.jsonl",
        "jobs/turn-full.jsonl",
        "jobs/turn-full.jsonl",
        "jobs/held-full.jsonl",
    ]);
    let mut runner_opts = runner_fake.options();
    runner_opts.env.push((
        "MINICODE_TEST_PAUSE".to_owned(),
        format!("{},remote_agents.runner.after_send", HELD_TURNS[0]),
    ));
    let runner = Daemon::start(runner_opts);
    let runner_client = runner.connect().await;
    let runner_env = runner_client.welcome().environment_id.clone();
    enable_remote_agents(&runner_client, 2).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl", "jobs/turn-full.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let client = flow.daemon.connect_desktop(None).await;
    until_connected(&client).await;
    let project = flow.open_project(&client).await;
    allow_project(&client, &project.id, &runner_env).await;
    let (parent, captain) =
        start_held_session(&flow, &client, &project, "full-access", "h6-parent", 0).await;

    let (ok_a, started_a, stderr_a) = run_agent_cli_json(
        &flow,
        &captain,
        &["sessions", "start", "--on", "box", "--prompt", "A turn 1"],
    );
    assert!(ok_a, "{stderr_a}");
    let child_a = started_a["sessionId"].as_str().unwrap().to_owned();
    let settled_a = wait_for_link_state(&client, &child_a, |s| s == RemoteChildState::Idle).await;
    let first_turn_a = settled_a
        .last_observed_turn
        .clone()
        .expect("A first turn id");
    let a_sid = settled_a.remote_session_id.expect("A remote session id");

    let (ok_b, started_b, stderr_b) = run_agent_cli_json(
        &flow,
        &captain,
        &["sessions", "start", "--on", "box", "--prompt", "B turn 1"],
    );
    assert!(ok_b, "{stderr_b}");
    let child_b = started_b["sessionId"].as_str().unwrap().to_owned();
    let settled_b = wait_for_link_state(&client, &child_b, |s| s == RemoteChildState::Idle).await;
    let b_sid = settled_b.remote_session_id.expect("B remote session id");

    enable_remote_agents(&runner_client, 1).await;

    let (ok_send, _, stderr_send) = run_agent_cli_json(
        &flow,
        &captain,
        &["sessions", "send", "--to", &child_a, "--prompt", "A turn 2"],
    );
    assert!(ok_send, "{stderr_send}");

    reached_daemon(&runner, "remote_agents.runner.after_send").await;
    client
        .call::<MachinesDisconnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    release_daemon(&runner, "remote_agents.runner.after_send");

    Follower::new(&runner_client, &a_sid)
        .await
        .until("A turn 2 settles on runner", |v| {
            idle(v) && contains_prompt(v, "A turn 2")
        })
        .await;

    command::<SessionsSend>(
        &runner_client,
        "b-occupies-slot",
        json!({ "sessionId": b_sid, "text": "B holds single runner slot" }),
    )
    .await
    .unwrap();
    Follower::new(&runner_client, &b_sid)
        .await
        .until("B starts holding runner slot", |v| {
            !idle(v) && contains_prompt(v, "B holds single runner slot")
        })
        .await;

    client
        .call::<MachinesConnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    until_connected(&client).await;

    wait_for_link(&client, &child_a, |link| {
        link.last_observed_turn.as_deref() != Some(first_turn_a.as_str())
    })
    .await;

    release(&flow, HELD_TURNS[0]);
    let mut parent_follower = Follower::new(&client, &parent).await;
    parent_follower.until("parent turn ends", idle).await;
    super::edge_cases::settle_monitor_ticks(600).await;
    let parent_val = Follower::new(&client, &parent).await.value;
    let refused = parent_val.session.blocks.iter().any(|b| match &**b {
        Block::User(u) => u
            .agent_messages
            .iter()
            .any(|m| m.from == child_a && m.body.contains("was refused")),
        _ => false,
    });
    assert!(
        !refused,
        "replaying an already-accepted send for A while B occupies the slot must not report a refusal"
    );
    release_daemon(&runner, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn h2_paused_tree_refuses_new_remote_start_and_send_without_persisting() {
    let runner_fake = Fake::claude(&["jobs/turn-full.jsonl"]);
    let runner = Daemon::start(runner_fake.options());
    let runner_client = runner.connect().await;
    let runner_env = runner_client.welcome().environment_id.clone();
    enable_remote_agents(&runner_client, 2).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let client = flow.daemon.connect_desktop(None).await;
    until_connected(&client).await;
    let project = flow.open_project(&client).await;
    allow_project(&client, &project.id, &runner_env).await;
    let (parent, env) = start_held_session(
        &flow,
        &client,
        &project,
        "full-access",
        "h2-paused-admit",
        0,
    )
    .await;

    let (ok, started, stderr) = run_agent_cli_json(
        &flow,
        &env,
        &[
            "sessions",
            "start",
            "--on",
            "box",
            "--prompt",
            "first child",
        ],
    );
    assert!(ok, "{stderr}");
    let existing_child = started["sessionId"].as_str().unwrap().to_owned();
    wait_for_link_state(&client, &existing_child, |s| s == RemoteChildState::Idle).await;

    let (ok_pause, _, stderr_pause) = run_agent_cli_json(&flow, &env, &["sessions", "pause"]);
    assert!(ok_pause, "{stderr_pause}");

    let (ok_start2, _, err_start2) = run_agent_cli_json(
        &flow,
        &env,
        &[
            "sessions",
            "start",
            "--on",
            "box",
            "--prompt",
            "must be refused while paused",
        ],
    );
    assert!(!ok_start2, "starting remote child in paused tree must fail");
    assert!(
        err_start2.contains("resume the paused tree"),
        "expected tree_paused error, got: {err_start2}"
    );

    let (ok_send2, _, err_send2) = run_agent_cli_json(
        &flow,
        &env,
        &[
            "sessions",
            "send",
            "--to",
            &existing_child,
            "--prompt",
            "follow-up while paused",
        ],
    );
    assert!(
        !ok_send2,
        "sending to remote child in paused tree must fail"
    );
    assert!(
        err_send2.contains("resume the paused tree"),
        "expected tree_paused error, got: {err_send2}"
    );

    let listed = client
        .call::<RemoteAgentsList>(RemoteAgentListParams {
            app: None,
            parent_session_id: Some(parent),
            include_archived: true,
        })
        .await
        .unwrap();
    assert_eq!(
        listed.children.len(),
        1,
        "refused remote start must not persist a link"
    );
    assert_eq!(runner_fake.starts().len(), 1);
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn h3_preemptive_stop_suppresses_later_send_and_stale_turn_stop_keeps_next_turn() {
    let runner_fake = Fake::claude(&["jobs/turn-full.jsonl", "jobs/held-full.jsonl"]);
    let mut runner_opts = runner_fake.options();
    runner_opts
        .env
        .push(("MINICODE_TEST_PAUSE".to_owned(), HELD_TURNS[0].to_owned()));
    let runner = Daemon::start(runner_opts);
    let runner_client = runner.connect().await;
    let runner_env = runner_client.welcome().environment_id.clone();
    enable_remote_agents(&runner_client, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let client = flow.daemon.connect_desktop(None).await;
    until_connected(&client).await;
    let project = flow.open_project(&client).await;
    allow_project(&client, &project.id, &runner_env).await;
    let (_parent, env) =
        start_held_session(&flow, &client, &project, "full-access", "h3-preempt", 0).await;

    let (ok, started, stderr) = run_agent_cli_json(
        &flow,
        &env,
        &["sessions", "start", "--on", "box", "--prompt", "turn 1"],
    );
    assert!(ok, "{stderr}");
    let child_id = started["sessionId"].as_str().unwrap().to_owned();
    let settled = wait_for_link(&client, &child_id, |l| {
        l.state == RemoteChildState::Idle && l.last_observed_turn.is_some()
    })
    .await;
    let remote_sid = settled.remote_session_id.clone().unwrap();
    let turn1_anchor = settled.last_observed_turn.clone().unwrap();

    let runner_bridge = TestClient::connect(
        Endpoint::Socket(runner.endpoint().socket),
        ClientOptions {
            id: "bridge-h3-test".to_owned(),
            kind: ClientKind::Bridge,
            name: "bridge".to_owned(),
            app: None,
            device: None,
            version: None,
            stamp: None,
            grant: None,
            features: Vec::new(),
            observer: None,
        },
    )
    .await
    .unwrap();

    let unseen_cmd = "unseen-send-cmd-1".to_owned();
    runner_bridge
        .call::<RemoteAgentsTurnStop>(RemoteAgentTurnStopParams {
            app: Some(AppId::MINICODE),
            child_id: child_id.clone(),
            session_id: Some(remote_sid.clone()),
            command_id: Some("preempt-stop-1".to_owned()),
            target_turn: None,
            target_command_id: Some(unseen_cmd.clone()),
        })
        .await
        .unwrap();

    runner_bridge
        .call::<RemoteAgentsTurnSend>(RemoteAgentTurnSendParams {
            app: Some(AppId::MINICODE),
            child_id: child_id.clone(),
            session_id: remote_sid.clone(),
            text: "late send that must be a noop".to_owned(),
            command_id: unseen_cmd,
            steer: false,
        })
        .await
        .unwrap();
    assert_eq!(
        runner_fake.starts().len(),
        1,
        "preemptive stop must make later arrival of that send command a no-op"
    );

    command::<SessionsSend>(
        &runner_client,
        "direct-turn-2",
        json!({ "sessionId": remote_sid, "text": "direct turn 2" }),
    )
    .await
    .unwrap();
    reached_daemon(&runner, HELD_TURNS[0]).await;

    runner_bridge
        .call::<RemoteAgentsTurnStop>(RemoteAgentTurnStopParams {
            app: Some(AppId::MINICODE),
            child_id: child_id.clone(),
            session_id: Some(remote_sid.clone()),
            command_id: Some("stale-turn1-stop".to_owned()),
            target_turn: Some(turn1_anchor),
            target_command_id: None,
        })
        .await
        .unwrap();
    super::edge_cases::settle_monitor_ticks(300).await;
    let live = Follower::new(&runner_client, &remote_sid).await.value;
    assert_eq!(
        live.status,
        minicode_protocol::sessions::SessionStatus::Running,
        "retrying a stop bound to settled turn 1 must leave turn 2 running"
    );

    release_daemon(&runner, HELD_TURNS[0]);
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_after_runner_dies_before_the_first_turn_ends_the_child_without_running_it() {
    let runner_fake = Fake::claude(&["jobs/turn-full.jsonl"]);
    let mut runner_opts = runner_fake.options();
    runner_opts.env.push((
        "MINICODE_TEST_PAUSE".to_owned(),
        "remote_agents.runner.before_first_turn".to_owned(),
    ));
    let mut runner = Daemon::start(runner_opts);
    let runner_client = runner.connect().await;
    let runner_env = runner_client.welcome().environment_id.clone();
    enable_remote_agents(&runner_client, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let client = flow.daemon.connect_desktop(None).await;
    until_connected(&client).await;
    let project = flow.open_project(&client).await;
    allow_project(&client, &project.id, &runner_env).await;
    let (_parent, captain) =
        start_held_session(&flow, &client, &project, "full-access", "dead-runner", 0).await;

    let (ok, started, stderr) = run_agent_cli_json(
        &flow,
        &captain,
        &["sessions", "start", "--on", "box", "--prompt", "Never run"],
    );
    assert!(ok, "{stderr}");
    let child = started["sessionId"].as_str().unwrap().to_owned();
    reached_daemon(&runner, "remote_agents.runner.before_first_turn").await;
    runner.kill9();

    let (ok_pause, _, stderr_pause) = run_agent_cli_json(&flow, &captain, &["sessions", "pause"]);
    assert!(ok_pause, "{stderr_pause}");
    release_daemon(&runner, "remote_agents.runner.before_first_turn");
    runner.restart();
    let _runner_client = runner.connect().await;
    until_connected(&client).await;

    wait_for_link_state(&client, &child, |s| s == RemoteChildState::Stopped).await;
    assert_eq!(
        runner_fake.starts().len(),
        0,
        "a child stopped before its first turn must never run it"
    );
    release(&flow, HELD_TURNS[0]);
}
