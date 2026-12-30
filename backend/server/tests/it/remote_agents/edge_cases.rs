use std::fs;
use std::time::Duration;

use minicode_client::{RawRequest, Step};
use minicode_protocol::Method;
use minicode_protocol::remote::{
    MachineIdParams, MachinesConnect, MachinesDisconnect, MachinesRemove,
};
use minicode_protocol::remote_agents::{
    RemoteAgentDiscardCheckoutParams, RemoteAgentListParams, RemoteAgentsDiscardCheckout,
    RemoteAgentsList, RemoteChildState,
};
use minicode_protocol::sessions::{
    SessionSync, SessionTopic, SessionTopicParams, SessionView, SessionsDelete, SessionsUpdate,
};
use serde_json::json;

use super::{
    enable_remote_agents, find_remote_checkout, reached_daemon, release_daemon, run_agent_cli_json,
    wait_for_link, wait_for_link_state,
};
use crate::flow::agents::{HELD_TURNS, release};
use crate::jobs::two_daemon::{allow_project, bridged_flow, run_git, start_held_session};
use crate::remote::gateway::until_connected;
use crate::support::daemon::Daemon;
use crate::support::fake::Fake;

pub(super) async fn settle_monitor_ticks(ms: u64) {
    tokio::time::sleep(Duration::from_millis(ms)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn refused_archive_ends_then_user_discard_releases_slot() {
    let runner_fake = Fake::claude(&["jobs/held-full.jsonl", "jobs/turn-full.jsonl"]);
    let mut runner_opts = runner_fake.options();
    runner_opts.env.push((
        "MINICODE_TEST_PAUSE".to_owned(),
        format!(
            "{},remote_agents.runner.after_archive_cleanup",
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
        "create-discard",
        0,
    )
    .await;

    let (ok, started, stderr) = run_agent_cli_json(
        &flow,
        &env,
        &["sessions", "start", "--on", "box", "--prompt", "secret"],
    );
    assert!(ok, "{stderr}");
    let child_id = started["sessionId"].as_str().unwrap().to_owned();
    let _ = wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Running).await;

    let wt = find_remote_checkout(&runner);
    fs::write(wt.join(".env"), "SECRET=1\n").unwrap();
    run_git(&wt, &["add", ".env"]);
    run_git(&wt, &["commit", "-q", "-m", "secret"]);
    release_daemon(&runner, HELD_TURNS[0]);

    let _ = wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Idle).await;

    let (ok_arch, _, stderr_arch) = run_agent_cli_json(
        &flow,
        &env,
        &["sessions", "archive", "--sessionId", &child_id],
    );
    assert!(ok_arch, "{stderr_arch}");

    let kept = wait_for_link(&origin_cli, &child_id, |l| {
        l.state == RemoteChildState::Archived && l.kept_on_remote
    })
    .await;
    assert!(kept.last_error.is_some());

    origin_cli
        .call::<RemoteAgentsDiscardCheckout>(RemoteAgentDiscardCheckoutParams {
            app: None,
            child_id: child_id.clone(),
        })
        .await
        .unwrap();

    reached_daemon(&runner, "remote_agents.runner.after_archive_cleanup").await;
    assert!(
        !wt.join(".env").exists(),
        "completed discard must actually clean the worktree directory"
    );

    origin_cli
        .call::<MachinesDisconnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    release_daemon(&runner, "remote_agents.runner.after_archive_cleanup");
    settle_monitor_ticks(200).await;

    fs::write(wt.join("post-discard-work.txt"), "created after discard\n").unwrap();

    origin_cli
        .call::<MachinesConnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    until_connected(&origin_cli).await;

    let released = wait_for_link(&origin_cli, &child_id, |l| {
        l.state == RemoteChildState::Archived && !l.kept_on_remote
    })
    .await;
    assert!(!released.kept_on_remote);
    assert_eq!(
        fs::read_to_string(wt.join("post-discard-work.txt"))
            .ok()
            .as_deref(),
        Some("created after discard\n"),
        "replaying a completed discard must not erase work created after the discard"
    );

    let (ok_next, _, stderr_next) = run_agent_cli_json(
        &flow,
        &env,
        &["sessions", "start", "--on", "box", "--prompt", "after"],
    );
    assert!(
        ok_next,
        "slot must be free after user discard: {stderr_next}"
    );

    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn runner_direct_edit_archived_while_origin_offline_keeps_checkout() {
    let runner_fake = Fake::claude(&[
        "jobs/turn-full.jsonl",
        "jobs/turn-full.jsonl",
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
        "create-direct-edit",
        0,
    )
    .await;

    let mut runner_sids = Vec::new();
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
                &format!("slot {idx}"),
            ],
        );
        assert!(ok, "{stderr}");
        let cid = started["sessionId"].as_str().unwrap().to_owned();
        let done = wait_for_link_state(&origin_cli, &cid, |s| s == RemoteChildState::Idle).await;
        runner_sids.push(done.remote_session_id.unwrap());
    }

    origin_cli
        .call::<MachinesDisconnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();

    let wt0 = find_remote_checkout(&runner);
    fs::write(wt0.join("runner-only-edit.txt"), "unreturned\n").unwrap();

    let runner_projects: serde_json::Value = runner_cli
        .request(RawRequest {
            method: "projects.list".to_owned(),
            params: json!({}),
            command_id: None,
            env: None,
        })
        .await
        .unwrap();
    let runner_project_id = runner_projects[0]["id"].as_str().unwrap().to_owned();
    for (idx, sid) in runner_sids.iter().enumerate() {
        runner_cli
            .request(RawRequest {
                method: SessionsUpdate::NAME.to_owned(),
                params: json!({
                    "projectId": runner_project_id,
                    "sessionId": sid,
                    "archived": true
                }),
                command_id: Some(minicode_kernel::CommandId(format!("runner-arch-{idx}"))),
                env: None,
            })
            .await
            .unwrap();
    }

    origin_cli
        .call::<MachinesConnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    until_connected(&origin_cli).await;

    for idx in 0..2 {
        let (ok, started, stderr) = run_agent_cli_json(
            &flow,
            &env,
            &[
                "sessions",
                "start",
                "--on",
                "box",
                "--prompt",
                &format!("reuse {idx}"),
            ],
        );
        assert!(ok, "{stderr}");
        let cid = started["sessionId"].as_str().unwrap().to_owned();
        let _ = wait_for_link_state(&origin_cli, &cid, |s| s == RemoteChildState::Idle).await;
    }

    let (ok_full, started_full, _) = run_agent_cli_json(
        &flow,
        &env,
        &["sessions", "start", "--on", "box", "--prompt", "overflow"],
    );
    if ok_full {
        let cid = started_full["sessionId"].as_str().unwrap().to_owned();
        let failed =
            wait_for_link_state(&origin_cli, &cid, |s| s == RemoteChildState::Failed).await;
        assert!(
            failed
                .last_error
                .as_deref()
                .is_some_and(|e| e.contains("remote_agent_checkouts")),
            "third reuse must fail because edited slot was kept: {:?}",
            failed.last_error
        );
    }
    assert!(
        wt0.join("runner-only-edit.txt").exists(),
        "unreturned direct edit on runner must not be overwritten"
    );

    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn session_deleted_on_runner_collects_uncollected_branch_and_reports_once() {
    let runner_fake = Fake::claude(&["jobs/held-full.jsonl"]);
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
        &["jobs/held-full.jsonl"],
        &[
            ("MINICODE_TEST_PAUSE", HELD_TURNS[0]),
            ("MINICODE_TEST_REMOTE_AGENTS_TICK_MS", "100"),
        ],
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
        "create-runner-del",
        0,
    )
    .await;

    let (ok, started, stderr) = run_agent_cli_json(
        &flow,
        &env,
        &["sessions", "start", "--on", "box", "--prompt", "hello"],
    );
    assert!(ok, "{stderr}");
    let child_id = started["sessionId"].as_str().unwrap().to_owned();
    let running =
        wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Running).await;
    let remote_sid = running.remote_session_id.unwrap();

    let wt = find_remote_checkout(&runner);
    fs::write(wt.join("before-delete.txt"), "saved-work\n").unwrap();

    let runner_projects: serde_json::Value = runner_cli
        .request(RawRequest {
            method: "projects.list".to_owned(),
            params: json!({}),
            command_id: None,
            env: None,
        })
        .await
        .unwrap();
    let runner_project_id = runner_projects[0]["id"].as_str().unwrap().to_owned();
    release_daemon(&runner, HELD_TURNS[0]);
    runner_cli
        .request(RawRequest {
            method: SessionsDelete::NAME.to_owned(),
            params: json!({
                "projectId": runner_project_id,
                "sessionId": remote_sid
            }),
            command_id: Some(minicode_kernel::CommandId("del-remote-session".to_owned())),
            env: None,
        })
        .await
        .unwrap();

    let failed =
        wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Failed).await;
    assert!(
        failed
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("deleted")),
        "deleted runner session must end link as Failed naming deletion: {:?}",
        failed.last_error
    );
    assert!(
        failed.return_branch.is_some(),
        "deleted runner session with uncollected work must return its branch"
    );
    let first_updated_at = failed.updated_at;

    settle_monitor_ticks(350).await;
    let listed = origin_cli
        .call::<RemoteAgentsList>(RemoteAgentListParams {
            app: None,
            parent_session_id: None,
            include_archived: true,
        })
        .await
        .unwrap();
    let after = listed
        .children
        .into_iter()
        .find(|c| c.child_id == child_id)
        .unwrap();
    assert_eq!(
        after.updated_at, first_updated_at,
        "deleted session must not be re-reported across monitor ticks"
    );

    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn prepare_internal_error_fails_once_without_retry_loop() {
    let runner_fake = Fake::claude(&["jobs/turn-full.jsonl"]);
    let runner = Daemon::start(runner_fake.options());
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_remote_agents(&runner_cli, 1).await;

    let agents_dir = runner.data_dir().join("agents");
    fs::create_dir_all(&agents_dir).unwrap();
    fs::write(agents_dir.join("checkouts"), b"not-a-directory").unwrap();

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
        "create-internal-fail",
        0,
    )
    .await;

    let (ok, started, stderr) = run_agent_cli_json(
        &flow,
        &env,
        &["sessions", "start", "--on", "box", "--prompt", "fail once"],
    );
    assert!(ok, "{stderr}");
    let child_id = started["sessionId"].as_str().unwrap().to_owned();

    let failed =
        wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Failed).await;
    assert!(failed.last_error.is_some());
    assert!(failed.remote_session_id.is_none());

    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn removed_machine_reported_once_and_refuses_sends_and_allows_archive() {
    let runner_fake = Fake::claude(&["jobs/held-full.jsonl"]);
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
        &["jobs/held-full.jsonl"],
        &[
            ("MINICODE_TEST_PAUSE", HELD_TURNS[0]),
            ("MINICODE_TEST_REMOTE_AGENTS_TICK_MS", "100"),
        ],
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
        "create-rm-once",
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
        "removed machine must report removed and never deleted: {:?}",
        failed.last_error
    );
    let first_updated_at = failed.updated_at;

    settle_monitor_ticks(350).await;
    let listed = origin_cli
        .call::<RemoteAgentsList>(RemoteAgentListParams {
            app: None,
            parent_session_id: None,
            include_archived: true,
        })
        .await
        .unwrap();
    let after = listed
        .children
        .into_iter()
        .find(|c| c.child_id == child_id)
        .unwrap();
    assert_eq!(after.updated_at, first_updated_at);

    let (ok_send, _, stderr_send) = run_agent_cli_json(
        &flow,
        &env,
        &["sessions", "send", "--to", &child_id, "--prompt", "more"],
    );
    assert!(!ok_send);
    assert!(stderr_send.contains("removed"));

    let (ok_arch, _, stderr_arch) = run_agent_cli_json(
        &flow,
        &env,
        &["sessions", "archive", "--sessionId", &child_id],
    );
    assert!(ok_arch, "{stderr_arch}");
    let _ = wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Archived).await;

    release_daemon(&runner, HELD_TURNS[0]);
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn archive_during_prepare_after_lost_answer_returns_branch() {
    let runner_fake = Fake::claude(&["jobs/held-full.jsonl"]);
    let mut runner_opts = runner_fake.options();
    runner_opts.env.push((
        "MINICODE_TEST_PAUSE".to_owned(),
        format!("{},remote_agents.runner.after_prepare", HELD_TURNS[0]),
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
    let (parent_id, env) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "full-access",
        "create-arch-prep",
        0,
    )
    .await;

    let (ok, started, stderr) = run_agent_cli_json(
        &flow,
        &env,
        &["sessions", "start", "--on", "box", "--prompt", "lost prep"],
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

    let wt = find_remote_checkout(&runner);
    fs::write(wt.join("during-prepare.txt"), "kept\n").unwrap();

    origin_cli
        .request(RawRequest {
            method: SessionsUpdate::NAME.to_owned(),
            params: json!({
                "projectId": project.id,
                "sessionId": parent_id,
                "archived": true,
                "stopWorking": true
            }),
            command_id: Some(minicode_kernel::CommandId(
                "arch-parent-during-prep".to_owned(),
            )),
            env: None,
        })
        .await
        .unwrap();

    release_daemon(&runner, HELD_TURNS[0]);
    origin_cli
        .call::<MachinesConnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    until_connected(&origin_cli).await;

    let archived = wait_for_link(&origin_cli, &child_id, |l| {
        l.state == RemoteChildState::Archived && !l.kept_on_remote
    })
    .await;
    assert!(
        archived.return_branch.is_some(),
        "archive during prepare after lost answer must discover sessionId and return branch"
    );

    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn idle_child_deleted_on_runner_stays_idle_without_waking_parent() {
    let runner_fake = Fake::claude(&["jobs/turn-full.jsonl"]);
    let runner = Daemon::start(runner_fake.options());
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_remote_agents(&runner_cli, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl", "jobs/turn-full.jsonl"],
        &[
            ("MINICODE_TEST_PAUSE", HELD_TURNS[0]),
            ("MINICODE_TEST_REMOTE_AGENTS_TICK_MS", "100"),
        ],
    );
    let origin_cli = flow.daemon.connect_desktop(None).await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (parent_id, env) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "full-access",
        "create-idle-del",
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
            "finish cleanly",
        ],
    );
    assert!(ok, "{stderr}");
    let child_id = started["sessionId"].as_str().unwrap().to_owned();
    let idle = wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Idle).await;
    let remote_sid = idle.remote_session_id.clone().unwrap();

    let runner_projects: serde_json::Value = runner_cli
        .request(RawRequest {
            method: "projects.list".to_owned(),
            params: json!({}),
            command_id: None,
            env: None,
        })
        .await
        .unwrap();
    let runner_project_id = runner_projects[0]["id"].as_str().unwrap().to_owned();
    runner_cli
        .request(RawRequest {
            method: SessionsDelete::NAME.to_owned(),
            params: json!({
                "projectId": runner_project_id,
                "sessionId": remote_sid
            }),
            command_id: Some(minicode_kernel::CommandId(
                "del-idle-remote-session".to_owned(),
            )),
            env: None,
        })
        .await
        .unwrap();

    let noticed = wait_for_link(&origin_cli, &child_id, |l| {
        l.last_error
            .as_deref()
            .is_some_and(|e| e.contains("deleted"))
    })
    .await;
    assert_eq!(
        noticed.state,
        RemoteChildState::Idle,
        "deleting an already-idle remote session must keep state Idle instead of Failed"
    );
    let first_updated_at = noticed.updated_at;

    settle_monitor_ticks(350).await;
    let listed = origin_cli
        .call::<RemoteAgentsList>(RemoteAgentListParams {
            app: None,
            parent_session_id: None,
            include_archived: true,
        })
        .await
        .unwrap();
    let after = listed
        .children
        .into_iter()
        .find(|c| c.child_id == child_id)
        .unwrap();
    assert_eq!(after.state, RemoteChildState::Idle);
    assert_eq!(after.updated_at, first_updated_at);

    release(&flow, HELD_TURNS[0]);
    settle_monitor_ticks(250).await;
    let mut sub = origin_cli
        .subscribe::<SessionTopic>(SessionTopicParams {
            app: None,
            session_id: parent_id,
            view: SessionView::Full,
            window: None,
        })
        .await
        .unwrap();
    let parent_snap = match sub.next().await {
        Step::Snapshot {
            data: SessionSync::Snapshot { value, .. },
            ..
        } => value,
        other => panic!("expected parent session snapshot, got {other:?}"),
    };
    let serialized = serde_json::to_string(&parent_snap.session.blocks).unwrap();
    assert!(
        !serialized.contains("remote session was deleted"),
        "deleting an idle remote session must not wake the parent with a failure message: {serialized}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn c1_interrupted_discard_cleanup_retains_changed_contents() {
    let runner_fake = Fake::claude(&["jobs/held-full.jsonl"]);
    let mut runner_opts = runner_fake.options();
    runner_opts.env.push((
        "MINICODE_TEST_PAUSE".to_owned(),
        format!(
            "{},remote_agents.runner.before_archive_cleanup",
            HELD_TURNS[0]
        ),
    ));
    let mut runner = Daemon::start(runner_opts);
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
    let (_parent_id, env) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "full-access",
        "create-c1-interrupted",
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
            "secret file",
        ],
    );
    assert!(ok, "{stderr}");
    let child_id = started["sessionId"].as_str().unwrap().to_owned();
    wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Running).await;

    let wt = find_remote_checkout(&runner);
    fs::write(wt.join(".env"), "API_KEY=keep-me\n").unwrap();
    release_daemon(&runner, HELD_TURNS[0]);
    wait_for_link_state(&origin_cli, &child_id, |s| s == RemoteChildState::Idle).await;

    let (ok_arch, _, stderr_arch) = run_agent_cli_json(
        &flow,
        &env,
        &["sessions", "archive", "--sessionId", &child_id],
    );
    assert!(ok_arch, "{stderr_arch}");
    let kept = wait_for_link(&origin_cli, &child_id, |l| {
        l.state == RemoteChildState::Archived && l.kept_on_remote
    })
    .await;
    assert!(kept.kept_on_remote);

    origin_cli
        .call::<RemoteAgentsDiscardCheckout>(RemoteAgentDiscardCheckoutParams {
            app: None,
            child_id: child_id.clone(),
        })
        .await
        .unwrap();

    reached_daemon(&runner, "remote_agents.runner.before_archive_cleanup").await;
    drop(runner_cli);
    runner.kill9();
    release_daemon(&runner, "remote_agents.runner.before_archive_cleanup");
    runner.restart();

    let retained = wait_for_link(&origin_cli, &child_id, |l| {
        l.state == RemoteChildState::Archived
            && l.kept_on_remote
            && l.last_error
                .as_deref()
                .unwrap_or("")
                .contains("did not finish")
    })
    .await;
    assert!(retained.kept_on_remote);
    assert_eq!(
        fs::read_to_string(wt.join(".env")).ok().as_deref(),
        Some("API_KEY=keep-me\n"),
        "interrupted discard cleanup must retain changed contents for a new decision"
    );

    release(&flow, HELD_TURNS[0]);
}
