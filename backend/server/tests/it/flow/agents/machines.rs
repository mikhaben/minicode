use std::path::{Path, PathBuf};
use std::process::Stdio;

use minicode_protocol::jobs::{
    JobOutcome, JobSubmitParams, JobsActiveParams, JobsActiveTopic, JobsList, JobsListParams,
    JobsSubmit, ProcessRef,
};
use serde_json::json;

use super::*;
use crate::support::HOST;

fn link_cli(dir: &Path) -> PathBuf {
    let cli = dir.join("minicode-cli");
    if !cli.exists() {
        std::os::unix::fs::symlink(HOST, &cli).unwrap();
    }
    cli
}

#[tokio::test(flavor = "multi_thread")]
async fn machines_list_and_status_report_local_health_and_hide_other_sessions_job_titles() {
    let fake = Fake::claude(&["agents/operator.jsonl"]);
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;

    client
        .call::<JobsSubmit>(JobSubmitParams {
            app: None,
            job_id: "unrelated-bare-job".to_owned(),
            cwd: project.cwd.clone(),
            title: "secret-unrelated-title".to_owned(),
            locks: vec![],
            timeout_ms: None,
            max_wait_ms: None,
            owner: ProcessRef {
                pid: std::process::id(),
                started_at: minicode_platform::process::started_at(std::process::id())
                    .unwrap_or_else(|| "self".to_owned()),
            },
            on: None,
            remote: None,
        })
        .await
        .unwrap();

    let (_session_id, env) = held_turn(
        &flow,
        &client,
        &project,
        "create-machines",
        "orchestrate",
        1,
    )
    .await;

    let (listed, ok) = cli(&flow, &env, "machines.list", json!({}), None).await;
    assert!(ok, "{listed}");
    let machines = listed["result"]["machines"].as_array().unwrap();
    assert!(!machines.is_empty());
    assert_eq!(machines[0]["local"], true);

    let (status, ok) = cli(&flow, &env, "machines.status", json!({}), None).await;
    assert!(ok, "{status}");
    let result = &status["result"];
    assert_eq!(result["local"], true);
    assert_eq!(result["stale"], false);
    assert_eq!(result["jobs"]["otherRunningCount"], 1);
    let text = result.to_string();
    assert!(
        !text.contains("secret-unrelated-title"),
        "unrelated job title leaked into machines status: {text}"
    );

    let (missing, ok) = cli(
        &flow,
        &env,
        "machines.status",
        json!({ "name": "nonexistent-machine" }),
        None,
    )
    .await;
    assert!(!ok, "{missing}");

    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn second_chained_job_succeeds_after_turn_ends_and_restart_marks_session_jobs_lost() {
    let fake = Fake::claude(&["agents/operator.jsonl"]);
    let mut flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;

    let (_session_id, env) = held_turn(
        &flow,
        &client,
        &project,
        "create-chained-jobs",
        "orchestrate",
        1,
    )
    .await;

    let cli_bin = link_cli(flow.daemon.sandbox().root());
    let endpoint = env
        .get("MINICODE_CLI_ENDPOINT")
        .expect("CLI endpoint in harness env");
    let token = env
        .get("MINICODE_CLI_TOKEN")
        .expect("CLI token in harness env");

    let first = flow
        .daemon
        .sandbox()
        .command(&cli_bin)
        .env("MINICODE_CLI_ENDPOINT", endpoint)
        .env("MINICODE_CLI_TOKEN", token)
        .args(["jobs", "run", "--", "/bin/sh", "-c", "exit 0"])
        .output()
        .unwrap();
    assert_eq!(first.status.code(), Some(0));

    release(&flow, HELD_TURNS[0]);

    let second = flow
        .daemon
        .sandbox()
        .command(&cli_bin)
        .env("MINICODE_CLI_ENDPOINT", endpoint)
        .env("MINICODE_CLI_TOKEN", token)
        .args(["jobs", "run", "--", "/bin/sh", "-c", "exit 0"])
        .output()
        .unwrap();
    assert_eq!(
        second.status.code(),
        Some(0),
        "second command in a && b must succeed while session harness process is alive"
    );

    let pid_a_file = flow.daemon.sandbox().root().join("held_a.pid");
    let pid_b_file = flow.daemon.sandbox().root().join("held_b.pid");
    let mut held_a = flow
        .daemon
        .sandbox()
        .command(&cli_bin)
        .env("MINICODE_CLI_ENDPOINT", endpoint)
        .env("MINICODE_CLI_TOKEN", token)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .args([
            "jobs",
            "run",
            "--",
            "/bin/sh",
            "-c",
            &format!("echo $$ > '{}' && exec sleep 30", pid_a_file.display()),
        ])
        .spawn()
        .unwrap();
    let mut held_b = flow
        .daemon
        .sandbox()
        .command(&cli_bin)
        .env("MINICODE_CLI_ENDPOINT", endpoint)
        .env("MINICODE_CLI_TOKEN", token)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .args([
            "jobs",
            "run",
            "--",
            "/bin/sh",
            "-c",
            &format!("echo $$ > '{}' && exec sleep 30", pid_b_file.display()),
        ])
        .spawn()
        .unwrap();

    let mut active = client
        .subscribe::<JobsActiveTopic>(JobsActiveParams { app: None })
        .await
        .unwrap();
    loop {
        if let Step::Snapshot { data, .. } | Step::Event { data, .. } = active.next().await
            && data.running.len() + data.queued.len() >= 2
        {
            break;
        }
    }
    drop(active);
    drop(client);

    flow.daemon.stop();
    for pid_file in [&pid_a_file, &pid_b_file] {
        if let Ok(text) = std::fs::read_to_string(pid_file)
            && let Ok(pid) = text.trim().parse::<libc::pid_t>()
        {
            minicode_platform::process::held::send_pid_signal(pid, libc::SIGKILL);
        }
    }
    let _ = held_a.kill();
    let _ = held_a.wait();
    let _ = held_b.kill();
    let _ = held_b.wait();
    flow.daemon.restart();

    let client = flow.daemon.connect().await;
    let listed = client
        .call::<JobsList>(JobsListParams {
            include_ended: Some(true),
            ..Default::default()
        })
        .await
        .unwrap();
    let lost_count = listed
        .jobs
        .iter()
        .filter(|job| matches!(job.outcome, Some(JobOutcome::Lost { .. })))
        .count();
    assert!(
        lost_count >= 2,
        "restarting the daemon must mark session-owned local jobs lost"
    );
}
