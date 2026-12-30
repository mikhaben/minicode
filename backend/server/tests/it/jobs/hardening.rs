use std::fs;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use minicode_client::Step;
use minicode_protocol::backend::BackendStatusTopic;
use minicode_protocol::backend::NoParams;
use minicode_protocol::jobs::{
    JobFinishedParams, JobFollowEvent, JobFollowParams, JobGetParams, JobOutcome, JobStartedParams,
    JobStatus, JobStopBy, JobStopParams, JobsActiveParams, JobsActiveTopic, JobsFinished,
    JobsFollowTopic, JobsGet, JobsStarted, JobsStop, JobsSubmit,
};
use minicode_protocol::settings::{SettingKey, SettingsSet, SettingsSetParams};
use serde_json::json;

use super::two_daemon::{
    agent_cli_cmd, allow_project, bridged_flow, enable_runner, link_cli, start_held_session,
};
use super::{owner, submit};
use crate::flow::agents::{HELD_TURNS, reached, release};
use crate::remote::gateway::until_connected;
use crate::support::daemon::{Daemon, DaemonOptions};

fn local_cli_cmd(daemon: &Daemon, cli: &Path) -> Command {
    let mut cmd = daemon.sandbox().command(cli);
    cmd.env("MINICODE_NAMESPACE", "dev");
    cmd
}

async fn wait_for_pause_reached(daemon: &Daemon, point: &str) {
    let marker = daemon
        .sandbox()
        .root()
        .join("pause")
        .join(format!("{point}.reached"));
    crate::support::pause::wait_for(&marker, true).await;
}

