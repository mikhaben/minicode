use std::fs;

use minicode_client::{CallError, Step};
use minicode_protocol::remote::{MachineIdParams, MachinesConnect, MachinesDisconnect};
use minicode_protocol::remote_agents::RemoteChildState;
use minicode_protocol::sessions::{
    AttrValue, Block, HostSession, SessionSync, SessionTopic, SessionTopicParams, SessionView,
    SessionsSend, SessionsUpdate,
};
use serde_json::json;

use super::{
    enable_remote_agents, find_remote_checkout, reached_daemon, rearm_daemon, release_daemon,
    run_agent_cli_json, wait_for_link, wait_for_link_state,
};
use crate::flow::agents::{HELD_TURNS, release};
use crate::flow::{Follower, command, idle};
use crate::jobs::two_daemon::{allow_project, bridged_flow, run_git, start_held_session};
use crate::remote::gateway::until_connected;
use crate::support::daemon::Daemon;
use crate::support::fake::Fake;

fn times_accepted(value: &HostSession, prompt: &str) -> usize {
    let shown = value
        .session
        .blocks
        .iter()
        .filter(|block| matches!(&***block, Block::User(user) if user.text.contains(prompt)))
        .count();
    let queued = value
        .session
        .queued_messages
        .iter()
        .filter(|queued| queued.text.contains(prompt))
        .count();
    shown + queued
}

