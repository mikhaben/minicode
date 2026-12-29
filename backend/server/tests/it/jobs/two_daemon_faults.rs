use std::fs;
use std::process::Command;

use minicode_client::Step;
use minicode_protocol::jobs::{
    JobGetParams, JobOutcome, JobStatus, JobStopBy, JobStopParams, JobsActiveParams,
    JobsActiveTopic, JobsGet, JobsList, JobsListParams, JobsStop,
};
use minicode_protocol::remote::{MachineIdParams, MachinesConnect, MachinesDisconnect};
use minicode_protocol::sessions::Block;
use minicode_protocol::settings::{SettingKey, SettingsSet, SettingsSetParams};
use serde_json::json;

use super::two_daemon::{
    agent_cli_cmd, allow_project, bridged_flow, enable_runner, link_cli, start_held_session,
};
use crate::flow::Follower;
use crate::flow::agents::{HELD_TURNS, reached, release};
use crate::remote::gateway::until_connected;
use crate::support::daemon::{Daemon, DaemonOptions};

#[tokio::test(flavor = "multi_thread")]
async fn link_cut_before_start_and_runner_restart_during_upload_run_once_and_finish() {
    let mut runner = Daemon::start(DaemonOptions::default());
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_runner(&runner_cli, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["agents/operator.jsonl", "flow/turn.jsonl"],
        &[(
            "MINICODE_TEST_PAUSE",
            &format!("{},jobs.origin.after_start", HELD_TURNS[0]),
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
        "create-fault-1",
        0,
    )
    .await;

    origin_cli
        .call::<MachinesDisconnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();

    let marker = runner.sandbox().root().join("run-once.marker");
    let cli = link_cli(flow.daemon.sandbox().root());
    let run_cli = cli.clone();
    let run_env = env.clone();
    let run_dir = flow.project_dir.clone();
    let run_home = flow.daemon.sandbox().home().to_path_buf();
    let run_root = flow.daemon.sandbox().root().to_path_buf();
    let marker_str = marker.display().to_string();
    let child_handle = tokio::task::spawn_blocking(move || {
        Command::new(&run_cli)
            .current_dir(&run_dir)
            .env("HOME", &run_home)
            .env("MINICODE_CLI_ENDPOINT", &run_env["MINICODE_CLI_ENDPOINT"])
            .env("MINICODE_CLI_TOKEN", &run_env["MINICODE_CLI_TOKEN"])
            .env("MINICODE_TEST", "1")
            .env("MINICODE_TEST_ROOT", &run_root)
            .env("MINICODE_NAMESPACE", "dev")
            .args([
                "jobs",
                "run",
                "--on",
                "box",
                "--",
                "/bin/sh",
                "-c",
                &format!("echo run >> {marker_str}"),
            ])
            .output()
            .unwrap()
    });

    let mut active = origin_cli
        .subscribe::<JobsActiveTopic>(JobsActiveParams { app: None })
        .await
        .unwrap();
    loop {
        if let Step::Snapshot { data, .. } | Step::Event { data, .. } = active.next().await
            && data
                .queued
                .iter()
                .chain(data.running.iter())
                .any(|j| j.status == JobStatus::Preparing)
        {
            break;
        }
    }

    origin_cli
        .call::<MachinesConnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    until_connected(&origin_cli).await;

    reached(&flow, "jobs.origin.after_start");

    drop(runner_cli);
    runner.stop();
    runner.restart();

    release(&flow, "jobs.origin.after_start");

    let out = child_handle.await.unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "runner restart during upload must resume and succeed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let runs = fs::read_to_string(&marker).unwrap();
    assert_eq!(runs.lines().count(), 1, "job must run exactly once");

    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn link_cut_during_run_and_before_ack_deliver_once() {
    let runner = Daemon::start(DaemonOptions::default());
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_runner(&runner_cli, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["agents/operator.jsonl", "flow/turn.jsonl"],
        &[(
            "MINICODE_TEST_PAUSE",
            &format!("{},jobs.origin.before_ack", HELD_TURNS[0]),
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
        "create-cut-run",
        0,
    )
    .await;

    let marker = runner.sandbox().root().join("cut-run.marker");
    let cli = link_cli(flow.daemon.sandbox().root());
    let run_cli = cli.clone();
    let run_env = env.clone();
    let run_dir = flow.project_dir.clone();
    let run_home = flow.daemon.sandbox().home().to_path_buf();
    let run_root = flow.daemon.sandbox().root().to_path_buf();
    let marker_str = marker.display().to_string();
    let handle = tokio::task::spawn_blocking(move || {
        Command::new(&run_cli)
            .current_dir(&run_dir)
            .env("HOME", &run_home)
            .env("MINICODE_CLI_ENDPOINT", &run_env["MINICODE_CLI_ENDPOINT"])
            .env("MINICODE_CLI_TOKEN", &run_env["MINICODE_CLI_TOKEN"])
            .env("MINICODE_TEST", "1")
            .env("MINICODE_TEST_ROOT", &run_root)
            .env("MINICODE_NAMESPACE", "dev")
            .args([
                "jobs",
                "run",
                "--on",
                "box",
                "--",
                "/bin/sh",
                "-c",
                &format!("echo run >> {marker_str}; sleep 0.4; echo done-after-cut"),
            ])
            .output()
            .unwrap()
    });

    let mut active = origin_cli
        .subscribe::<JobsActiveTopic>(JobsActiveParams { app: None })
        .await
        .unwrap();
    loop {
        if let Step::Snapshot { data, .. } | Step::Event { data, .. } = active.next().await
            && data.running.iter().any(|j| j.status == JobStatus::Running)
        {
            break;
        }
    }

    origin_cli
        .call::<MachinesDisconnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    origin_cli
        .call::<MachinesConnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    until_connected(&origin_cli).await;

    reached(&flow, "jobs.origin.before_ack");
    origin_cli
        .call::<MachinesDisconnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    release(&flow, "jobs.origin.before_ack");
    origin_cli
        .call::<MachinesConnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    until_connected(&origin_cli).await;

    let out = handle.await.unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out.stdout).contains("done-after-cut"));
    assert_eq!(fs::read_to_string(&marker).unwrap().lines().count(), 1);
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_while_offline_agent_term_and_killed_cli_stop_remote_jobs() {
    let runner = Daemon::start(DaemonOptions::default());
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_runner(&runner_cli, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["agents/operator.jsonl", "flow/turn.jsonl"],
        &[
            ("MINICODE_TEST_PAUSE", HELD_TURNS[0]),
            ("MINICODE_TEST_CLI_VANISH_MS", "200"),
        ],
    );
    let origin_cli = flow.daemon.connect().await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_session_id, env) =
        start_held_session(&flow, &origin_cli, &project, "fullAccess", "create-sig", 0).await;
    let cli = link_cli(flow.daemon.sandbox().root());

    let mut active = origin_cli
        .subscribe::<JobsActiveTopic>(JobsActiveParams { app: None })
        .await
        .unwrap();
    let _ = active.next().await;

    let mut term_child = agent_cli_cmd(&flow, &env, &cli)
        .args([
            "jobs", "run", "--on", "box", "--", "/bin/sh", "-c", "sleep 30",
        ])
        .spawn()
        .unwrap();
    let term_job_id = loop {
        if let Step::Event { data, .. } = active.next().await
            && let Some(job) = data.running.iter().find(|j| j.status == JobStatus::Running)
        {
            break job.id.clone();
        }
    };
    minicode_platform::process::held::send_pid_signal(
        libc::pid_t::try_from(term_child.id()).unwrap(),
        libc::SIGTERM,
    );
    let term_status = term_child.wait().unwrap();
    assert_eq!(term_status.code(), Some(128 + libc::SIGTERM));
    let term_row = origin_cli
        .call::<JobsGet>(JobGetParams {
            app: None,
            job_id: term_job_id,
        })
        .await
        .unwrap();
    assert_eq!(
        term_row.job.outcome,
        Some(JobOutcome::Stopped {
            by: JobStopBy::Agent
        })
    );

    let mut killed_child = agent_cli_cmd(&flow, &env, &cli)
        .args([
            "jobs", "run", "--on", "box", "--", "/bin/sh", "-c", "sleep 30",
        ])
        .spawn()
        .unwrap();
    let killed_job_id = loop {
        if let Step::Event { data, .. } = active.next().await
            && let Some(job) = data.running.iter().find(|j| j.status == JobStatus::Running)
        {
            break job.id.clone();
        }
    };
    minicode_platform::process::held::send_pid_signal(
        libc::pid_t::try_from(killed_child.id()).unwrap(),
        libc::SIGKILL,
    );
    let _ = killed_child.wait();
    loop {
        if let Step::Event { data, .. } = active.next().await
            && data.running.is_empty()
        {
            break;
        }
    }
    let killed_row = origin_cli
        .call::<JobsGet>(JobGetParams {
            app: None,
            job_id: killed_job_id,
        })
        .await
        .unwrap();
    assert_eq!(killed_row.job.status, JobStatus::Ended);

    let mut offline_child = agent_cli_cmd(&flow, &env, &cli)
        .args([
            "jobs", "run", "--on", "box", "--", "/bin/sh", "-c", "sleep 30",
        ])
        .spawn()
        .unwrap();
    let offline_job_id = loop {
        if let Step::Event { data, .. } = active.next().await
            && let Some(job) = data.running.iter().find(|j| j.status == JobStatus::Running)
        {
            break job.id.clone();
        }
    };
    origin_cli
        .call::<MachinesDisconnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    origin_cli
        .call::<JobsStop>(JobStopParams {
            app: None,
            job_id: offline_job_id.clone(),
            by: Some(JobStopBy::User),
        })
        .await
        .unwrap();
    origin_cli
        .call::<MachinesConnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    until_connected(&origin_cli).await;
    let offline_status = offline_child.wait().unwrap();
    assert_ne!(offline_status.code(), Some(0));
    let offline_row = origin_cli
        .call::<JobsGet>(JobGetParams {
            app: None,
            job_id: offline_job_id,
        })
        .await
        .unwrap();
    assert!(matches!(
        offline_row.job.outcome,
        Some(JobOutcome::Stopped { .. })
    ));

    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn detached_remote_job_delivers_result_to_session_across_origin_restart() {
    let runner = Daemon::start(DaemonOptions::default());
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_runner(&runner_cli, 1).await;

    let (_tools, mut flow) = bridged_flow(
        &runner,
        &runner_env,
        &["agents/operator.jsonl", "flow/turn.jsonl"],
        &[(
            "MINICODE_TEST_PAUSE",
            &format!("{},jobs.origin.before_deliver", HELD_TURNS[0]),
        )],
    );
    let origin_cli = flow.daemon.connect().await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (session_id, env) =
        start_held_session(&flow, &origin_cli, &project, "fullAccess", "create-det", 0).await;
    let cli = link_cli(flow.daemon.sandbox().root());

    let submit_out = agent_cli_cmd(&flow, &env, &cli)
        .args([
            "jobs",
            "run",
            "--on",
            "box",
            "--detach",
            "--",
            "/bin/sh",
            "-c",
            "echo detached-ok",
        ])
        .output()
        .unwrap();
    assert_eq!(
        submit_out.status.code(),
        Some(0),
        "detach failed: {}",
        String::from_utf8_lossy(&submit_out.stderr)
    );

    reached(&flow, "jobs.origin.before_deliver");
    drop(origin_cli);
    flow.daemon.stop();
    release(&flow, HELD_TURNS[0]);
    release(&flow, "jobs.origin.before_deliver");
    flow.daemon.restart();

    let origin_cli = flow.daemon.connect().await;
    until_connected(&origin_cli).await;

    let mut follower = Follower::new(&origin_cli, &session_id).await;
    let value = follower
        .until("detached job delivery message", |session| {
            session.session.blocks.iter().any(|block| match &**block {
                Block::User(user) => !user.agent_messages.is_empty(),
                _ => false,
            })
        })
        .await;
    let delivered_count = value
        .session
        .blocks
        .iter()
        .filter(|block| matches!(&***block, Block::User(u) if !u.agent_messages.is_empty()))
        .count();
    assert_eq!(delivered_count, 1, "detached result must be delivered once");
}

#[tokio::test(flavor = "multi_thread")]
async fn lost_start_answer_and_ack_refusal_run_once_and_return_exit_code() {
    let runner = Daemon::start(DaemonOptions::default());
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_runner(&runner_cli, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["agents/operator.jsonl", "flow/turn.jsonl"],
        &[
            ("MINICODE_TEST_PAUSE", HELD_TURNS[0]),
            (
                "MINICODE_TEST_FAULT",
                "jobs.origin.drop_start_answer,jobs.origin.fail_ack_once",
            ),
        ],
    );
    let origin_cli = flow.daemon.connect().await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_session_id, env) =
        start_held_session(&flow, &origin_cli, &project, "fullAccess", "create-ack", 0).await;

    let marker = runner.sandbox().root().join("lost-start.marker");
    let cli = link_cli(flow.daemon.sandbox().root());
    let out = agent_cli_cmd(&flow, &env, &cli)
        .args([
            "jobs",
            "run",
            "--on",
            "box",
            "--",
            "/bin/sh",
            "-c",
            &format!("echo run >> {}; echo ack-ok; exit 4", marker.display()),
        ])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(4),
        "CLI must return exact exit code even when ack fails once: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("ack-ok"));
    assert_eq!(
        fs::read_to_string(&marker).unwrap().lines().count(),
        1,
        "lost jobs.start answer must still execute command exactly once"
    );
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn link_cut_after_command_ended_before_result_read_preserves_exit_code_and_full_log() {
    let runner = Daemon::start(DaemonOptions::default());
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_runner(&runner_cli, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["agents/operator.jsonl", "flow/turn.jsonl"],
        &[(
            "MINICODE_TEST_PAUSE",
            &format!("{},jobs.origin.before_result_read", HELD_TURNS[0]),
        )],
    );
    let origin_cli = flow.daemon.connect().await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_session_id, env) =
        start_held_session(&flow, &origin_cli, &project, "fullAccess", "create-res", 0).await;

    let cli = link_cli(flow.daemon.sandbox().root());
    let run_cli = cli.clone();
    let run_env = env.clone();
    let run_dir = flow.project_dir.clone();
    let run_home = flow.daemon.sandbox().home().to_path_buf();
    let run_root = flow.daemon.sandbox().root().to_path_buf();
    let handle = tokio::task::spawn_blocking(move || {
        Command::new(&run_cli)
            .current_dir(&run_dir)
            .env("HOME", &run_home)
            .env("MINICODE_CLI_ENDPOINT", &run_env["MINICODE_CLI_ENDPOINT"])
            .env("MINICODE_CLI_TOKEN", &run_env["MINICODE_CLI_TOKEN"])
            .env("MINICODE_TEST", "1")
            .env("MINICODE_TEST_ROOT", &run_root)
            .env("MINICODE_NAMESPACE", "dev")
            .args([
                "jobs",
                "run",
                "--on",
                "box",
                "--",
                "/bin/sh",
                "-c",
                "echo first-line && echo final-line && exit 5",
            ])
            .output()
            .unwrap()
    });

    reached(&flow, "jobs.origin.before_result_read");
    origin_cli
        .call::<MachinesDisconnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    release(&flow, "jobs.origin.before_result_read");
    origin_cli
        .call::<MachinesConnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    until_connected(&origin_cli).await;

    let out = handle.await.unwrap();
    assert_eq!(out.status.code(), Some(5));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("first-line"), "{stdout}");
    assert!(stdout.contains("final-line"), "{stdout}");
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn agent_term_while_waiting_in_local_queue_withdraws_without_running() {
    let runner = Daemon::start(DaemonOptions::default());
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["agents/operator.jsonl", "flow/turn.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let origin_cli = flow.daemon.connect().await;
    origin_cli
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::JobsSlots,
            value: json!(0),
        })
        .await
        .unwrap();
    let project = flow.open_project(&origin_cli).await;
    let (_session_id, env) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "fullAccess",
        "create-qterm",
        0,
    )
    .await;

    let cli = link_cli(flow.daemon.sandbox().root());
    let marker = flow
        .daemon
        .sandbox()
        .root()
        .join("agent-local-queued.marker");
    let mut active = origin_cli
        .subscribe::<JobsActiveTopic>(JobsActiveParams { app: None })
        .await
        .unwrap();
    let _ = active.next().await;

    let mut child = agent_cli_cmd(&flow, &env, &cli)
        .args([
            "jobs",
            "run",
            "--",
            "/bin/sh",
            "-c",
            &format!("touch {}", marker.display()),
        ])
        .spawn()
        .unwrap();

    let job_id = loop {
        if let Step::Event { data, .. } = active.next().await
            && let Some(job) = data.queued.first()
        {
            break job.id.clone();
        }
    };
    minicode_platform::process::held::send_pid_signal(
        libc::pid_t::try_from(child.id()).unwrap(),
        libc::SIGTERM,
    );
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(128 + libc::SIGTERM));
    assert!(!marker.exists(), "withdrawn local agent job must not run");
    let row = origin_cli
        .call::<JobsGet>(JobGetParams { app: None, job_id })
        .await
        .unwrap();
    assert_eq!(
        row.job.outcome,
        Some(JobOutcome::Stopped {
            by: JobStopBy::Agent
        })
    );
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_collected_file_still_returns_exit_code_and_names_missing_file() {
    let runner = Daemon::start(DaemonOptions::default());
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_runner(&runner_cli, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["agents/operator.jsonl", "flow/turn.jsonl"],
        &[(
            "MINICODE_TEST_PAUSE",
            &format!("{},jobs.origin.before_result_read", HELD_TURNS[0]),
        )],
    );
    let origin_cli = flow.daemon.connect().await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_session_id, env) =
        start_held_session(&flow, &origin_cli, &project, "fullAccess", "create-miss", 0).await;

    let cli = link_cli(flow.daemon.sandbox().root());
    let run_cli = cli.clone();
    let run_env = env.clone();
    let run_dir = flow.project_dir.clone();
    let run_home = flow.daemon.sandbox().home().to_path_buf();
    let run_root = flow.daemon.sandbox().root().to_path_buf();
    let handle = tokio::task::spawn_blocking(move || {
        Command::new(&run_cli)
            .current_dir(&run_dir)
            .env("HOME", &run_home)
            .env("MINICODE_CLI_ENDPOINT", &run_env["MINICODE_CLI_ENDPOINT"])
            .env("MINICODE_CLI_TOKEN", &run_env["MINICODE_CLI_TOKEN"])
            .env("MINICODE_TEST", "1")
            .env("MINICODE_TEST_ROOT", &run_root)
            .env("MINICODE_NAMESPACE", "dev")
            .args([
                "jobs",
                "run",
                "--on",
                "box",
                "--collect",
                "out/*.txt",
                "--",
                "/bin/sh",
                "-c",
                "mkdir -p out && echo ok > out/good.txt && echo gone > out/bad.txt && exit 6",
            ])
            .output()
            .unwrap()
    });

    reached(&flow, "jobs.origin.before_result_read");
    let files_root = runner.data_dir().join("jobs").join("files");
    if let Ok(entries) = fs::read_dir(&files_root) {
        for entry in entries.flatten() {
            let bad = entry.path().join("out").join("bad.txt");
            if bad.is_file() {
                fs::remove_file(&bad).unwrap();
            }
        }
    }
    release(&flow, "jobs.origin.before_result_read");

    let out = handle.await.unwrap();
    assert_eq!(out.status.code(), Some(6));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("out/good.txt"),
        "arrived file should be printed: {stderr}"
    );
    assert!(
        stderr.contains("out/bad.txt"),
        "missing file should be named on stderr: {stderr}"
    );
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn local_disk_error_caps_file_warnings_and_stores_them_with_row() {
    let runner = Daemon::start(DaemonOptions::default());
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_runner(&runner_cli, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["agents/operator.jsonl", "flow/turn.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let origin_cli = flow.daemon.connect().await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_session_id, env) =
        start_held_session(&flow, &origin_cli, &project, "fullAccess", "create-cap", 0).await;

    let jobs_root = flow.daemon.data_dir().join("jobs");
    fs::create_dir_all(&jobs_root).unwrap();
    fs::write(jobs_root.join("files"), "blocker").unwrap();

    let cli = link_cli(flow.daemon.sandbox().root());
    let out = agent_cli_cmd(&flow, &env, &cli)
        .args([
            "jobs",
            "run",
            "--on",
            "box",
            "--collect",
            "out/*.txt",
            "--",
            "/bin/sh",
            "-c",
            "mkdir -p out; i=1; while [ $i -le 25 ]; do echo ok > out/f$i.txt; i=$((i+1)); done; exit 7",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(7));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("and 5 more"),
        "warnings above 20 should be capped: {stderr}"
    );
    let listed = origin_cli
        .call::<JobsList>(JobsListParams {
            app: None,
            session_id: None,
            include_ended: Some(true),
            limit: None,
        })
        .await
        .unwrap();
    let job_id = listed.jobs[0].id.clone();
    let fetched = origin_cli
        .call::<JobsGet>(JobGetParams { app: None, job_id })
        .await
        .unwrap();
    assert_eq!(fetched.file_warnings.len(), 21);
    assert_eq!(
        fetched.file_warnings.last().map(String::as_str),
        Some("and 5 more")
    );
    release(&flow, HELD_TURNS[0]);
}
