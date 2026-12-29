use minicode_protocol::remote::{
    MachineIdParams, MachinesConnect, MachinesDisconnect, MachinesRemove,
};
use minicode_protocol::remote_agents::RemoteChildState;
use serde_json::json;

use super::{
    enable_remote_agents, release_daemon, run_agent_cli_json, wait_for_link, wait_for_link_state,
};
use crate::flow::agents::{HELD_TURNS, release};
use crate::jobs::two_daemon::{allow_project, bridged_flow, start_held_session};
use crate::remote::gateway::until_connected;
use crate::support::daemon::Daemon;
use crate::support::fake::Fake;

#[tokio::test(flavor = "multi_thread")]
async fn remote_child_list_get_read_send_stop_ask_refusal_and_offline_stop() {
    let runner_fake = Fake::claude(&["agents/operator.jsonl", "flow/turn.jsonl"]);
    let mut runner_opts = runner_fake.options();
    runner_opts
        .env
        .push(("MINICODE_TEST_PAUSE".to_owned(), HELD_TURNS[0].to_owned()));
    let runner = Daemon::start(runner_opts);
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_remote_agents(&runner_cli, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["agents/operator.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let origin_cli = flow.daemon.connect().await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_session_id, env) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "fullAccess",
        "create-follow",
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
            "--name",
            "Remote Worker",
            "--prompt",
            "initial work",
        ],
    );
    assert!(ok, "{stderr}");
    let child_id = started["sessionId"].as_str().unwrap().to_owned();
    let _ = wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Running).await;

    let (ok_list, listed, stderr) = run_agent_cli_json(&flow, &env, &["sessions", "list"]);
    assert!(ok_list, "{stderr}");
    let found = listed["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["sessionId"].as_str() == Some(child_id.as_str()))
        .expect("remote child must appear in sessions list");
    assert_eq!(found["machine"], json!("box"));

    let (ok_get, got, stderr) =
        run_agent_cli_json(&flow, &env, &["sessions", "get", "--sessionId", &child_id]);
    assert!(ok_get, "{stderr}");
    assert_eq!(got["machine"], json!("box"));
    assert_eq!(got["workState"], json!("working"));

    let (ok_ask, _, stderr_ask) = run_agent_cli_json(
        &flow,
        &env,
        &[
            "sessions",
            "ask",
            "--to",
            &child_id,
            "--prompt",
            "which option?",
        ],
    );
    assert!(!ok_ask);
    assert!(
        stderr_ask.contains("sessions send"),
        "sessions ask on remote child must hint to use sessions send: {stderr_ask}"
    );

    origin_cli
        .call::<MachinesDisconnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    let offline = wait_for_link(&origin_cli, &child_id, |l| {
        l.offline && l.state == RemoteChildState::Running
    })
    .await;
    assert!(offline.last_seen_at.is_some());

    let (ok_get_off, got_off, _) =
        run_agent_cli_json(&flow, &env, &["sessions", "get", "--sessionId", &child_id]);
    assert!(ok_get_off);
    assert_eq!(got_off["offline"], json!(true));
    assert_eq!(
        got_off["workState"],
        json!("working"),
        "offline running child must still count as working"
    );

    let (ok_send_off, _, stderr) = run_agent_cli_json(
        &flow,
        &env,
        &[
            "sessions",
            "send",
            "--to",
            &child_id,
            "--prompt",
            "queued before stop",
        ],
    );
    assert!(ok_send_off, "{stderr}");

    let (ok_stop_off, stop_val, stderr) =
        run_agent_cli_json(&flow, &env, &["sessions", "stop", "--sessionId", &child_id]);
    assert!(ok_stop_off, "{stderr}");
    assert_eq!(stop_val["stopped"], json!(false));
    assert_eq!(stop_val["stopStored"], json!(true));

    release_daemon(&runner, HELD_TURNS[0]);
    origin_cli
        .call::<MachinesConnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    until_connected(&origin_cli).await;

    let settled = wait_for_link_state(&origin_cli, &child_id, |s| {
        matches!(s, RemoteChildState::Idle | RemoteChildState::Stopped)
    })
    .await;
    assert_ne!(settled.state, RemoteChildState::Running);

    let (ok_read, read_val, stderr) =
        run_agent_cli_json(&flow, &env, &["sessions", "read", "--sessionId", &child_id]);
    assert!(ok_read, "{stderr}");
    assert!(read_val["turns"].is_array());

    let (ok_force, _, stderr_force) = run_agent_cli_json(
        &flow,
        &env,
        &[
            "sessions",
            "archive",
            "--sessionId",
            &child_id,
            "--force",
            "true",
        ],
    );
    assert!(!ok_force);
    assert!(
        stderr_force.contains("force") || stderr_force.contains("user"),
        "agent must not be allowed to pass --force: {stderr_force}"
    );

    let (ok_arch, _, stderr_arch) = run_agent_cli_json(
        &flow,
        &env,
        &["sessions", "archive", "--sessionId", &child_id],
    );
    assert!(ok_arch, "{stderr_arch}");
    let _ = wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Archived).await;

    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_on_second_turn_and_idle_offline_reconnect_preserve_state() {
    let runner_fake = Fake::claude(&["flow/turn.jsonl", "agents/operator.jsonl"]);
    let mut runner_opts = runner_fake.options();
    runner_opts
        .env
        .push(("MINICODE_TEST_PAUSE".to_owned(), HELD_TURNS[0].to_owned()));
    let runner = Daemon::start(runner_opts);
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_remote_agents(&runner_cli, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["agents/operator.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let origin_cli = flow.daemon.connect().await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_session_id, env) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "fullAccess",
        "create-turn2-stop",
        0,
    )
    .await;

    let (ok, started, stderr) = run_agent_cli_json(
        &flow,
        &env,
        &["sessions", "start", "--on", "box", "--prompt", "turn 1"],
    );
    assert!(ok, "{stderr}");
    let child_id = started["sessionId"].as_str().unwrap().to_owned();
    let _ = wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Idle).await;

    origin_cli
        .call::<MachinesDisconnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    let idle_off = wait_for_link(&origin_cli, &child_id, |l| {
        l.offline && l.state == RemoteChildState::Idle
    })
    .await;
    assert_eq!(idle_off.state, RemoteChildState::Idle);
    let (ok_get, got_off, _) =
        run_agent_cli_json(&flow, &env, &["sessions", "get", "--sessionId", &child_id]);
    assert!(ok_get);
    assert_eq!(got_off["workState"], json!("idle"));
    assert_eq!(got_off["offline"], json!(true));

    origin_cli
        .call::<MachinesConnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    until_connected(&origin_cli).await;
    let idle_back = wait_for_link(&origin_cli, &child_id, |l| {
        !l.offline && l.state == RemoteChildState::Idle
    })
    .await;
    assert_eq!(idle_back.state, RemoteChildState::Idle);

    let (ok_send, _, stderr) = run_agent_cli_json(
        &flow,
        &env,
        &[
            "sessions",
            "send",
            "--to",
            &child_id,
            "--prompt",
            "turn 2 held",
        ],
    );
    assert!(ok_send, "{stderr}");
    let _ = wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Running).await;

    let (ok_stop, stop_val, stderr) =
        run_agent_cli_json(&flow, &env, &["sessions", "stop", "--sessionId", &child_id]);
    assert!(ok_stop, "{stderr}");
    assert_eq!(stop_val["stopped"], json!(false));
    assert_eq!(stop_val["stopStored"], json!(true));

    release_daemon(&runner, HELD_TURNS[0]);
    let stopped =
        wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Stopped).await;
    assert_eq!(stopped.state, RemoteChildState::Stopped);

    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn queued_message_waits_for_running_turn_then_starts_next_turn() {
    let runner_fake = Fake::claude(&["agents/operator.jsonl", "flow/turn.jsonl"]);
    let mut runner_opts = runner_fake.options();
    runner_opts
        .env
        .push(("MINICODE_TEST_PAUSE".to_owned(), HELD_TURNS[0].to_owned()));
    let runner = Daemon::start(runner_opts);
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_remote_agents(&runner_cli, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["agents/operator.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let origin_cli = flow.daemon.connect().await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_session_id, env) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "fullAccess",
        "create-queue",
        0,
    )
    .await;

    let (ok, started, stderr) = run_agent_cli_json(
        &flow,
        &env,
        &["sessions", "start", "--on", "box", "--prompt", "turn 1"],
    );
    assert!(ok, "{stderr}");
    let child_id = started["sessionId"].as_str().unwrap().to_owned();
    let _ = wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Running).await;

    let (ok_q, _, stderr_q) = run_agent_cli_json(
        &flow,
        &env,
        &[
            "sessions",
            "send",
            "--to",
            &child_id,
            "--mode",
            "queue",
            "--prompt",
            "queued turn 2",
        ],
    );
    assert!(ok_q, "{stderr_q}");

    release_daemon(&runner, HELD_TURNS[0]);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
    while runner_fake.starts().len() < 2 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "queued follow-up message must start a second turn after turn 1 settles"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    let _ = wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Idle).await;
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_machine_while_child_works_ends_child_as_lost() {
    let runner_fake = Fake::claude(&["agents/operator.jsonl"]);
    let mut runner_opts = runner_fake.options();
    runner_opts
        .env
        .push(("MINICODE_TEST_PAUSE".to_owned(), HELD_TURNS[0].to_owned()));
    let runner = Daemon::start(runner_opts);
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_remote_agents(&runner_cli, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["agents/operator.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let origin_cli = flow.daemon.connect().await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_session_id, env) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "fullAccess",
        "create-rm-machine",
        0,
    )
    .await;

    let (ok, started, stderr) = run_agent_cli_json(
        &flow,
        &env,
        &["sessions", "start", "--on", "box", "--prompt", "working"],
    );
    assert!(ok, "{stderr}");
    let child_id = started["sessionId"].as_str().unwrap().to_owned();
    let _ = wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Running).await;

    origin_cli
        .call::<MachinesRemove>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();

    let failed =
        wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Failed).await;
    assert!(
        failed
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("removed") && !e.contains("deleted")),
        "removed machine must end child as lost with removed reason, not deleted: {:?}",
        failed.last_error
    );

    release_daemon(&runner, HELD_TURNS[0]);
    release(&flow, HELD_TURNS[0]);
}
