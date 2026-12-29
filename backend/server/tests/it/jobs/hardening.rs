use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use minicode_client::Step;
use minicode_protocol::NoParams;
use minicode_protocol::backend::BackendStatusTopic;
use minicode_protocol::jobs::{
    JobFinishedParams, JobGetParams, JobOutcome, JobStartedParams, JobStatus, JobStopBy,
    JobStopParams, JobsActiveParams, JobsActiveTopic, JobsFinished, JobsGet, JobsList,
    JobsListParams, JobsStarted, JobsStop, JobsSubmit,
};
use minicode_protocol::remote::{MachineIdParams, MachinesConnect, MachinesDisconnect};
use minicode_protocol::settings::{SettingKey, SettingsSet, SettingsSetParams};
use serde_json::json;

use super::two_daemon::{
    agent_cli_cmd, allow_project, bridged_flow, enable_runner, link_cli, start_held_session,
};
use super::{owner, submit};
use crate::flow::agents::{HELD_TURNS, release};
use crate::remote::gateway::until_connected;
use crate::support::daemon::{Daemon, DaemonOptions};

fn local_cli_cmd(daemon: &Daemon, cli: &Path) -> Command {
    let mut cmd = Command::new(cli);
    cmd.env("HOME", daemon.sandbox().home())
        .env("MINICODE_TEST", "1")
        .env("MINICODE_TEST_ROOT", daemon.sandbox().root())
        .env("MINICODE_NAMESPACE", "dev");
    cmd
}

