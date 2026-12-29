use minicode_protocol::remote::{MachineIdParams, MachinesConnect, MachinesDisconnect};
use minicode_protocol::remote_agents::RemoteChildState;
use serde_json::json;

use super::{enable_remote_agents, release_daemon, run_agent_cli_json, wait_for_link_state};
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
    let offline =
        wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Offline).await;
    assert!(offline.last_seen_at.is_some());

    let (ok_get_off, got_off, _) =
        run_agent_cli_json(&flow, &env, &["sessions", "get", "--sessionId", &child_id]);
    assert!(ok_get_off);
    assert_eq!(
        got_off["workState"],
        json!("working"),
        "offline child must still count as working"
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

    let (ok_stop_off, _, stderr) =
        run_agent_cli_json(&flow, &env, &["sessions", "stop", "--sessionId", &child_id]);
    assert!(ok_stop_off, "{stderr}");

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