#[tokio::test(flavor = "multi_thread")]
async fn lost_answers_for_prepare_send_steer_and_snapshot_recover_without_duplicates() {
    let runner_fake = Fake::claude(&["jobs/held-full.jsonl", "jobs/held-full-second.jsonl"]);
    let mut runner_opts = runner_fake.options();
    runner_opts.env.push((
        "MINICODE_TEST_PAUSE".to_owned(),
        format!(
            "{},{},remote_agents.runner.after_prepare,remote_agents.runner.after_send,remote_agents.runner.after_send_replay,remote_agents.runner.after_snapshot",
            HELD_TURNS[0], HELD_TURNS[1]
        ),
    ));
    let runner = Daemon::start(runner_opts);
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_remote_agents(&runner_cli, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let origin_cli = flow.daemon.connect_desktop(None).await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_session_id, env) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "full-access",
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
    reached_daemon(&runner, "remote_agents.runner.after_send_replay").await;
    release_daemon(&runner, "remote_agents.runner.after_send_replay");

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

    rearm_daemon(&runner, "remote_agents.runner.after_send");
    rearm_daemon(&runner, "remote_agents.runner.after_send_replay");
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
    reached_daemon(&runner, "remote_agents.runner.after_send_replay").await;
    let retried = Follower::new(&runner_cli, settled.remote_session_id.as_ref().unwrap()).await;
    assert_eq!(
        times_accepted(&retried.value, "turn 2 after idle"),
        1,
        "the retried send must be recognised while the first one still runs"
    );
    release_daemon(&runner, "remote_agents.runner.after_send_replay");
    release_daemon(&runner, HELD_TURNS[1]);

    reached_daemon(&runner, "remote_agents.runner.after_snapshot").await;
    release_daemon(&runner, "remote_agents.runner.after_snapshot");

    let settled2 = wait_for_link(&origin_cli, &child_id, |l| {
        l.state == RemoteChildState::Idle && l.last_observed_turn != settled.last_observed_turn
    })
    .await;
    assert_eq!(
        runner_fake.starts().len(),
        2,
        "lost steer and send answers must never duplicate turns"
    );

    let remote_sid = settled2.remote_session_id.clone().unwrap();
    let ended = Follower::new(&runner_cli, &remote_sid).await.value;
    assert_eq!(
        times_accepted(&ended, "steer while running"),
        1,
        "lost steer reply must inject steer prompt exactly once"
    );
    assert_eq!(
        times_accepted(&ended, "turn 2 after idle"),
        1,
        "lost idle-send reply retried while turn 2 runs must inject prompt exactly once"
    );

    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn daemon_restarts_after_upload_and_prepare_still_complete_once() {
    let runner_fake = Fake::claude(&["jobs/turn-full.jsonl"]);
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
        &["jobs/held-full.jsonl"],
        &[(
            "MINICODE_TEST_PAUSE",
            &format!("{},remote_agents.origin.after_upload", HELD_TURNS[0]),
        )],
    );
    let origin_cli = flow.daemon.connect_desktop(None).await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_session_id, env) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "full-access",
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
    flow.daemon.kill9();
    release_daemon(&flow.daemon, "remote_agents.origin.after_upload");
    flow.daemon.restart();
    let origin_cli = flow.daemon.connect_desktop(None).await;
    until_connected(&origin_cli).await;

    reached_daemon(&runner, "remote_agents.runner.after_prepare").await;
    runner.kill9();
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
        "jobs/turn-full.jsonl",
        "jobs/turn-full.jsonl",
        "jobs/turn-full.jsonl",
        "jobs/turn-full.jsonl",
    ]);
    let runner = Daemon::start(runner_fake.options());
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_remote_agents(&runner_cli, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let origin_cli = flow.daemon.connect_desktop(None).await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_session_id, env) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "full-access",
        "create-reuse",
        0,
    )
    .await;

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
            let first_remote_sid = done.remote_session_id.clone().unwrap();
            let (ok_arch, _, stderr_arch) =
                run_agent_cli_json(&flow, &env, &["sessions", "archive", "--sessionId", &id]);
            assert!(ok_arch, "{stderr_arch}");
            let _ =
                wait_for_link_state(&origin_cli, &id, |s| s == RemoteChildState::Archived).await;

            let mut sub_before_reuse = runner_cli
                .subscribe::<SessionTopic>(SessionTopicParams {
                    app: None,
                    session_id: first_remote_sid.clone(),
                    view: SessionView::Full,
                    window: None,
                })
                .await
                .unwrap();
            let snap_before = match sub_before_reuse.next().await {
                Step::Snapshot {
                    data: SessionSync::Snapshot { value, .. },
                    ..
                } => value,
                other => panic!("expected runner session snapshot, got {other:?}"),
            };
            assert_eq!(
                snap_before
                    .attributes
                    .get("module:remote-agents")
                    .and_then(|ns| ns.get("checkout_released")),
                Some(&AttrValue::Bool(true)),
                "clean archive must freeze runner session with checkout_released before slot reuse"
            );
            command::<SessionsUpdate>(
                &runner_cli,
                "unarchive-direct-0",
                json!({
                    "projectId": snap_before.project_id,
                    "sessionId": first_remote_sid,
                    "archived": false
                }),
            )
            .await
            .unwrap();
            let direct_send = command::<SessionsSend>(
                &runner_cli,
                "direct-wake-after-archive",
                json!({
                    "sessionId": first_remote_sid,
                    "text": "try direct wake on runner"
                }),
            )
            .await;
            match direct_send {
                Err(CallError::Server(err)) => {
                    assert_eq!(
                        err.reason.as_deref(),
                        Some("checkout_released"),
                        "runner must refuse direct wake with checkout_released: {err:?}"
                    );
                }
                other => panic!("expected checkout_released refusal on direct wake, got {other:?}"),
            }
            command::<SessionsUpdate>(
                &runner_cli,
                "rearchive-direct-0",
                json!({
                    "projectId": snap_before.project_id,
                    "sessionId": first_remote_sid,
                    "archived": true
                }),
            )
            .await
            .unwrap();
        }
    }

    assert_eq!(
        runner_fake.starts().len(),
        4,
        "released runner session must never start another turn"
    );

    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn machines_list_and_status_see_saved_connected_machine() {
    let runner_fake = Fake::claude(&[]);
    let runner = Daemon::start(runner_fake.options());
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_remote_agents(&runner_cli, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let origin_cli = flow.daemon.connect_desktop(None).await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    let (_sid, env) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "full-access",
        "create-machines-c1",
        0,
    )
    .await;

    let (ok_list, listed, stderr_list) = run_agent_cli_json(&flow, &env, &["machines", "list"]);
    assert!(ok_list, "{stderr_list}");
    let machines = listed["machines"].as_array().unwrap();
    assert!(
        machines.iter().any(|m| m["name"] == "box"),
        "machines list must decode top-level array and show saved machine box: {listed}"
    );

    let (ok_status, status, stderr_status) =
        run_agent_cli_json(&flow, &env, &["machines", "status", "--name", "box"]);
    assert!(ok_status, "{stderr_status} {status}");
    assert_eq!(status["name"], "box");
    assert_eq!(status["local"], false);

    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn unreturned_edit_after_archive_blocks_slot_reuse_and_preserves_file() {
    let runner_fake = Fake::claude(&[
        "jobs/turn-full.jsonl",
        "jobs/turn-full.jsonl",
        "jobs/turn-full.jsonl",
        "jobs/turn-full.jsonl",
    ]);
    let runner = Daemon::start(runner_fake.options());
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_remote_agents(&runner_cli, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let origin_cli = flow.daemon.connect_desktop(None).await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_sid, env) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "full-access",
        "create-c2-edit",
        0,
    )
    .await;

    let mut archived_wt = None;
    for idx in 0..3 {
        let (ok, started, stderr) = run_agent_cli_json(
            &flow,
            &env,
            &[
                "sessions",
                "start",
                "--on",
                "box",
                "--prompt",
                &format!("c2 slot {idx}"),
            ],
        );
        assert!(ok, "{stderr}");
        let id = started["sessionId"].as_str().unwrap().to_owned();
        let _ = wait_for_link_state(&origin_cli, &id, |s| s == RemoteChildState::Idle).await;
        if idx == 0 {
            let wt = find_remote_checkout(&runner);
            let (ok_arch, _, stderr_arch) =
                run_agent_cli_json(&flow, &env, &["sessions", "archive", "--sessionId", &id]);
            assert!(ok_arch, "{stderr_arch}");
            let _ =
                wait_for_link_state(&origin_cli, &id, |s| s == RemoteChildState::Archived).await;
            fs::write(wt.join("unreturned-after-release.txt"), "keep me\n").unwrap();
            archived_wt = Some(wt);
        }
    }

    let (ok_fourth, started4, stderr4) = run_agent_cli_json(
        &flow,
        &env,
        &["sessions", "start", "--on", "box", "--prompt", "slot 4"],
    );
    if ok_fourth {
        let id4 = started4["sessionId"].as_str().unwrap().to_owned();
        let failed =
            wait_for_link_state(&origin_cli, &id4, |s| s == RemoteChildState::Failed).await;
        assert!(
            failed
                .last_error
                .as_deref()
                .unwrap_or("")
                .contains("remote_agent_checkouts"),
            "slot with unreturned edits must block reuse: {:?}",
            failed.last_error
        );
    } else {
        assert!(
            stderr4.contains("remote_agent_checkouts"),
            "expected remote_agent_checkouts_full refusal: {stderr4}"
        );
    }
    let wt = archived_wt.unwrap();
    assert_eq!(
        fs::read_to_string(wt.join("unreturned-after-release.txt")).unwrap(),
        "keep me\n",
        "slot reuse check must never erase unreturned edits on disk"
    );

    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn c2_edit_between_slot_clean_check_and_freeze_is_preserved() {
    let runner_fake = Fake::claude(&[
        "jobs/turn-full.jsonl",
        "jobs/turn-full.jsonl",
        "jobs/turn-full.jsonl",
        "jobs/turn-full.jsonl",
    ]);
    let mut runner_opts = runner_fake.options();
    runner_opts.env.push((
        "MINICODE_TEST_PAUSE".to_owned(),
        "remote_agents.runner.before_slot_freeze".to_owned(),
    ));
    let runner = Daemon::start(runner_opts);
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_remote_agents(&runner_cli, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let origin_cli = flow.daemon.connect_desktop(None).await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_sid, env) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "full-access",
        "create-c2-race",
        0,
    )
    .await;

    let mut slot0_wt = None;
    let mut slot0_remote_sid = None;
    for idx in 0..3 {
        let (ok, started, stderr) = run_agent_cli_json(
            &flow,
            &env,
            &[
                "sessions",
                "start",
                "--on",
                "box",
                "--prompt",
                &format!("c2-race slot {idx}"),
            ],
        );
        assert!(ok, "{stderr}");
        let id = started["sessionId"].as_str().unwrap().to_owned();
        let settled = wait_for_link_state(&origin_cli, &id, |s| s == RemoteChildState::Idle).await;
        if idx == 0 {
            slot0_wt = Some(find_remote_checkout(&runner));
            slot0_remote_sid = settled.remote_session_id;
        }
    }

    let wt = slot0_wt.expect("slot 0 worktree");
    let slot0_sid = slot0_remote_sid.expect("slot 0 remote session id");
    let slot0_project = Follower::new(&runner_cli, &slot0_sid)
        .await
        .value
        .project_id;
    command::<SessionsUpdate>(
        &runner_cli,
        "archive-slot0-directly",
        json!({ "projectId": slot0_project, "sessionId": slot0_sid, "archived": true }),
    )
    .await
    .unwrap();

    let (ok_fourth, started4, stderr4) = run_agent_cli_json(
        &flow,
        &env,
        &["sessions", "start", "--on", "box", "--prompt", "slot 4"],
    );
    assert!(ok_fourth, "{stderr4}");
    let id4 = started4["sessionId"].as_str().unwrap().to_owned();

    reached_daemon(&runner, "remote_agents.runner.before_slot_freeze").await;
    fs::write(wt.join("edit-before-freeze.txt"), "do not erase\n").unwrap();
    release_daemon(&runner, "remote_agents.runner.before_slot_freeze");

    let failed = wait_for_link_state(&origin_cli, &id4, |s| s == RemoteChildState::Failed).await;
    assert!(
        failed
            .last_error
            .as_deref()
            .unwrap_or("")
            .contains("remote_agent_checkouts"),
        "slot edited before freeze must refuse reuse: {:?}",
        failed.last_error
    );
    assert_eq!(
        fs::read_to_string(wt.join("edit-before-freeze.txt"))
            .ok()
            .as_deref(),
        Some("do not erase\n"),
        "slot picker must preserve edits written before the old session is frozen"
    );
    let slot0_after = Follower::new(&runner_cli, &slot0_sid).await.value;
    let still_frozen = slot0_after.attributes.values().any(|ns| {
        ns.get("checkout_released")
            .is_some_and(|v| matches!(v, AttrValue::Bool(true)))
    });
    assert!(
        !still_frozen,
        "slot picker must undo checkout_released freeze when post-freeze check fails"
    );

    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn queued_followup_reconciles_settled_turn_before_sending_after_reconnect() {
    let runner_fake = Fake::claude(&["jobs/held-full.jsonl", "jobs/turn-full.jsonl"]);
    let mut runner_opts = runner_fake.options();
    runner_opts.env.push((
        "MINICODE_TEST_PAUSE".to_owned(),
        format!("{},remote_agents.runner.after_snapshot", HELD_TURNS[0]),
    ));
    let runner = Daemon::start(runner_opts);
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_remote_agents(&runner_cli, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let origin_cli = flow.daemon.connect_desktop(None).await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_sid, env) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "full-access",
        "create-h5-reconcile",
        0,
    )
    .await;

    let (ok, started, stderr) = run_agent_cli_json(
        &flow,
        &env,
        &["sessions", "start", "--on", "box", "--prompt", "turn A"],
    );
    assert!(ok, "{stderr}");
    let child_id = started["sessionId"].as_str().unwrap().to_owned();
    let running =
        wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Running).await;
    let remote_sid = running.remote_session_id.unwrap();

    origin_cli
        .call::<MachinesDisconnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();

    let wt = find_remote_checkout(&runner);
    fs::write(wt.join("turn-a-only.txt"), "from turn A\n").unwrap();
    release_daemon(&runner, HELD_TURNS[0]);
    Follower::new(&runner_cli, &remote_sid)
        .await
        .until("turn A settles while the link is down", idle)
        .await;

    let (ok_q, _, stderr_q) = run_agent_cli_json(
        &flow,
        &env,
        &[
            "sessions", "send", "--to", &child_id, "--mode", "queue", "--prompt", "turn B",
        ],
    );
    assert!(ok_q, "{stderr_q}");

    origin_cli
        .call::<MachinesConnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    until_connected(&origin_cli).await;

    reached_daemon(&runner, "remote_agents.runner.after_snapshot").await;
    let snapshotted = Follower::new(&runner_cli, &remote_sid).await.value;
    assert_eq!(
        times_accepted(&snapshotted, "turn B"),
        0,
        "queued follow-up B must not be accepted before settled turn A is snapshotted"
    );
    release_daemon(&runner, "remote_agents.runner.after_snapshot");

    reached_daemon(&runner, "remote_agents.runner.after_snapshot").await;
    release_daemon(&runner, "remote_agents.runner.after_snapshot");

    let done = wait_for_link(&origin_cli, &child_id, |l| {
        l.state == RemoteChildState::Idle
            && l.return_branch.is_some()
            && runner_fake.starts().len() >= 2
    })
    .await;
    let branch = done.return_branch.unwrap();
    let show = run_git(
        &flow.project_dir,
        &["show", &format!("{branch}:turn-a-only.txt")],
    );
    assert_eq!(
        show, "from turn A\n",
        "turn A's work must be snapshotted and returned before turn B runs"
    );

    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn passive_send_to_idle_remote_child_is_refused_without_waking_it() {
    let runner_fake = Fake::claude(&["jobs/turn-full.jsonl"]);
    let runner = Daemon::start(runner_fake.options());
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_remote_agents(&runner_cli, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let origin_cli = flow.daemon.connect_desktop(None).await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_sid, env) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "full-access",
        "create-h7-passive",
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

    let (ok_passive, passive_json, stderr_passive) = run_agent_cli_json(
        &flow,
        &env,
        &[
            "sessions", "send", "--to", &child_id, "--mode", "passive", "--prompt", "fyi only",
        ],
    );
    assert!(
        !ok_passive,
        "passive send to a remote child must be refused: {passive_json} {stderr_passive}"
    );
    assert!(
        stderr_passive.contains("passive")
            || passive_json
                .to_string()
                .contains("remote_child_passive_unsupported"),
        "refusal must clearly name passive mode: {passive_json} {stderr_passive}"
    );
    assert_eq!(
        runner_fake.starts().len(),
        1,
        "refused passive send must never wake an idle remote child"
    );

    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn hard_snapshot_failure_once_does_not_loop_and_runs_queued_followup_once() {
    let runner_fake = Fake::claude(&["jobs/turn-full.jsonl", "jobs/turn-full.jsonl"]);
    let mut runner_opts = runner_fake.options();
    runner_opts.env.push((
        "MINICODE_TEST_FAULT".to_owned(),
        "remote_agents.runner.fail_snapshot_once".to_owned(),
    ));
    let runner = Daemon::start(runner_opts);
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_remote_agents(&runner_cli, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let origin_cli = flow.daemon.connect_desktop(None).await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_sid, env) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "full-access",
        "create-snap-fail-once",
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
    let after_first =
        wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Idle).await;
    assert!(
        after_first
            .last_error
            .as_deref()
            .unwrap_or("")
            .contains("simulated hard snapshot failure"),
        "hard snapshot failure must be recorded on the link: {:?}",
        after_first.last_error
    );
    let first_turn_id = after_first.last_observed_turn.clone();

    let (ok_send, _, stderr_send) = run_agent_cli_json(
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
            "turn 2 after hard failure",
        ],
    );
    assert!(ok_send, "{stderr_send}");

    runner_fake
        .wait(
            "queued follow-up after hard snapshot failure starts",
            |log| crate::support::fake::starts(log).len() >= 2,
        )
        .await;
    let _ = wait_for_link(&origin_cli, &child_id, |l| {
        l.state == RemoteChildState::Idle && l.last_observed_turn != first_turn_id
    })
    .await;
    assert_eq!(
        runner_fake.starts().len(),
        2,
        "queued follow-up must run exactly once"
    );

    release(&flow, HELD_TURNS[0]);
}
