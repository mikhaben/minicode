use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use minicode_protocol::jobs::{JobGetParams, JobStatus, JobsGet, JobsList, JobsListParams};

use super::two_daemon::{
    agent_cli_cmd, allow_project, bridged_flow, enable_runner, link_cli, start_held_session,
};
use crate::flow::agents::{HELD_TURNS, reached, release};
use crate::remote::gateway::until_connected;
use crate::support::daemon::{Daemon, DaemonOptions};

fn find_staged_bundle(data_dir: &Path) -> PathBuf {
    let uploads = data_dir.join("jobs").join("uploads");
    for entry in fs::read_dir(&uploads).unwrap().flatten() {
        let dir = entry.path();
        if dir.is_dir() {
            for file in fs::read_dir(&dir).unwrap().flatten() {
                if file.path().is_file() {
                    return file.path();
                }
            }
        }
    }
    panic!("no staged upload bundle found under {}", uploads.display());
}

#[tokio::test(flavor = "multi_thread")]
async fn h9_truncated_staged_part_fails_fast_with_fatal_transfer() {
    let runner = Daemon::start(DaemonOptions::default());
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_runner(&runner_cli, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl"],
        &[(
            "MINICODE_TEST_PAUSE",
            &format!("{},jobs.origin.after_start", HELD_TURNS[0]),
        )],
    );
    let origin_cli = flow.daemon.connect_desktop(None).await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_sid, env) =
        start_held_session(&flow, &origin_cli, &project, "full-access", "h9-trunc", 0).await;

    let cli = link_cli(flow.daemon.sandbox().root());
    let mut cmd = agent_cli_cmd(&flow, &env, &cli);
    cmd.args(["jobs", "run", "--on", "box", "--", "echo", "should-not-run"]);
    let child_handle = tokio::task::spawn_blocking(move || cmd.output().unwrap());

    reached(&flow, "jobs.origin.after_start");
    let bundle_path = find_staged_bundle(&flow.daemon.data_dir());
    let orig_len = fs::metadata(&bundle_path).unwrap().len();
    assert!(orig_len > 16, "expected non-trivial bundle, got {orig_len}");
    fs::OpenOptions::new()
        .write(true)
        .open(&bundle_path)
        .unwrap()
        .set_len(8)
        .unwrap();
    release(&flow, "jobs.origin.after_start");

    let out = tokio::time::timeout(Duration::from_secs(10), child_handle)
        .await
        .expect("truncated staged upload must fail fast instead of retrying forever")
        .unwrap();
    assert!(
        !out.status.success(),
        "truncated staged upload must fail the job"
    );

    let listed = origin_cli
        .call::<JobsList>(JobsListParams {
            app: None,
            session_id: None,
            include_ended: Some(true),
            limit: Some(10),
        })
        .await
        .unwrap();
    assert_eq!(listed.jobs.len(), 1);
    let job = &listed.jobs[0];
    assert_eq!(job.status, JobStatus::Ended);
    let detail = format!("{:?} {}", job.outcome, String::from_utf8_lossy(&out.stderr));
    assert!(
        detail.contains("bundle") && detail.contains("8") && detail.contains(&orig_len.to_string()),
        "fatal transfer error must name part, actual length, and expected length: {detail}"
    );
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn h10_transient_origin_log_append_failure_recovers_missing_chunk_before_eof() {
    let runner = Daemon::start(DaemonOptions::default());
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_runner(&runner_cli, 1).await;

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl"],
        &[
            ("MINICODE_TEST_PAUSE", HELD_TURNS[0]),
            ("MINICODE_TEST_FAULT", "jobs.origin.fail_log_append_once"),
        ],
    );
    let origin_cli = flow.daemon.connect_desktop(None).await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_sid, env) =
        start_held_session(&flow, &origin_cli, &project, "full-access", "h10-origin", 0).await;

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
            "printf 'CHUNK_A_LINE\\n'; sleep 0.3; printf 'CHUNK_B_LINE\\n'",
        ])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "remote job should exit 0: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("CHUNK_A_LINE") && stdout.contains("CHUNK_B_LINE"),
        "origin must recover missing chunk A before acknowledging EOF, got: {stdout:?}"
    );
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn h10_runner_log_write_failure_marks_log_incomplete() {
    let mut runner_opts = DaemonOptions::default();
    runner_opts.env.push((
        "MINICODE_TEST_FAULT".to_owned(),
        "jobs.runner.fail_log_append_once".to_owned(),
    ));
    let runner = Daemon::start(runner_opts);
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_runner(&runner_cli, 1).await;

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
    let (_sid, env) =
        start_held_session(&flow, &origin_cli, &project, "full-access", "h10-runner", 0).await;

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
            "printf 'RUNNER_CHUNK_A\\n'; sleep 0.2; printf 'RUNNER_CHUNK_B\\n'",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));

    let listed = origin_cli
        .call::<JobsList>(JobsListParams {
            app: None,
            session_id: None,
            include_ended: Some(true),
            limit: Some(10),
        })
        .await
        .unwrap();
    let job_id = listed.jobs[0].id.clone();
    let fetched = origin_cli
        .call::<JobsGet>(JobGetParams { app: None, job_id })
        .await
        .unwrap();
    assert!(
        fetched.file_warnings.iter().any(|w| w.contains("log")),
        "runner log append failure must record a log gap warning in the result, got: {:?}",
        fetched.file_warnings
    );
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn m2_remote_cli_reconnect_bounds_stop_deadline() {
    let runner = Daemon::start(DaemonOptions::default());
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_runner(&runner_cli, 1).await;

    let (_tools, mut flow) = bridged_flow(
        &runner,
        &runner_env,
        &["jobs/held-full.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let origin_cli = flow.daemon.connect_desktop(None).await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_sid, env) =
        start_held_session(&flow, &origin_cli, &project, "full-access", "m2-stop", 0).await;

    let cli = link_cli(flow.daemon.sandbox().root());
    let mut child = agent_cli_cmd(&flow, &env, &cli)
        .env("MINICODE_TEST_REMOTE_STOP_WAIT_MS", "600")
        .args([
            "jobs",
            "run",
            "--on",
            "box",
            "--",
            "/bin/sh",
            "-c",
            "trap '' TERM; echo READY; sleep 30",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let stdout = child.stdout.take().unwrap();
    tokio::task::spawn_blocking(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        loop {
            line.clear();
            let n = reader.read_line(&mut line).unwrap();
            assert!(n > 0, "remote job stdout closed before READY");
            if line.contains("READY") {
                break;
            }
        }
    })
    .await
    .unwrap();

    let cli_pid = libc::pid_t::try_from(child.id()).unwrap();
    minicode_platform::process::held::send_pid_signal(cli_pid, libc::SIGTERM);
    drop(origin_cli);
    flow.daemon.kill9();

    let wait_res = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::task::spawn_blocking(move || child.wait_with_output().unwrap()),
    )
    .await;
    let out = match wait_res {
        Ok(res) => res.unwrap(),
        Err(_) => {
            minicode_platform::process::held::send_pid_signal(cli_pid, libc::SIGKILL);
            panic!(
                "remote CLI reconnect must respect stop_deadline instead of hanging when daemon is gone"
            );
        }
    };
    assert_eq!(out.status.code(), Some(128 + libc::SIGTERM));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("minicode:"),
        "expected stop notice on stderr, got: {stderr}"
    );
}
