use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use minicode_client::{CallError, ClientOptions, Endpoint, Step};
use minicode_protocol::jobs::{
    JobAckParams, JobFilesGetParams, JobFilesListParams, JobFollowEvent, JobFollowParams,
    JobGetParams, JobLogParams, JobOutcome, JobProjectGetParams, JobProjectSetParams, JobPurpose,
    JobRemoteSpec, JobSourceHaveParams, JobSourcePutParams, JobStartParams, JobStatus, JobStopBy,
    JobStopParams, JobSubmitParams, JobsAck, JobsFilesGet, JobsFilesList, JobsFollowTopic, JobsGet,
    JobsLogTopic, JobsProjectGet, JobsProjectSet, JobsSourceHave, JobsSourcePut, JobsStart,
    JobsStop, JobsSubmit, ProcessRef, TransferPartMeta,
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
            id: format!("bridge-runner-test-{}", uuid::Uuid::new_v4()),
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
async fn runner_enforces_bridge_only_consent_warm_workspace_fresh_corrupt_chunk_and_collect() {
    let runner = Daemon::start(DaemonOptions::default());
    let local_cli = runner.connect().await;
    let bridge = connect_bridge(&runner).await;

    let off_err = bridge
        .call::<JobsSourceHave>(JobSourceHaveParams {
            app: Some(AppId::MINICODE),
            workspace_key: "ws_key_1".to_owned(),
            purpose: JobPurpose::Job,
        })
        .await
        .unwrap_err();
    assert!(
        matches!(off_err, CallError::Server(e) if e.reason.as_deref() == Some("runner_refused"))
    );

    local_cli
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::JobsAcceptRemote,
            value: json!(true),
        })
        .await
        .unwrap();
    local_cli
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::JobsSlots,
            value: json!(1),
        })
        .await
        .unwrap();

    let non_bridge_err = local_cli
        .call::<JobsStart>(JobStartParams {
            app: Some(AppId::MINICODE),
            job_id: "local-forbidden".to_owned(),
            purpose: JobPurpose::Job,
            origin: "origin-1".to_owned(),
            workspace_key: "ws_key_1".to_owned(),
            title: "bad".to_owned(),
            commit: None,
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
        .unwrap_err();
    assert!(
        matches!(non_bridge_err, CallError::Server(e) if e.reason.as_deref() == Some("bridge_only"))
    );

    let src_repo = runner.sandbox().root().join("src-repo");
    fs::create_dir_all(&src_repo).unwrap();
    run_git(&src_repo, &["init", "-q"]);
    fs::write(src_repo.join(".gitignore"), "target/\n").unwrap();
    fs::write(src_repo.join("keep.txt"), "one\n").unwrap();
    fs::write(src_repo.join("gone.txt"), "will-delete\n").unwrap();
    run_git(&src_repo, &["add", "-A"]);
    run_git(&src_repo, &["commit", "-q", "-m", "v1"]);

    let b1_path = runner.sandbox().root().join("j1.bundle");
    let (sha1, b1_bytes, b1_sha256) = make_bundle(&src_repo, "remote-j1", &b1_path);

    let started1 = bridge
        .call::<JobsStart>(JobStartParams {
            app: Some(AppId::MINICODE),
            job_id: "remote-j1".to_owned(),
            purpose: JobPurpose::Job,
            origin: "origin-1".to_owned(),
            workspace_key: "ws_key_1".to_owned(),
            title: "first remote".to_owned(),
            commit: Some(sha1.clone()),
            source: Some(TransferPartMeta {
                name: "bundle".to_owned(),
                bytes: b1_bytes.len() as u64,
                sha256: b1_sha256.clone(),
            }),
            includes: vec![],
            collect: vec!["out/*.txt".to_owned()],
            relative_cwd: None,
            command: vec![
                "/bin/sh".to_owned(),
                "-c".to_owned(),
                "mkdir -p target out && echo warm > target/marker && echo artifact1 > out/res.txt && echo hello-remote".to_owned(),
            ],
            env: BTreeMap::new(),
            locks: vec![],
            timeout_ms: None,
            max_wait_ms: None,
            fresh: false,
        })
        .await
        .unwrap();
    assert!(started1.accepted);

    let mut bad_bytes = b1_bytes.clone();
    bad_bytes[0] ^= 0xff;
    let corrupt_err = bridge
        .call::<JobsSourcePut>(JobSourcePutParams {
            app: Some(AppId::MINICODE),
            job_id: "remote-j1".to_owned(),
            part: "bundle".to_owned(),
            offset: 0,
            bytes_base64: BASE64.encode(&bad_bytes),
        })
        .await
        .unwrap_err();
    assert!(
        matches!(corrupt_err, CallError::Server(e) if e.reason.as_deref() == Some("upload_digest_mismatch"))
    );

    let put1 = bridge
        .call::<JobsSourcePut>(JobSourcePutParams {
            app: Some(AppId::MINICODE),
            job_id: "remote-j1".to_owned(),
            part: "bundle".to_owned(),
            offset: 0,
            bytes_base64: BASE64.encode(&b1_bytes),
        })
        .await
        .unwrap();
    assert!(put1.verified && put1.queued);

    let mut follow1 = bridge
        .subscribe::<JobsFollowTopic>(JobFollowParams {
            app: Some(AppId::MINICODE),
            job_id: "remote-j1".to_owned(),
        })
        .await
        .unwrap();
    loop {
        match follow1.next().await {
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

    let files1 = bridge
        .call::<JobsFilesList>(JobFilesListParams {
            app: Some(AppId::MINICODE),
            job_id: "remote-j1".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(files1.files.len(), 1);
    assert_eq!(files1.files[0].path, "out/res.txt");
    let expected_hash = files1.files[0].sha256.clone();

    fs::remove_file(src_repo.join("gone.txt")).unwrap();
    run_git(&src_repo, &["add", "-A"]);
    run_git(&src_repo, &["commit", "-q", "-m", "v2"]);
    let b2_path = runner.sandbox().root().join("j2.bundle");
    let (sha2, b2_bytes, b2_sha256) = make_bundle(&src_repo, "remote-j2", &b2_path);

    bridge
        .call::<JobsStart>(JobStartParams {
            app: Some(AppId::MINICODE),
            job_id: "remote-j2".to_owned(),
            purpose: JobPurpose::Job,
            origin: "origin-1".to_owned(),
            workspace_key: "ws_key_1".to_owned(),
            title: "warm check".to_owned(),
            commit: Some(sha2.clone()),
            source: Some(TransferPartMeta {
                name: "bundle".to_owned(),
                bytes: b2_bytes.len() as u64,
                sha256: b2_sha256,
            }),
            includes: vec![],
            collect: vec![],
            relative_cwd: None,
            command: vec![
                "/bin/sh".to_owned(),
                "-c".to_owned(),
                "test -f target/marker && test ! -e gone.txt && mkdir -p out && echo overwrite > out/res.txt"
                    .to_owned(),
            ],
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
            job_id: "remote-j2".to_owned(),
            part: "bundle".to_owned(),
            offset: 0,
            bytes_base64: BASE64.encode(&b2_bytes),
        })
        .await
        .unwrap();

    let mut follow2 = bridge
        .subscribe::<JobsFollowTopic>(JobFollowParams {
            app: Some(AppId::MINICODE),
            job_id: "remote-j2".to_owned(),
        })
        .await
        .unwrap();
    loop {
        match follow2.next().await {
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

    let fetched = bridge
        .call::<JobsFilesGet>(JobFilesGetParams {
            app: Some(AppId::MINICODE),
            job_id: "remote-j1".to_owned(),
            path: "out/res.txt".to_owned(),
            offset: 0,
            max_bytes: None,
        })
        .await
        .unwrap();
    let decoded = BASE64.decode(&fetched.bytes_base64).unwrap();
    assert_eq!(hex::encode(Sha256::digest(&decoded)), expected_hash);
    assert_eq!(String::from_utf8_lossy(&decoded).trim(), "artifact1");
    assert!(files1.files_dir.is_some());

    bridge
        .call::<JobsAck>(JobAckParams {
            app: Some(AppId::MINICODE),
            job_id: "remote-j1".to_owned(),
        })
        .await
        .unwrap();

    bridge
        .call::<JobsStart>(JobStartParams {
            app: Some(AppId::MINICODE),
            job_id: "remote-j3-fresh".to_owned(),
            purpose: JobPurpose::Job,
            origin: "origin-1".to_owned(),
            workspace_key: "ws_key_1".to_owned(),
            title: "fresh check".to_owned(),
            commit: Some(sha2),
            source: None,
            includes: vec![],
            collect: vec![],
            relative_cwd: None,
            command: vec![
                "/bin/sh".to_owned(),
                "-c".to_owned(),
                "test ! -e target/marker".to_owned(),
            ],
            env: BTreeMap::new(),
            locks: vec![],
            timeout_ms: None,
            max_wait_ms: None,
            fresh: true,
        })
        .await
        .unwrap();

    let mut follow3 = bridge
        .subscribe::<JobsFollowTopic>(JobFollowParams {
            app: Some(AppId::MINICODE),
            job_id: "remote-j3-fresh".to_owned(),
        })
        .await
        .unwrap();
    loop {
        match follow3.next().await {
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

    let mut log_sub = bridge
        .subscribe::<JobsLogTopic>(JobLogParams {
            app: Some(AppId::MINICODE),
            job_id: "remote-j1".to_owned(),
            offset: 0,
        })
        .await
        .unwrap();
    let Step::Snapshot {
        data: log_chunk, ..
    } = log_sub.next().await
    else {
        panic!("expected log snapshot");
    };
    let text =
        String::from_utf8_lossy(&BASE64.decode(&log_chunk.data_base64).unwrap()).into_owned();
    assert!(text.contains("hello-remote"), "{text}");

    let row = bridge
        .call::<JobsGet>(JobGetParams {
            app: Some(AppId::MINICODE),
            job_id: "remote-j1".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(row.job.status, JobStatus::Ended);
}

#[tokio::test(flavor = "multi_thread")]
async fn bare_cli_cannot_submit_remote_job_and_project_permissions_roundtrip() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;

    let err = client
        .call::<JobsSubmit>(JobSubmitParams {
            app: None,
            job_id: "bare-remote".to_owned(),
            cwd: daemon.sandbox().home().display().to_string(),
            title: "remote".to_owned(),
            locks: vec![],
            timeout_ms: None,
            max_wait_ms: None,
            owner: ProcessRef {
                pid: std::process::id(),
                started_at: minicode_platform::process::started_at(std::process::id())
                    .unwrap_or_else(|| "self".to_owned()),
            },
            on: Some("other".to_owned()),
            remote: Some(JobRemoteSpec {
                argv: vec!["/bin/sh".to_owned(), "-c".to_owned(), "exit 0".to_owned()],
                ..JobRemoteSpec::default()
            }),
        })
        .await
        .unwrap_err();
    assert!(matches!(err, CallError::Server(e) if e.reason.as_deref() == Some("needs_session")));

    let set = client
        .call::<JobsProjectSet>(JobProjectSetParams {
            app: None,
            project_id: "proj-1".to_owned(),
            machines: vec!["env-b".to_owned(), "env-a".to_owned()],
        })
        .await
        .unwrap();
    assert_eq!(set.machines, vec!["env-a".to_owned(), "env-b".to_owned()]);

    let got = client
        .call::<JobsProjectGet>(JobProjectGetParams {
            app: None,
            project_id: "proj-1".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(got.machines, vec!["env-a".to_owned(), "env-b".to_owned()]);
}

#[tokio::test(flavor = "multi_thread")]
async fn turning_accept_remote_off_during_upload_ends_preparing_job() {
    let runner = Daemon::start(DaemonOptions::default());
    let cli = runner.connect().await;
    let bridge = connect_bridge(&runner).await;

    cli.call::<SettingsSet>(SettingsSetParams {
        key: SettingKey::JobsAcceptRemote,
        value: json!(true),
    })
    .await
    .unwrap();

    bridge
        .call::<JobsStart>(JobStartParams {
            app: Some(AppId::MINICODE),
            job_id: "mid-upload".to_owned(),
            purpose: JobPurpose::Job,
            origin: "origin-1".to_owned(),
            workspace_key: "ws_key_off".to_owned(),
            title: "preparing".to_owned(),
            commit: None,
            source: Some(TransferPartMeta {
                name: "bundle".to_owned(),
                bytes: 1024,
                sha256: "0".repeat(64),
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

    cli.call::<SettingsSet>(SettingsSetParams {
        key: SettingKey::JobsAcceptRemote,
        value: json!(false),
    })
    .await
    .unwrap();

    let mut follow = bridge
        .subscribe::<JobsFollowTopic>(JobFollowParams {
            app: Some(AppId::MINICODE),
            job_id: "mid-upload".to_owned(),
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
                assert_eq!(
                    outcome,
                    JobOutcome::Stopped {
                        by: JobStopBy::User
                    }
                );
                break;
            }
            _ => {}
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn runner_stop_kills_whole_process_group() {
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

    let src = runner.sandbox().root().join("stop-repo");
    fs::create_dir_all(&src).unwrap();
    run_git(&src, &["init", "-q"]);
    fs::write(src.join("a.txt"), "a\n").unwrap();
    run_git(&src, &["add", "-A"]);
    run_git(&src, &["commit", "-q", "-m", "init"]);
    let b_path = runner.sandbox().root().join("stop.bundle");
    let (sha, bytes, digest) = make_bundle(&src, "stop-pg", &b_path);
    let pid_file = runner.sandbox().root().join("child-sleep.pid");

    bridge
        .call::<JobsStart>(JobStartParams {
            app: Some(AppId::MINICODE),
            job_id: "stop-pg".to_owned(),
            purpose: JobPurpose::Job,
            origin: "origin-1".to_owned(),
            workspace_key: "ws_stop".to_owned(),
            title: "stop group".to_owned(),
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
                format!("sleep 30 & echo $! > {}; wait", pid_file.display()),
            ],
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
            job_id: "stop-pg".to_owned(),
            part: "bundle".to_owned(),
            offset: 0,
            bytes_base64: BASE64.encode(&bytes),
        })
        .await
        .unwrap();

    let mut follow = bridge
        .subscribe::<JobsFollowTopic>(JobFollowParams {
            app: Some(AppId::MINICODE),
            job_id: "stop-pg".to_owned(),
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
        .call::<JobsStop>(JobStopParams {
            app: Some(AppId::MINICODE),
            job_id: "stop-pg".to_owned(),
            by: Some(JobStopBy::User),
        })
        .await
        .unwrap();

    loop {
        if let Step::Event {
            data: JobFollowEvent::Ended { outcome },
            ..
        } = follow.next().await
        {
            assert!(matches!(outcome, JobOutcome::Stopped { .. }));
            break;
        }
    }
    if let Ok(text) = fs::read_to_string(&pid_file)
        && let Ok(pid) = text.trim().parse::<u32>()
    {
        assert!(
            minicode_platform::process::started_at(pid).is_none(),
            "stopped runner job left child process {pid} alive"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn repeated_start_during_bundle_import_preserves_upload_and_queues_job() {
    let runner = Daemon::start(DaemonOptions {
        env: vec![(
            "MINICODE_TEST_PAUSE".to_owned(),
            "jobs.runner.during_import".to_owned(),
        )],
    });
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

    let src = runner.sandbox().root().join("import-race-repo");
    fs::create_dir_all(&src).unwrap();
    run_git(&src, &["init", "-q"]);
    fs::write(src.join("a.txt"), "hello\n").unwrap();
    run_git(&src, &["add", "-A"]);
    run_git(&src, &["commit", "-q", "-m", "init"]);
    let b_path = runner.sandbox().root().join("import-race.bundle");
    let (sha, bytes, digest) = make_bundle(&src, "import-race", &b_path);

    let start_params = JobStartParams {
        app: Some(AppId::MINICODE),
        job_id: "import-race".to_owned(),
        purpose: JobPurpose::Job,
        origin: "origin-1".to_owned(),
        workspace_key: "ws_import_race".to_owned(),
        title: "import race".to_owned(),
        commit: Some(sha),
        source: Some(TransferPartMeta {
            name: "bundle".to_owned(),
            bytes: bytes.len() as u64,
            sha256: digest,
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
    };

    bridge
        .call::<JobsStart>(start_params.clone())
        .await
        .unwrap();

    let bridge_put = connect_bridge(&runner).await;
    let encoded = BASE64.encode(&bytes);
    let put_task = tokio::spawn(async move {
        bridge_put
            .call::<JobsSourcePut>(JobSourcePutParams {
                app: Some(AppId::MINICODE),
                job_id: "import-race".to_owned(),
                part: "bundle".to_owned(),
                offset: 0,
                bytes_base64: encoded,
            })
            .await
    });

    let pause_dir = runner.sandbox().root().join("pause");
    crate::support::daemon::wait_for_file(&pause_dir.join("jobs.runner.during_import.reached"));

    let bridge_retry = connect_bridge(&runner).await;
    let retry_start =
        tokio::spawn(async move { bridge_retry.call::<JobsStart>(start_params).await });

    crate::support::daemon::wait_for_file(
        &pause_dir.join("jobs.runner.start_waiting_import.reached"),
    );
    assert!(
        !retry_start.is_finished(),
        "retry must wait until import finishes"
    );
    assert!(
        runner.data_dir().join("jobs/uploads/import-race").is_dir(),
        "upload folder must stay intact while import is in progress"
    );

    fs::write(pause_dir.join("jobs.runner.during_import.release"), b"").unwrap();

    let put_res = put_task.await.unwrap().unwrap();
    assert!(put_res.verified && put_res.queued);
    let retry_res = retry_start.await.unwrap().unwrap();
    assert!(retry_res.accepted);
    assert_ne!(retry_res.job.status, JobStatus::Preparing);

    let mut follow = bridge
        .subscribe::<JobsFollowTopic>(JobFollowParams {
            app: Some(AppId::MINICODE),
            job_id: "import-race".to_owned(),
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
}

#[tokio::test(flavor = "multi_thread")]
async fn runner_job_ended_before_mark_running_kills_child_and_frees_slot() {
    let runner = Daemon::start(DaemonOptions {
        env: vec![(
            "MINICODE_TEST_PAUSE".to_owned(),
            "jobs.runner.before_mark_running".to_owned(),
        )],
    });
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

    let src = runner.sandbox().root().join("before-mark-repo");
    fs::create_dir_all(&src).unwrap();
    run_git(&src, &["init", "-q"]);
    fs::write(src.join("a.txt"), "hello\n").unwrap();
    run_git(&src, &["add", "-A"]);
    run_git(&src, &["commit", "-q", "-m", "init"]);
    let b_path = runner.sandbox().root().join("before-mark.bundle");
    let (sha, bytes, digest) = make_bundle(&src, "pre-mark-1", &b_path);
    let pid_file = runner.sandbox().root().join("pre-mark.pid");

    bridge
        .call::<JobsStart>(JobStartParams {
            app: Some(AppId::MINICODE),
            job_id: "pre-mark-1".to_owned(),
            purpose: JobPurpose::Job,
            origin: "origin-1".to_owned(),
            workspace_key: "ws_pre_mark".to_owned(),
            title: "pre-mark-1".to_owned(),
            commit: Some(sha.clone()),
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
                format!("echo $$ > {}; sleep 30", pid_file.display()),
            ],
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
            job_id: "pre-mark-1".to_owned(),
            part: "bundle".to_owned(),
            offset: 0,
            bytes_base64: BASE64.encode(&bytes),
        })
        .await
        .unwrap();

    let pause_dir = runner.sandbox().root().join("pause");
    crate::support::daemon::wait_for_file(
        &pause_dir.join("jobs.runner.before_mark_running.reached"),
    );

    bridge
        .call::<JobsStop>(JobStopParams {
            app: Some(AppId::MINICODE),
            job_id: "pre-mark-1".to_owned(),
            by: Some(JobStopBy::User),
        })
        .await
        .unwrap();
    fs::write(
        pause_dir.join("jobs.runner.before_mark_running.release"),
        b"",
    )
    .unwrap();

    bridge
        .call::<JobsStart>(JobStartParams {
            app: Some(AppId::MINICODE),
            job_id: "pre-mark-2".to_owned(),
            purpose: JobPurpose::Job,
            origin: "origin-1".to_owned(),
            workspace_key: "ws_pre_mark".to_owned(),
            title: "pre-mark-2".to_owned(),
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

    let mut follow2 = bridge
        .subscribe::<JobsFollowTopic>(JobFollowParams {
            app: Some(AppId::MINICODE),
            job_id: "pre-mark-2".to_owned(),
        })
        .await
        .unwrap();
    loop {
        match follow2.next().await {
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

    if let Ok(text) = fs::read_to_string(&pid_file)
        && let Ok(pid) = text.trim().parse::<u32>()
    {
        assert!(
            minicode_platform::process::started_at(pid).is_none(),
            "job ended before mark_running left child process {pid} alive"
        );
    }
}
