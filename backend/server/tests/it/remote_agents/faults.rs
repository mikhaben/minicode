use std::fs;

use minicode_client::Step;
use minicode_protocol::remote::{MachineIdParams, MachinesConnect, MachinesDisconnect};
use minicode_protocol::remote_agents::RemoteChildState;
use minicode_protocol::sessions::{
    AttrValue, SessionSync, SessionTopic, SessionTopicParams, SessionView,
};

use super::{
    enable_remote_agents, find_remote_checkout, reached_daemon, release_daemon, run_agent_cli_json,
    wait_for_link, wait_for_link_state,
};
use crate::flow::agents::{HELD_TURNS, release};
use crate::jobs::two_daemon::{allow_project, bridged_flow, start_held_session};
use crate::remote::gateway::until_connected;
use crate::support::daemon::Daemon;
use crate::support::fake::Fake;

#[tokio::test(flavor = "multi_thread")]
async fn lost_answers_for_prepare_send_steer_and_snapshot_recover_without_duplicates() {
    let runner_fake = Fake::claude(&["agents/operator.jsonl", "flow/turn.jsonl"]);
    let mut runner_opts = runner_fake.options();
    runner_opts.env.push((
        "MINICODE_TEST_PAUSE".to_owned(),
        format!(
            "{},remote_agents.runner.after_prepare,remote_agents.runner.after_send,remote_agents.runner.after_snapshot",
            HELD_TURNS[0]
        ),
    ));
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
        "create-lost-ans",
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

    reached_daemon(&runner, "remote_agents.runner.after_prepare").await;
    origin_cli
        .call::<MachinesDisconnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    release_daemon(&runner, "remote_agents.runner.after_prepare");
    origin_cli
        .call::<MachinesConnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    until_connected(&origin_cli).await;

    let running =
        wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Running).await;
    assert!(running.remote_session_id.is_some());
    assert_eq!(
        runner_fake.starts().len(),
        1,
        "lost prepare answer must replay idempotently without a second session"
    );

    let (ok_steer, _, stderr_steer) = run_agent_cli_json(
        &flow,
        &env,
        &[
            "sessions",
            "send",
            "--to",
            &child_id,
            "--prompt",
            "steer while running",
        ],
    );
    assert!(ok_steer, "{stderr_steer}");
    reached_daemon(&runner, "remote_agents.runner.after_send").await;
    origin_cli
        .call::<MachinesDisconnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    release_daemon(&runner, "remote_agents.runner.after_send");
    origin_cli
        .call::<MachinesConnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    until_connected(&origin_cli).await;

    let wt = find_remote_checkout(&runner);
    fs::write(wt.join("after-lost.txt"), "ok\n").unwrap();
    release_daemon(&runner, HELD_TURNS[0]);

    reached_daemon(&runner, "remote_agents.runner.after_snapshot").await;
    origin_cli
        .call::<MachinesDisconnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    release_daemon(&runner, "remote_agents.runner.after_snapshot");
    origin_cli
        .call::<MachinesConnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    until_connected(&origin_cli).await;

    let settled = wait_for_link(&origin_cli, &child_id, |l| {
        l.state == RemoteChildState::Idle && l.return_branch.is_some()
    })
    .await;
    assert!(settled.return_branch.is_some());

    let (ok_send2, _, stderr_send2) = run_agent_cli_json(
        &flow,
        &env,
        &[
            "sessions",
            "send",
            "--to",
            &child_id,
            "--prompt",
            "turn 2 after idle",
        ],
    );
    assert!(ok_send2, "{stderr_send2}");
    let _ = wait_for_link(&origin_cli, &child_id, |l| {
        l.state == RemoteChildState::Idle && l.last_observed_turn != settled.last_observed_turn
    })
    .await;
    assert_eq!(
        runner_fake.starts().len(),
        2,
        "lost steer and send answers must never duplicate turns"
    );

    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn daemon_restarts_after_upload_and_prepare_still_complete_once() {
    let runner_fake = Fake::claude(&["flow/turn.jsonl"]);
    let mut runner_opts = runner_fake.options();
    runner_opts.env.push((
        "MINICODE_TEST_PAUSE".to_owned(),
        "remote_agents.runner.after_prepare".to_owned(),
    ));
    let mut runner = Daemon::start(runner_opts);
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_remote_agents(&runner_cli, 1).await;

    let (_tools, mut flow) = bridged_flow(
        &runner,
        &runner_env,
        &["agents/operator.jsonl"],
        &[(
            "MINICODE_TEST_PAUSE",
            &format!("{},remote_agents.origin.after_upload", HELD_TURNS[0]),
        )],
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
        "create-restart",
        0,
    )
    .await;

    let (ok, started, stderr) = run_agent_cli_json(
        &flow,
        &env,
        &["sessions", "start", "--on", "box", "--prompt", "survive"],
    );
    assert!(ok, "{stderr}");
    let child_id = started["sessionId"].as_str().unwrap().to_owned();

    reached_daemon(&flow.daemon, "remote_agents.origin.after_upload").await;
    flow.daemon.stop();
    release_daemon(&flow.daemon, "remote_agents.origin.after_upload");
    flow.daemon.restart();
    let origin_cli = flow.daemon.connect().await;
    until_connected(&origin_cli).await;

    reached_daemon(&runner, "remote_agents.runner.after_prepare").await;
    runner.stop();
    release_daemon(&runner, "remote_agents.runner.after_prepare");
    runner.restart();
    let _runner_cli = runner.connect().await;
    until_connected(&origin_cli).await;

    let done = wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Idle).await;
    assert!(done.remote_session_id.is_some());
    assert_eq!(
        runner_fake.starts().len(),
        1,
        "restarting origin and runner during start must run exactly one turn"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn old_session_woken_after_worktree_reuse_is_refused_with_checkout_released() {
    let runner_fake = Fake::claude(&[
        "flow/turn.jsonl",
        "flow/turn.jsonl",
        "flow/turn.jsonl",
        "flow/turn.jsonl",
    ]);
    let runner = Daemon::start(runner_fake.options());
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
        "create-reuse",
        0,
    )
    .await;

    let mut first_id = String::new();
    let mut first_remote_sid = String::new();
    for idx in 0..4 {
        let (ok, started, stderr) = run_agent_cli_json(
            &flow,
            &env,
            &[
                "sessions",
                "start",
                "--on",
                "box",
                "--prompt",
                &format!("slot run {idx}"),
            ],
        );
        assert!(ok, "{stderr}");
        let id = started["sessionId"].as_str().unwrap().to_owned();
        let done = wait_for_link_state(&origin_cli, &id, |s| s == RemoteChildState::Idle).await;
        if idx == 0 {
            first_id = id.clone();
            first_remote_sid = done.remote_session_id.clone().unwrap();
            let (ok_arch, _, stderr_arch) =
                run_agent_cli_json(&flow, &env, &["sessions", "archive", "--sessionId", &id]);
            assert!(ok_arch, "{stderr_arch}");
            let _ =
                wait_for_link_state(&origin_cli, &id, |s| s == RemoteChildState::Archived).await;
        }
    }

    let mut sub = runner_cli
        .subscribe::<SessionTopic>(SessionTopicParams {
            app: None,
            session_id: first_remote_sid,
            view: SessionView::Full,
            window: None,
        })
        .await
        .unwrap();
    let snap = match sub.next().await {
        Step::Snapshot {
            data: SessionSync::Snapshot { value, .. },
            ..
        } => value,
        other => panic!("expected runner session snapshot, got {other:?}"),
    };
    assert_eq!(
        snap.attributes
            .get("module:remote-agents")
            .and_then(|ns| ns.get("checkout_released")),
        Some(&AttrValue::Bool(true)),
        "old runner session must record checkout_released once its slot is reused"
    );

    let (ok_wake, _, stderr_wake) = run_agent_cli_json(
        &flow,
        &env,
        &[
            "sessions",
            "send",
            "--to",
            &first_id,
            "--prompt",
            "wake archived child",
        ],
    );
    assert!(!ok_wake, "waking released/archived child must be refused");
    assert!(
        stderr_wake.contains("archived") || stderr_wake.contains("released"),
        "refusal must explain archived/released checkout: {stderr_wake}"
    );
    assert_eq!(
        runner_fake.starts().len(),
        4,
        "reused slot must never start another turn for the old child"
    );

    release(&flow, HELD_TURNS[0]);
}