fn release_pause(daemon: &Daemon, point: &str) {
    let dir = daemon.sandbox().root().join("pause");
    let _ = fs::create_dir_all(&dir);
    let _ = fs::write(dir.join(format!("{point}.release")), b"");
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

    let mut active = client
        .subscribe::<JobsActiveTopic>(JobsActiveParams { app: None })
        .await
        .unwrap();
    let cli = link_cli(daemon.sandbox().root());
    let data_dir = daemon.data_dir().display().to_string();
    let mut holder = local_cli_cmd(&daemon, &cli)
        .args([
            "jobs",
            "run",
            "--data-dir",
            &data_dir,
            "--",
            "/bin/sh",
            "-c",
            "sleep 20",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    loop {
        if let Step::Snapshot { data, .. } | Step::Event { data, .. } = active.next().await
            && data.running.iter().any(|j| j.status == JobStatus::Running)
        {
            break;
        }
    }

    let mut queued_cli = local_cli_cmd(&daemon, &cli)
        .args([
            "jobs",
            "run",
            "--data-dir",
            &data_dir,
            "--",
            "/bin/sh",
            "-c",
            "echo never",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let queued_id = loop {
        if let Step::Snapshot { data, .. } | Step::Event { data, .. } = active.next().await
            && let Some(q) = data.queued.iter().find(|j| j.status == JobStatus::Queued)
        {
            break q.id.clone();
        }
    };

    let mut follow = client
        .subscribe::<JobsFollowTopic>(JobFollowParams {
            app: None,
            job_id: queued_id.clone(),
        })
        .await
        .unwrap();
    let _ = follow.next().await;

    let mut observer = local_cli_cmd(&daemon, &cli)
        .args(["jobs", "wait", "--data-dir", &data_dir, &queued_id])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;

    let _ = queued_cli.kill();
    let _ = queued_cli.wait();

    loop {
        if let Step::Event {
            data: JobFollowEvent::Ended { outcome },
            ..
        } = follow.next().await
        {
            assert_eq!(
                outcome,
                JobOutcome::Stopped {
                    by: JobStopBy::OwnerGone,
                },
                "dead submitting CLI must end as OwnerGone even while jobs wait observes"
            );
            break;
        }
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
    let pid_tmp = daemon.sandbox().root().join("worker.pid.tmp");
    let script = format!(
        "trap 'exit 0' TERM; sleep 30 & echo $! > '{}' && mv '{}' '{}'; wait",
        pid_tmp.display(),
        pid_tmp.display(),
        pid_file.display()
    );
    let data_dir = daemon.data_dir().display().to_string();
    let mut child = local_cli_cmd(&daemon, &cli)
        .args([
            "jobs",
            "run",
            "--data-dir",
            &data_dir,
            "--",
            "/bin/sh",
            "-c",
            &script,
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    crate::support::pause::wait_for(&pid_file, true).await;
    let worker_pid: u32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();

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
    let alive = minicode_platform::process::started_at(worker_pid).is_some();
    assert!(
        !alive,
        "descendant worker pid {worker_pid} must be terminated before wrapper exits"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn h7_terminal_ctrl_c_process_group_sigint_cleans_up_surviving_worker() {
    let daemon = Daemon::start(DaemonOptions::default());
    let _client = daemon.connect().await;
    let cli = link_cli(daemon.sandbox().root());
    let pid_file = daemon.sandbox().root().join("h7-worker.pid");
    let pid_tmp = daemon.sandbox().root().join("h7-worker.pid.tmp");
    let script = format!(
        "trap 'exit 130' INT; /bin/sh -c 'trap \"\" INT; sleep 0.15; echo $$ > \"{}\" && mv \"{}\" \"{}\"; sleep 30' & wait",
        pid_tmp.display(),
        pid_tmp.display(),
        pid_file.display()
    );
    let data_dir = daemon.data_dir().display().to_string();
    let mut cmd = local_cli_cmd(&daemon, &cli);
    cmd.args([
        "jobs",
        "run",
        "--data-dir",
        &data_dir,
        "--",
        "/bin/sh",
        "-c",
        &script,
    ])
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    cmd.process_group(0);
    let mut child = cmd.spawn().unwrap();
    let pgid = libc::pid_t::try_from(child.id()).unwrap();

    crate::support::pause::wait_for(&pid_file, true).await;
    let worker_pid: u32 = fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();

    minicode_platform::process::held::send_group_signal(pgid, libc::SIGINT);

    let status = tokio::task::spawn_blocking(move || child.wait().unwrap())
        .await
        .unwrap();
    let alive = minicode_platform::process::started_at(worker_pid).is_some();
    if alive {
        minicode_platform::process::held::send_pid_signal(
            libc::pid_t::try_from(worker_pid).unwrap(),
            libc::SIGKILL,
        );
    }
    assert!(
        !alive,
        "terminal Ctrl-C (process-group SIGINT) must not leave descendant worker pid {worker_pid} alive after wrapper exits (status={status:?})"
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
        &["jobs/held-full.jsonl"],
        &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])],
    );
    let origin_cli = flow.daemon.connect_desktop(None).await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    allow_project(&origin_cli, &project.id, &runner_env).await;
    let (_sid, env) =
        start_held_session(&flow, &origin_cli, &project, "full-access", "h4-stdin", 0).await;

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
    let (_sid, env) = start_held_session(
        &flow,
        &origin_cli,
        &project,
        "full-access",
        "h10-missing-inc",
        0,
    )
    .await;

    fs::write(flow.project_dir.join("extra.bin"), b"payload").unwrap();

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

    reached(&flow, "jobs.origin.after_start");
    let inc_archive = flow
        .daemon
        .data_dir()
        .join("jobs/uploads")
        .join(&job_id)
        .join("inc-0.tar");
    if inc_archive.exists() {
        fs::remove_file(&inc_archive).unwrap();
    }
    release(&flow, "jobs.origin.after_start");

    let mut follow = origin_cli
        .subscribe::<JobsFollowTopic>(JobFollowParams {
            app: None,
            job_id: job_id.clone(),
        })
        .await
        .unwrap();
    loop {
        match follow.next().await {
            Step::Snapshot {
                data: JobFollowEvent::Ended { outcome },
                ..
            }
            | Step::Event {
                data: JobFollowEvent::Ended { outcome },
                ..
            } => {
                match outcome {
                    JobOutcome::NotStarted { message } => {
                        assert!(
                            message.contains("missing") || message.contains("inc-0"),
                            "failure must name the missing staged include: {message}"
                        );
                    }
                    other => {
                        panic!("expected NotStarted for missing staged include, got {other:?}")
                    }
                }
                break;
            }
            _ => {}
        }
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

    let mut follow = origin_cli
        .subscribe::<JobsFollowTopic>(JobFollowParams {
            app: None,
            job_id: job_id.clone(),
        })
        .await
        .unwrap();
    loop {
        match follow.next().await {
            Step::Snapshot {
                data: JobFollowEvent::Ended { outcome },
                ..
            }
            | Step::Event {
                data: JobFollowEvent::Ended { outcome },
                ..
            } => {
                assert_eq!(outcome, JobOutcome::Exited { code: 0 });
                break;
            }
            _ => {}
        }
    }
    let got = origin_cli
        .call::<JobsGet>(JobGetParams {
            app: None,
            job_id: job_id.clone(),
        })
        .await
        .unwrap();
    assert!(
        got.file_warnings
            .iter()
            .any(|w| w.contains("missing-dir/*.bin")),
        "unmatched runner --collect pattern must propagate to origin warnings: {:?}",
        got.file_warnings
    );

    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn paused_sweep_reconcile_preserves_concurrently_admitted_lease() {
    let mut opts = DaemonOptions::default();
    opts.env.push((
        "MINICODE_TEST_PAUSE".to_owned(),
        "jobs.sweep.before_reconcile,jobs.sweep.after_reconcile".to_owned(),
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
    let blocker = client
        .call::<JobsSubmit>(submit("h13-blocker", &cwd, vec![]))
        .await
        .unwrap();
    assert!(blocker.admitted);
    client
        .call::<JobsStarted>(JobStartedParams {
            app: None,
            job_id: "h13-blocker".to_owned(),
            pid: owner().pid,
            started_at: owner().started_at,
        })
        .await
        .unwrap();
    let submitted = client
        .call::<JobsSubmit>(submit("h13-j1", &cwd, vec![]))
        .await
        .unwrap();
    assert!(!submitted.admitted);

    wait_for_pause_reached(&daemon, "jobs.sweep.before_reconcile").await;

    let mut follow = client
        .subscribe::<JobsFollowTopic>(JobFollowParams {
            app: None,
            job_id: "h13-j1".to_owned(),
        })
        .await
        .unwrap();
    let _ = follow.next().await;

    client
        .call::<JobsFinished>(JobFinishedParams {
            app: None,
            job_id: "h13-blocker".to_owned(),
            outcome: JobOutcome::Exited { code: 0 },
        })
        .await
        .unwrap();
    loop {
        if let Step::Event {
            data: JobFollowEvent::Admitted,
            ..
        } = follow.next().await
        {
            break;
        }
    }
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
    wait_for_pause_reached(&daemon, "jobs.sweep.after_reconcile").await;
    release_pause(&daemon, "jobs.sweep.after_reconcile");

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
}

#[test]
fn decode_saved_machines_reads_top_level_array_and_rejects_object_wrapper() {
    let valid = json!([{
        "id": "m1",
        "name": "box",
        "environmentId": "env-box",
        "target": "aarch64-apple-darwin",
        "createdAt": 1,
        "ssh": { "target": "user@box" },
        "connection": "connected"
    }]);
    let decoded = minicode_host::internals::compose::decode_saved_machines(valid)
        .expect("top-level array must decode");
    assert_eq!(decoded.len(), 1);
    assert_eq!(decoded[0].id, "m1");
    assert_eq!(decoded[0].name, "box");

    let wrapped = json!({ "machines": [] });
    assert!(
        minicode_host::internals::compose::decode_saved_machines(wrapped).is_err(),
        "wrapped object must fail loudly instead of returning an empty list"
    );
}
