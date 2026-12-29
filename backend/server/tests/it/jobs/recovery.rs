use std::path::{Path, PathBuf};
use std::process::Command;

use minicode_client::Step;
use minicode_protocol::jobs::{
    JobFinishedParams, JobFollowParams, JobGetParams, JobOutcome, JobStartedParams, JobStatus,
    JobSubmitParams, JobsActiveParams, JobsActiveTopic, JobsFinished, JobsFollowTopic, JobsGet,
    JobsStarted, JobsSubmit, ProcessRef,
};
use minicode_protocol::settings::{SettingKey, SettingsSet, SettingsSetParams};
use serde_json::json;

use crate::support::HOST;
use crate::support::daemon::{Daemon, DaemonOptions};

fn link_cli(dir: &Path) -> PathBuf {
    let cli = dir.join("minicode-cli");
    if !cli.exists() {
        std::os::unix::fs::symlink(HOST, &cli).unwrap();
    }
    cli
}

#[tokio::test(flavor = "multi_thread")]
async fn dead_owner_before_started_frees_slot_for_next_waiter() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    client
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::JobsSlots,
            value: json!(1),
        })
        .await
        .unwrap();

    let cwd = daemon.sandbox().home().display().to_string();
    let dead_owner = ProcessRef {
        pid: u32::MAX / 2,
        started_at: "gone".to_owned(),
    };
    let live_owner = ProcessRef {
        pid: std::process::id(),
        started_at: minicode_platform::process::started_at(std::process::id())
            .unwrap_or_else(|| "self".to_owned()),
    };

    let first = client
        .call::<JobsSubmit>(JobSubmitParams {
            app: None,
            job_id: "dead-cli".to_owned(),
            cwd: cwd.clone(),
            title: "first".to_owned(),
            locks: vec![],
            timeout_ms: None,
            max_wait_ms: None,
            owner: dead_owner,
            on: None,
            remote: None,
        })
        .await
        .unwrap();
    assert!(first.admitted);

    let second = client
        .call::<JobsSubmit>(JobSubmitParams {
            app: None,
            job_id: "live-cli".to_owned(),
            cwd,
            title: "second".to_owned(),
            locks: vec![],
            timeout_ms: None,
            max_wait_ms: None,
            owner: live_owner,
            on: None,
            remote: None,
        })
        .await
        .unwrap();
    assert!(!second.admitted);

    let follow = client
        .subscribe::<JobsFollowTopic>(JobFollowParams {
            app: None,
            job_id: "dead-cli".to_owned(),
        })
        .await
        .unwrap();
    drop(follow);

    let mut active = client
        .subscribe::<JobsActiveTopic>(JobsActiveParams { app: None })
        .await
        .unwrap();
    loop {
        match active.next().await {
            Step::Snapshot { data, .. } | Step::Event { data, .. } => {
                if data
                    .running
                    .iter()
                    .any(|job| job.id == "live-cli" && job.status == JobStatus::Starting)
                {
                    break;
                }
            }
            other => panic!("unexpected step {other:?}"),
        }
    }
    let first_row = client
        .call::<JobsGet>(JobGetParams {
            app: None,
            job_id: "dead-cli".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(first_row.job.status, JobStatus::Ended);
}

#[tokio::test(flavor = "multi_thread")]
async fn cli_killed_before_release_never_runs_command_and_frees_slot() {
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
    let marker = daemon.sandbox().root().join("must-not-run");
    let mut holder = minicode_platform::process::held::HeldChild::spawn(
        &cli,
        "pre-release-job",
        &[
            "/bin/sh".into(),
            "-c".into(),
            format!("touch {}", marker.display()).into(),
        ],
    )
    .unwrap();

    let cwd = daemon.sandbox().home().display().to_string();
    let dead_owner = ProcessRef {
        pid: u32::MAX / 2,
        started_at: "gone".to_owned(),
    };
    let submitted = client
        .call::<JobsSubmit>(JobSubmitParams {
            app: None,
            job_id: "pre-release-job".to_owned(),
            cwd,
            title: "pre-release".to_owned(),
            locks: vec![],
            timeout_ms: None,
            max_wait_ms: None,
            owner: dead_owner,
            on: None,
            remote: None,
        })
        .await
        .unwrap();
    assert!(submitted.admitted);

    client
        .call::<JobsStarted>(JobStartedParams {
            app: None,
            job_id: "pre-release-job".to_owned(),
            pid: holder.pid(),
            started_at: holder.started_at().to_owned(),
        })
        .await
        .unwrap();

    holder.abort();
    assert!(!marker.exists(), "command ran even though holder aborted");

    let mut active = client
        .subscribe::<JobsActiveTopic>(JobsActiveParams { app: None })
        .await
        .unwrap();
    loop {
        match active.next().await {
            Step::Snapshot { data, .. } | Step::Event { data, .. } => {
                if data.running.is_empty() {
                    break;
                }
            }
            other => panic!("unexpected step {other:?}"),
        }
    }
    let row = client
        .call::<JobsGet>(JobGetParams {
            app: None,
            job_id: "pre-release-job".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(row.job.status, JobStatus::Ended);
    assert!(matches!(row.job.outcome, Some(JobOutcome::Lost { .. })));
}

#[tokio::test(flavor = "multi_thread")]
async fn cli_killed_while_running_frees_slot_as_lost() {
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
    let data_dir = daemon.data_dir();
    let mut active = client
        .subscribe::<JobsActiveTopic>(JobsActiveParams { app: None })
        .await
        .unwrap();
    let _ = active.next().await;

    let mut child = Command::new(&cli)
        .env("HOME", daemon.sandbox().home())
        .env("MINICODE_TEST", "1")
        .env("MINICODE_TEST_ROOT", daemon.sandbox().root())
        .env("MINICODE_NAMESPACE", "dev")
        .args([
            "jobs",
            "run",
            "--data-dir",
            &data_dir.display().to_string(),
            "--",
            "/bin/sh",
            "-c",
            "sleep 0.2",
        ])
        .spawn()
        .unwrap();

    let job_id = loop {
        if let Step::Event { data, .. } = active.next().await
            && let Some(job) = data
                .running
                .iter()
                .find(|job| job.status == JobStatus::Running)
        {
            break job.id.clone();
        }
    };
    minicode_platform::process::held::send_pid_signal(
        libc::pid_t::try_from(child.id()).unwrap(),
        libc::SIGKILL,
    );
    let _ = child.wait();

    loop {
        if let Step::Event { data, .. } = active.next().await
            && data.running.is_empty()
        {
            break;
        }
    }
    let row = client
        .call::<JobsGet>(JobGetParams { app: None, job_id })
        .await
        .unwrap();
    assert_eq!(row.job.status, JobStatus::Ended);
    assert!(matches!(row.job.outcome, Some(JobOutcome::Lost { .. })));
}

#[tokio::test(flavor = "multi_thread")]
async fn bare_cli_running_jobs_preserve_slots_across_daemon_restart() {
    let mut daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    client
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::JobsSlots,
            value: json!(2),
        })
        .await
        .unwrap();

    let cwd = daemon.sandbox().home().display().to_string();
    let self_ref = ProcessRef {
        pid: std::process::id(),
        started_at: minicode_platform::process::started_at(std::process::id())
            .unwrap_or_else(|| "self".to_owned()),
    };

    for id in ["slot-1", "slot-2"] {
        let submitted = client
            .call::<JobsSubmit>(JobSubmitParams {
                app: None,
                job_id: id.to_owned(),
                cwd: cwd.clone(),
                title: id.to_owned(),
                locks: vec![],
                timeout_ms: None,
                max_wait_ms: None,
                owner: self_ref.clone(),
                on: None,
                remote: None,
            })
            .await
            .unwrap();
        assert!(submitted.admitted);
        client
            .call::<JobsStarted>(JobStartedParams {
                app: None,
                job_id: id.to_owned(),
                pid: self_ref.pid,
                started_at: self_ref.started_at.clone(),
            })
            .await
            .unwrap();
    }

    drop(client);
    daemon.stop();
    daemon.restart();

    let client = daemon.connect().await;
    let third = client
        .call::<JobsSubmit>(JobSubmitParams {
            app: None,
            job_id: "slot-3".to_owned(),
            cwd,
            title: "third".to_owned(),
            locks: vec![],
            timeout_ms: None,
            max_wait_ms: None,
            owner: self_ref,
            on: None,
            remote: None,
        })
        .await
        .unwrap();
    assert!(
        !third.admitted,
        "a third job must not be admitted over two live slots"
    );

    for id in ["slot-1", "slot-2"] {
        client
            .call::<JobsFinished>(JobFinishedParams {
                app: None,
                job_id: id.to_owned(),
                outcome: JobOutcome::Exited { code: 0 },
            })
            .await
            .unwrap();
    }
}