async fn wait_for_pause_reached(daemon: &Daemon, point: &str) {
    let marker = daemon
        .sandbox()
        .root()
        .join("pause")
        .join(format!("{point}.reached"));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !marker.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "pause point {point} was not reached"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn release_pause(daemon: &Daemon, point: &str) {
    let dir = daemon.sandbox().root().join("pause");
    let _ = fs::create_dir_all(&dir);
    let _ = fs::write(dir.join(format!("{point}.go")), b"");
}

#[tokio::test(flavor = "multi_thread")]
async fn stale_stop_does_not_free_running_slot_or_locks() {
    let mut opts = DaemonOptions::default();
    opts.env.push((
        "MINICODE_TEST_PAUSE".to_owned(),
        "jobs.stop.before_end_waiting".to_owned(),
    ));
    let daemon = Daemon::start(opts);
    let client = daemon.connect().await;
    client
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::JobsSlots,
            value: json!(1),
        })
        .await
        .unwrap();

    let cwd = daemon.sandbox().home().display().to_string();
    assert!(
        client
            .call::<JobsSubmit>(submit("h1-j1", &cwd, vec!["L".to_owned()]))
            .await
            .unwrap()
            .admitted
    );
    client
        .call::<JobsStarted>(JobStartedParams {
            app: None,
            job_id: "h1-j1".to_owned(),
            pid: owner().pid,
            started_at: owner().started_at,
        })
        .await
        .unwrap();
    assert!(
        !client
            .call::<JobsSubmit>(submit("h1-j2", &cwd, vec!["L".to_owned()]))
            .await
            .unwrap()
            .admitted
    );

    let stop_client = daemon.connect().await;
    let stop_task = tokio::spawn(async move {
        stop_client
            .call::<JobsStop>(JobStopParams {
                app: None,
                job_id: "h1-j2".to_owned(),
                by: Some(JobStopBy::User),
            })
            .await
    });

    wait_for_pause_reached(&daemon, "jobs.stop.before_end_waiting").await;

    client
        .call::<JobsFinished>(JobFinishedParams {
            app: None,
            job_id: "h1-j1".to_owned(),
            outcome: JobOutcome::Exited { code: 0 },
        })
        .await
        .unwrap();

    let started = client
        .call::<JobsStarted>(JobStartedParams {
            app: None,
            job_id: "h1-j2".to_owned(),
            pid: owner().pid,
            started_at: owner().started_at,
        })
        .await
        .unwrap();
    assert!(started.ok);

    release_pause(&daemon, "jobs.stop.before_end_waiting");
    let stop_res = stop_task.await.unwrap().unwrap();
    assert_eq!(
        stop_res.job.status,
        JobStatus::Running,
        "stale queued stop must route stop to running job instead of marking it ended"
    );
    assert_eq!(stop_res.job.stop_requested, Some(JobStopBy::User));

    let third = client
        .call::<JobsSubmit>(submit("h1-j3", &cwd, vec!["L".to_owned()]))
        .await
        .unwrap();
    assert!(
        !third.admitted,
        "lock L must stay held until h1-j2 actually exits"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn observer_wait_cannot_hold_dead_cli_slot() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    client
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::JobsSlots,
            value: json!(1),
        })
        .await
        .unwrap();

    let cli = link_cli(daemon.sandbox().root());
    let mut holder = local_cli_cmd(&daemon, &cli)
        .args(["jobs", "run", "--", "/bin/sh", "-c", "sleep 20"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let listed = client
            .call::<JobsList>(JobsListParams {
                app: None,
                session_id: None,
                include_ended: Some(false),
                limit: Some(10),
            })
            .await
            .unwrap();
        if listed.jobs.iter().any(|j| j.status == JobStatus::Running) {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let mut queued_cli = local_cli_cmd(&daemon, &cli)
        .args(["jobs", "run", "--", "/bin/sh", "-c", "echo never"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let queued_id = loop {
        let listed = client
            .call::<JobsList>(JobsListParams {
                app: None,
                session_id: None,
                include_ended: Some(false),
                limit: Some(10),
            })
            .await
            .unwrap();
        if let Some(q) = listed.jobs.iter().find(|j| j.status == JobStatus::Queued) {
            break q.id.clone();
        }
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(50)).await;
    };

    let mut observer = local_cli_cmd(&daemon, &cli)
        .args(["jobs", "wait", &queued_id])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;

    let _ = queued_cli.kill();
    let _ = queued_cli.wait();

    let end_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let got = client
            .call::<JobsGet>(JobGetParams {
                app: None,
                job_id: queued_id.clone(),
            })
            .await
            .unwrap();
        if got.job.status == JobStatus::Ended {
            assert_eq!(
                got.job.outcome,
                Some(JobOutcome::Stopped {
                    by: JobStopBy::OwnerGone,
                }),
                "dead submitting CLI must end as OwnerGone even while jobs wait observes"
            );
            break;
        }
        assert!(
            tokio::time::Instant::now() < end_deadline,
            "observer jobs wait must not keep a dead CLI's queued job alive"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let _ = observer.wait();
    let _ = holder.kill();
    let _ = holder.wait();
}

#[tokio::test(flavor = "multi_thread")]
async fn forwarded_sigterm_cleans_up_descendant_worker_before_reporting_exit() {
    let daemon = Daemon::start(DaemonOptions::default());
    let _client = daemon.connect().await;
    let cli = link_cli(daemon.sandbox().root());
    let pid_file = daemon.sandbox().root().join("worker.pid");
    let script = format!(
        "sleep 30 & echo $! > '{}'; trap 'exit 0' TERM; wait",
        pid_file.display()
    );
    let mut child = local_cli_cmd(&daemon, &cli)
        .args(["jobs", "run", "--", "/bin/sh", "-c", &script])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let worker_pid: i32 = loop {
        if let Ok(raw) = fs::read_to_string(&pid_file)
            && let Ok(pid) = raw.trim().parse::<i32>()
            && pid > 0
        {
            break pid;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "worker pid file was never written"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };

    let cli_pid = libc::pid_t::try_from(child.id()).unwrap();
    minicode_platform::process::held::send_pid_signal(cli_pid, libc::SIGTERM);

    let status = tokio::task::spawn_blocking(move || child.wait().unwrap())
        .await
        .unwrap();
    assert_eq!(
        status.code(),
        Some(0),
        "wrapper must preserve root command's exit code"
    );
    let alive = unsafe { libc::kill(worker_pid, 0) == 0 };
    assert!(
        !alive,
        "descendant worker pid {worker_pid} must be terminated before wrapper exits"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_command_reading_stdin_gets_eof_and_exits() {
    let runner = Daemon::start(DaemonOptions::default());
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_runner(&runner_cli, 1).await;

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
    let (_sid, env) =
        start_held_session(&flow, &origin_cli, &project, "fullAccess", "h4-stdin", 0).await;

    let cli = link_cli(flow.daemon.sandbox().root());
    let out = tokio::time::timeout(
        Duration::from_secs(15),
        tokio::task::spawn_blocking(move || {
            agent_cli_cmd(&flow, &env, &cli)
                .args([
                    "jobs",
                    "run",
                    "--on",
                    "box",
                    "--",
                    "/bin/sh",
                    "-c",
                    "cat; echo after-eof",
                ])
                .output()
                .unwrap()
        }),
    )
    .await
    .expect("remote command reading stdin must not hang")
    .unwrap();
    assert!(
        out.status.success(),
        "stdin EOF command failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("after-eof"));
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_staged_include_fails_fast_as_not_started() {
    let runner = Daemon::start(DaemonOptions::default());
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_runner(&runner_cli, 1).await;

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
    let (_sid, env) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "fullAccess",
        "h10-missing-inc",
        0,
    )
    .await;

    fs::write(flow.project_dir.join("extra.bin"), b"payload").unwrap();
    origin_cli
        .call::<MachinesDisconnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();

    let cli = link_cli(flow.daemon.sandbox().root());
    let out = agent_cli_cmd(&flow, &env, &cli)
        .args([
            "jobs",
            "run",
            "--on",
            "box",
            "--detach",
            "--include",
            "extra.bin",
            "--",
            "/bin/sh",
            "-c",
            "cat extra.bin",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let job_id = parsed["jobId"].as_str().unwrap().to_owned();

    let upload_dir = flow.daemon.data_dir().join("jobs/uploads").join(&job_id);
    if upload_dir.exists() {
        fs::remove_dir_all(&upload_dir).unwrap();
    }

    origin_cli
        .call::<MachinesConnect>(MachineIdParams {
            id: "m1".to_owned(),
        })
        .await
        .unwrap();
    until_connected(&origin_cli).await;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let got = origin_cli
            .call::<JobsGet>(JobGetParams {
                app: None,
                job_id: job_id.clone(),
            })
            .await
            .unwrap();
        if got.job.status == JobStatus::Ended {
            match got.job.outcome {
                Some(JobOutcome::NotStarted { message }) => {
                    assert!(
                        message.contains("missing") || message.contains("inc-0"),
                        "failure must name the missing staged include: {message}"
                    );
                }
                other => panic!("expected NotStarted for missing staged include, got {other:?}"),
            }
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "missing staged include must fail fast instead of retrying forever"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn detached_remote_job_propagates_unmatched_collect_warning() {
    let runner = Daemon::start(DaemonOptions::default());
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_runner(&runner_cli, 1).await;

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
    let (_sid, env) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "fullAccess",
        "h12-collect-warn",
        0,
    )
    .await;

    let cli = link_cli(flow.daemon.sandbox().root());
    let out = agent_cli_cmd(&flow, &env, &cli)
        .args([
            "jobs",
            "run",
            "--on",
            "box",
            "--detach",
            "--collect",
            "missing-dir/*.bin",
            "--",
            "/bin/sh",
            "-c",
            "echo ok",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let job_id = parsed["jobId"].as_str().unwrap().to_owned();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let got = origin_cli
            .call::<JobsGet>(JobGetParams {
                app: None,
                job_id: job_id.clone(),
            })
            .await
            .unwrap();
        if got.job.status == JobStatus::Ended {
            assert_eq!(got.job.outcome, Some(JobOutcome::Exited { code: 0 }));
            assert!(
                got.file_warnings
                    .iter()
                    .any(|w| w.contains("missing-dir/*.bin")),
                "unmatched runner --collect pattern must propagate to origin warnings: {:?}",
                got.file_warnings
            );
            break;
        }
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn paused_sweep_reconcile_preserves_concurrently_admitted_lease() {
    let mut opts = DaemonOptions::default();
    opts.env.push((
        "MINICODE_TEST_PAUSE".to_owned(),
        "jobs.sweep.before_reconcile".to_owned(),
    ));
    let daemon = Daemon::start(opts);
    let client = daemon.connect().await;
    client
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::JobsPaused,
            value: json!(true),
        })
        .await
        .unwrap();

    let cwd = daemon.sandbox().home().display().to_string();
    let submitted = client
        .call::<JobsSubmit>(submit("h13-j1", &cwd, vec![]))
        .await
        .unwrap();
    assert!(!submitted.admitted);

    wait_for_pause_reached(&daemon, "jobs.sweep.before_reconcile").await;

    client
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::JobsPaused,
            value: json!(false),
        })
        .await
        .unwrap();
    client
        .call::<JobsStarted>(JobStartedParams {
            app: None,
            job_id: "h13-j1".to_owned(),
            pid: owner().pid,
            started_at: owner().started_at,
        })
        .await
        .unwrap();

    release_pause(&daemon, "jobs.sweep.before_reconcile");
    tokio::time::sleep(Duration::from_millis(200)).await;

    let mut status_sub = client
        .subscribe::<BackendStatusTopic>(NoParams {})
        .await
        .unwrap();
    let snap = match status_sub.next().await {
        Step::Snapshot { data, .. } => data,
        other => panic!("expected backend.status snapshot, got {other:?}"),
    };
    assert!(
        snap.running.total >= 1,
        "stale sweep must not drop the fence lease of a concurrently admitted job"
    );

    let mut active_sub = client
        .subscribe::<JobsActiveTopic>(JobsActiveParams { app: None })
        .await
        .unwrap();
    let _ = active_sub.next().await;
    let _ = PathBuf::from(&cwd);
}
