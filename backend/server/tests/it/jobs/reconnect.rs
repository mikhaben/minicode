use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use minicode_client::{ClientOptions, Endpoint, Step};
use minicode_protocol::jobs::{
    JobAckParams, JobFollowEvent, JobFollowParams, JobGetParams, JobOutcome, JobPurpose,
    JobSourcePutParams, JobStartParams, JobStatus, JobStopBy, JobStopParams, JobsAck,
    JobsFollowTopic, JobsGet, JobsSourcePut, JobsStart, JobsStop, TransferPartMeta,
};
use minicode_protocol::settings::{SettingKey, SettingsSet, SettingsSetParams};
use minicode_protocol::{AppId, ClientKind};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::support::daemon::{Daemon, DaemonOptions, TestClient};

fn run_git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Tester")
        .env("GIT_AUTHOR_EMAIL", "tester@localhost")
        .env("GIT_COMMITTER_NAME", "Tester")
        .env("GIT_COMMITTER_EMAIL", "tester@localhost")
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn make_bundle(repo: &Path, job_id: &str, out_file: &Path) -> (String, Vec<u8>, String) {
    let sha = run_git(repo, &["rev-parse", "HEAD"]).trim().to_owned();
    let ref_name = format!("refs/minicode/jobs/{job_id}");
    run_git(repo, &["update-ref", &ref_name, &sha]);
    run_git(
        repo,
        &["bundle", "create", out_file.to_str().unwrap(), &ref_name],
    );
    run_git(repo, &["update-ref", "-d", &ref_name]);
    let bytes = fs::read(out_file).unwrap();
    let digest = hex::encode(Sha256::digest(&bytes));
    (sha, bytes, digest)
}

async fn connect_bridge(daemon: &Daemon) -> TestClient {
    TestClient::connect(
        Endpoint::Socket(daemon.endpoint().socket),
        ClientOptions {
            id: "bridge-reconnect-test".to_owned(),
            kind: ClientKind::Bridge,
            name: "bridge".to_owned(),
            app: None,
            device: None,
            version: None,
            stamp: None,
            grant: None,
            features: Vec::new(),
            observer: None,
        },
    )
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn offline_stop_tombstone_prevents_late_start_and_duplicate_start_is_idempotent() {
    let runner = Daemon::start(DaemonOptions::default());
    let cli = runner.connect().await;
    let bridge = connect_bridge(&runner).await;

    cli.call::<SettingsSet>(SettingsSetParams {
        key: SettingKey::JobsAcceptRemote,
        value: json!(true),
    })
    .await
    .unwrap();
    cli.call::<SettingsSet>(SettingsSetParams {
        key: SettingKey::JobsSlots,
        value: json!(1),
    })
    .await
    .unwrap();

    let stopped = bridge
        .call::<JobsStop>(JobStopParams {
            app: Some(AppId::MINICODE),
            job_id: "unseen-stop".to_owned(),
            by: Some(JobStopBy::User),
        })
        .await
        .unwrap();
    assert_eq!(stopped.job.status, JobStatus::Ended);

    let late = bridge
        .call::<JobsStart>(JobStartParams {
            app: Some(AppId::MINICODE),
            job_id: "unseen-stop".to_owned(),
            purpose: JobPurpose::Job,
            origin: "origin-1".to_owned(),
            workspace_key: "ws_reconnect".to_owned(),
            title: "late start".to_owned(),
            commit: None,
            source: Some(TransferPartMeta {
                name: "bundle".to_owned(),
                bytes: 10,
                sha256: "a".repeat(64),
            }),
            includes: vec![],
            collect: vec![],
            relative_cwd: None,
            command: vec!["/bin/sh".to_owned(), "-c".to_owned(), "exit 0".to_owned()],
            env: BTreeMap::new(),
            locks: vec![],
            timeout_ms: None,
            max_wait_ms: None,
            fresh: false,
        })
        .await
        .unwrap();
    assert!(!late.accepted);
    assert_eq!(late.job.status, JobStatus::Ended);

    let src = runner.sandbox().root().join("replay-repo");
    fs::create_dir_all(&src).unwrap();
    run_git(&src, &["init", "-q"]);
    fs::write(src.join("x.txt"), "x\n").unwrap();
    run_git(&src, &["add", "-A"]);
    run_git(&src, &["commit", "-q", "-m", "init"]);
    let b_path = runner.sandbox().root().join("replay.bundle");
    let (sha, bytes, digest) = make_bundle(&src, "replay-job", &b_path);
    let marker = runner.sandbox().root().join("run-count.log");

    let start_params = JobStartParams {
        app: Some(AppId::MINICODE),
        job_id: "replay-job".to_owned(),
        purpose: JobPurpose::Job,
        origin: "origin-1".to_owned(),
        workspace_key: "ws_replay".to_owned(),
        title: "replay once".to_owned(),
        commit: Some(sha),
        source: Some(TransferPartMeta {
            name: "bundle".to_owned(),
            bytes: bytes.len() as u64,
            sha256: digest,
        }),
        includes: vec![],
        collect: vec![],
        relative_cwd: None,
        command: vec![
            "/bin/sh".to_owned(),
            "-c".to_owned(),
            format!("echo run >> {}", marker.display()),
        ],
        env: BTreeMap::new(),
        locks: vec![],
        timeout_ms: None,
        max_wait_ms: None,
        fresh: false,
    };

    let first = bridge
        .call::<JobsStart>(start_params.clone())
        .await
        .unwrap();
    let replay = bridge.call::<JobsStart>(start_params).await.unwrap();
    assert!(first.accepted && replay.accepted);
    assert_eq!(first.job.id, replay.job.id);

    let mid = bytes.len() / 2;
    let part1 = bridge
        .call::<JobsSourcePut>(JobSourcePutParams {
            app: Some(AppId::MINICODE),
            job_id: "replay-job".to_owned(),
            part: "bundle".to_owned(),
            offset: 0,
            bytes_base64: BASE64.encode(&bytes[..mid]),
        })
        .await
        .unwrap();
    assert_eq!(part1.committed_offset, mid as u64);

    let repeat_part1 = bridge
        .call::<JobsSourcePut>(JobSourcePutParams {
            app: Some(AppId::MINICODE),
            job_id: "replay-job".to_owned(),
            part: "bundle".to_owned(),
            offset: 0,
            bytes_base64: BASE64.encode(&bytes[..mid]),
        })
        .await
        .unwrap();
    assert_eq!(repeat_part1.committed_offset, mid as u64);

    let part2 = bridge
        .call::<JobsSourcePut>(JobSourcePutParams {
            app: Some(AppId::MINICODE),
            job_id: "replay-job".to_owned(),
            part: "bundle".to_owned(),
            offset: mid as u64,
            bytes_base64: BASE64.encode(&bytes[mid..]),
        })
        .await
        .unwrap();
    assert!(part2.verified && part2.queued);

    let mut follow = bridge
        .subscribe::<JobsFollowTopic>(JobFollowParams {
            app: Some(AppId::MINICODE),
            job_id: "replay-job".to_owned(),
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

    let lines = fs::read_to_string(&marker).unwrap();
    assert_eq!(lines.lines().count(), 1, "replayed start ran twice");

    bridge
        .call::<JobsAck>(JobAckParams {
            app: Some(AppId::MINICODE),
            job_id: "replay-job".to_owned(),
        })
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn runner_restart_marks_running_job_lost_and_keeps_queued_jobs() {
    let mut runner = Daemon::start(DaemonOptions::default());
    let cli = runner.connect().await;
    let bridge = connect_bridge(&runner).await;
    cli.call::<SettingsSet>(SettingsSetParams {
        key: SettingKey::JobsAcceptRemote,
        value: json!(true),
    })
    .await
    .unwrap();
    cli.call::<SettingsSet>(SettingsSetParams {
        key: SettingKey::JobsSlots,
        value: json!(1),
    })
    .await
    .unwrap();

    let src = runner.sandbox().root().join("restart-repo");
    fs::create_dir_all(&src).unwrap();
    run_git(&src, &["init", "-q"]);
    fs::write(src.join("r.txt"), "r\n").unwrap();
    run_git(&src, &["add", "-A"]);
    run_git(&src, &["commit", "-q", "-m", "init"]);
    let b_path = runner.sandbox().root().join("restart.bundle");
    let (sha, bytes, digest) = make_bundle(&src, "running-before-restart", &b_path);

    bridge
        .call::<JobsStart>(JobStartParams {
            app: Some(AppId::MINICODE),
            job_id: "running-before-restart".to_owned(),
            purpose: JobPurpose::Job,
            origin: "origin-1".to_owned(),
            workspace_key: "ws_restart".to_owned(),
            title: "running job".to_owned(),
            commit: Some(sha.clone()),
            source: Some(TransferPartMeta {
                name: "bundle".to_owned(),
                bytes: bytes.len() as u64,
                sha256: digest,
            }),
            includes: vec![],
            collect: vec![],
            relative_cwd: None,
            command: vec!["/bin/sh".to_owned(), "-c".to_owned(), "sleep 30".to_owned()],
            env: BTreeMap::new(),
            locks: vec![],
            timeout_ms: None,
            max_wait_ms: None,
            fresh: false,
        })
        .await
        .unwrap();
    bridge
        .call::<JobsSourcePut>(JobSourcePutParams {
            app: Some(AppId::MINICODE),
            job_id: "running-before-restart".to_owned(),
            part: "bundle".to_owned(),
            offset: 0,
            bytes_base64: BASE64.encode(&bytes),
        })
        .await
        .unwrap();

    let mut follow = bridge
        .subscribe::<JobsFollowTopic>(JobFollowParams {
            app: Some(AppId::MINICODE),
            job_id: "running-before-restart".to_owned(),
        })
        .await
        .unwrap();
    loop {
        if let Step::Snapshot {
            data: JobFollowEvent::Admitted,
            ..
        }
        | Step::Event {
            data: JobFollowEvent::Admitted,
            ..
        } = follow.next().await
        {
            break;
        }
    }

    bridge
        .call::<JobsStart>(JobStartParams {
            app: Some(AppId::MINICODE),
            job_id: "queued-across-restart".to_owned(),
            purpose: JobPurpose::Job,
            origin: "origin-1".to_owned(),
            workspace_key: "ws_restart".to_owned(),
            title: "queued job".to_owned(),
            commit: Some(sha),
            source: None,
            includes: vec![],
            collect: vec![],
            relative_cwd: None,
            command: vec!["/bin/sh".to_owned(), "-c".to_owned(), "exit 0".to_owned()],
            env: BTreeMap::new(),
            locks: vec![],
            timeout_ms: None,
            max_wait_ms: None,
            fresh: false,
        })
        .await
        .unwrap();

    drop(follow);
    drop(bridge);
    drop(cli);
    runner.stop();
    runner.restart();

    let bridge = connect_bridge(&runner).await;
    let lost_row = bridge
        .call::<JobsGet>(JobGetParams {
            app: Some(AppId::MINICODE),
            job_id: "running-before-restart".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(lost_row.job.status, JobStatus::Ended);
    assert!(matches!(
        lost_row.job.outcome,
        Some(JobOutcome::Lost { ref message }) if message.contains("restarted")
    ));

    let mut queued_follow = bridge
        .subscribe::<JobsFollowTopic>(JobFollowParams {
            app: Some(AppId::MINICODE),
            job_id: "queued-across-restart".to_owned(),
        })
        .await
        .unwrap();
    loop {
        match queued_follow.next().await {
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
}
