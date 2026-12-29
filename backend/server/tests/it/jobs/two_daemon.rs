use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use minicode_client::{CallError, ClientOptions, Endpoint, Step};
use minicode_protocol::jobs::{
    JobFollowEvent, JobFollowParams, JobGetParams, JobOutcome, JobProjectSetParams, JobPurpose,
    JobStartParams, JobStatus, JobSubmitParams, JobsActiveParams, JobsActiveTopic, JobsFollowTopic,
    JobsGet, JobsProjectSet, JobsStart, JobsSubmit, ProcessRef, TransferPartMeta,
};
use minicode_protocol::sessions::{HostProject, SessionsCreate};
use minicode_protocol::settings::{SettingKey, SettingsSet, SettingsSetParams};
use minicode_protocol::{AppId, ClientKind};
use minicode_testkit::fake::{BRIDGE_HOST_ENV, BRIDGE_ROOT_ENV};
use serde_json::json;

use crate::flow::agents::{HELD_TURNS, reached, release};
use crate::flow::{Flow, command};
use crate::remote::gateway::until_connected;
use crate::support::daemon::{Daemon, DaemonOptions, TestClient};
use crate::support::fake::Fake;
use crate::support::sandbox::Sandbox;
use crate::support::{FAKE, HOST};

pub(super) fn run_git(dir: &Path, args: &[&str]) -> String {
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

pub(super) fn init_git_repo(dir: &Path) {
    run_git(dir, &["init", "-q"]);
    fs::write(dir.join(".gitignore"), "target/\n").unwrap();
    fs::write(dir.join("hello.txt"), "hello\n").unwrap();
    run_git(dir, &["add", "-A"]);
    run_git(dir, &["commit", "-q", "-m", "initial"]);
}

pub(super) fn link_cli(dir: &Path) -> PathBuf {
    let cli = dir.join("minicode-cli");
    if !cli.exists() {
        std::os::unix::fs::symlink(HOST, &cli).unwrap();
    }
    cli
}

pub(super) fn bridged_flow(
    runner: &Daemon,
    runner_env: &str,
    scenarios: &[&str],
    extra_env: &[(&str, &str)],
) -> (Sandbox, Flow) {
    let tools = Sandbox::new();
    let ssh = tools.root().join("ssh");
    std::os::unix::fs::symlink(FAKE, &ssh).unwrap();
    let ssh_str = ssh.to_str().unwrap().to_owned();
    let runner_root = runner.sandbox().root().to_str().unwrap().to_owned();
    let mut env: Vec<(&str, &str)> = vec![
        ("MINICODE_SSH_BINARY", &ssh_str),
        (BRIDGE_HOST_ENV, HOST),
        (BRIDGE_ROOT_ENV, &runner_root),
    ];
    env.extend_from_slice(extra_env);
    let mut flow = Flow::with_fake(Fake::claude(scenarios), &env);
    init_git_repo(&flow.project_dir);
    flow.daemon.stop();
    {
        let db = rusqlite::Connection::open(flow.daemon.data("db/host.db")).unwrap();
        db.busy_timeout(Duration::from_secs(5)).unwrap();
        db.execute(
            "INSERT INTO machines (id, name, ssh_target, ssh_port, environment_id, target, \
             created_at) VALUES ('m1', 'box', 'user@box', NULL, ?1, 'aarch64-apple-darwin', 1)",
            [runner_env],
        )
        .unwrap();
    }
    flow.daemon.restart();
    (tools, flow)
}

pub(super) async fn start_held_session(
    flow: &Flow,
    client: &TestClient,
    project: &HostProject,
    runtime_mode: &str,
    cmd_id: &str,
    start_idx: usize,
) -> (String, BTreeMap<String, String>) {
    let params = json!({
        "projectId": project.id,
        "harness": "claude",
        "model": "claude:sonnet-5",
        "runtimeMode": runtime_mode,
        "agentMode": "orchestrate",
        "initialMessage": { "text": "Run remote jobs" }
    });
    let session = command::<SessionsCreate>(client, cmd_id, params)
        .await
        .unwrap()
        .session_id;
    reached(flow, HELD_TURNS[start_idx]);
    (session, flow.fake.starts()[start_idx].env.clone())
}

pub(super) fn agent_cli_cmd(flow: &Flow, env: &BTreeMap<String, String>, cli: &Path) -> Command {
    let mut cmd = Command::new(cli);
    cmd.current_dir(&flow.project_dir)
        .env("HOME", flow.daemon.sandbox().home())
        .env("MINICODE_CLI_ENDPOINT", &env["MINICODE_CLI_ENDPOINT"])
        .env("MINICODE_CLI_TOKEN", &env["MINICODE_CLI_TOKEN"])
        .env("MINICODE_TEST", "1")
        .env("MINICODE_TEST_ROOT", flow.daemon.sandbox().root())
        .env("MINICODE_NAMESPACE", "dev");
    cmd
}

pub(super) async fn enable_runner(runner_cli: &TestClient, slots: u32) {
    runner_cli
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::JobsAcceptRemote,
            value: json!(true),
        })
        .await
        .unwrap();
    runner_cli
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::JobsSlots,
            value: json!(slots),
        })
        .await
        .unwrap();
}

pub(super) async fn allow_project(origin_cli: &TestClient, project_id: &str, runner_env: &str) {
    origin_cli
        .call::<JobsProjectSet>(JobProjectSetParams {
            app: None,
            project_id: project_id.to_owned(),
            machines: vec![runner_env.to_owned()],
        })
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn two_daemon_remote_run_streams_output_mirrors_states_exits_and_isolates_collected_files() {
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
    let (_session_id, env) =
        start_held_session(&flow, &origin_cli, &project, "fullAccess", "create-1", 0).await;

    let cli = link_cli(flow.daemon.sandbox().root());

    let mut origin_active = origin_cli
        .subscribe::<JobsActiveTopic>(JobsActiveParams { app: None })
        .await
        .unwrap();
    let _ = origin_active.next().await;

    let run_cli = cli.clone();
    let run_env = env.clone();
    let run_dir = flow.project_dir.clone();
    let run_home = flow.daemon.sandbox().home().to_path_buf();
    let run_root = flow.daemon.sandbox().root().to_path_buf();
    let job1_handle = tokio::task::spawn_blocking(move || {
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
                "mkdir -p out && echo job-one-artifact > out/result.txt && echo streamed-from-runner && sleep 0.3",
            ])
            .output()
            .unwrap()
    });

    let mut saw_running = false;
    let mut saw_ended = false;
    let mut first_job_id = None;
    while !saw_ended {
        if let Step::Event { data, .. } = origin_active.next().await {
            if let Some(job) = data.running.first() {
                first_job_id = Some(job.id.clone());
                if job.status == JobStatus::Running {
                    saw_running = true;
                }
            }
            if let Some(job) = data.recent.first()
                && first_job_id.as_deref() == Some(job.id.as_str())
                && job.status == JobStatus::Ended
            {
                saw_ended = true;
            }
        }
    }
    let out1 = job1_handle.await.unwrap();
    assert_eq!(
        out1.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out1.stderr)
    );
    assert!(
        String::from_utf8_lossy(&out1.stdout).contains("streamed-from-runner"),
        "stdout: {}",
        String::from_utf8_lossy(&out1.stdout)
    );
    assert!(
        saw_running,
        "origin must observe Running state before Ended"
    );

    let stderr1 = String::from_utf8_lossy(&out1.stderr);
    let collected_line = stderr1
        .lines()
        .find(|line| line.contains("out/result.txt"))
        .expect("CLI must print collected file path");
    let printed_path = collected_line
        .split_whitespace()
        .find(|tok| tok.ends_with("out/result.txt"))
        .expect("path token in stderr");
    let content1 = fs::read_to_string(printed_path)
        .expect("printed collected file path must exist and open on origin");
    assert_eq!(content1.trim(), "job-one-artifact");

    let job1_id = first_job_id.unwrap();
    let got1 = origin_cli
        .call::<JobsGet>(JobGetParams {
            app: None,
            job_id: job1_id.clone(),
        })
        .await
        .unwrap();
    assert!(got1.files_dir.is_some());
    assert_eq!(got1.job.outcome, Some(JobOutcome::Exited { code: 0 }));

    let out2 = agent_cli_cmd(&flow, &env, &cli)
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
            "mkdir -p out && echo job-two-overwrite > out/result.txt && exit 7",
        ])
        .output()
        .unwrap();
    assert_eq!(out2.status.code(), Some(7));

    assert_eq!(
        fs::read_to_string(printed_path).unwrap().trim(),
        "job-one-artifact",
        "second job overwriting same filename must not overwrite first job's collected file"
    );

    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_daemon_remote_refusals_and_bridge_path_validation() {
    let runner = Daemon::start(DaemonOptions::default());
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();

    let (_tools, flow) = bridged_flow(
        &runner,
        &runner_env,
        &["agents/operator.jsonl", "agents/operator-second.jsonl"],
        &[(
            "MINICODE_TEST_PAUSE",
            &format!("{},{}", HELD_TURNS[0], HELD_TURNS[1]),
        )],
    );
    let origin_cli = flow.daemon.connect().await;
    until_connected(&origin_cli).await;
    let project = flow.open_project(&origin_cli).await;
    let cli = link_cli(flow.daemon.sandbox().root());

    let bare = Command::new(&cli)
        .current_dir(&flow.project_dir)
        .env("HOME", flow.daemon.sandbox().home())
        .env("MINICODE_TEST", "1")
        .env("MINICODE_TEST_ROOT", flow.daemon.sandbox().root())
        .env("MINICODE_NAMESPACE", "dev")
        .args([
            "jobs",
            "run",
            "--data-dir",
            &flow.daemon.data_dir().display().to_string(),
            "--on",
            "box",
            "--",
            "/bin/sh",
            "-c",
            "exit 0",
        ])
        .output()
        .unwrap();
    assert_ne!(bare.status.code(), Some(0));

    let (_sup_sid, sup_env) =
        start_held_session(&flow, &origin_cli, &project, "supervised", "create-sup", 0).await;
    let sup_out = agent_cli_cmd(&flow, &sup_env, &cli)
        .args([
            "jobs", "run", "--on", "box", "--", "/bin/sh", "-c", "exit 0",
        ])
        .output()
        .unwrap();
    assert_ne!(sup_out.status.code(), Some(0));
    assert!(
        String::from_utf8_lossy(&sup_out.stderr).contains("full access"),
        "{}",
        String::from_utf8_lossy(&sup_out.stderr)
    );

    let (_full_sid, full_env) =
        start_held_session(&flow, &origin_cli, &project, "fullAccess", "create-full", 1).await;

    let not_allowed = agent_cli_cmd(&flow, &full_env, &cli)
        .args([
            "jobs", "run", "--on", "box", "--", "/bin/sh", "-c", "exit 0",
        ])
        .output()
        .unwrap();
    assert_ne!(not_allowed.status.code(), Some(0));

    allow_project(&origin_cli, &project.id, &runner_env).await;

    let runner_off = agent_cli_cmd(&flow, &full_env, &cli)
        .args([
            "jobs", "run", "--on", "box", "--", "/bin/sh", "-c", "exit 0",
        ])
        .output()
        .unwrap();
    assert_ne!(runner_off.status.code(), Some(0));

    enable_runner(&runner_cli, 1).await;

    let unset_env = agent_cli_cmd(&flow, &full_env, &cli)
        .env_remove("DEFINITELY_UNSET_JOB_VAR")
        .args([
            "jobs",
            "run",
            "--on",
            "box",
            "--env",
            "DEFINITELY_UNSET_JOB_VAR",
            "--",
            "/bin/sh",
            "-c",
            "exit 0",
        ])
        .output()
        .unwrap();
    assert_eq!(unset_env.status.code(), Some(2));

    let inline_env = agent_cli_cmd(&flow, &full_env, &cli)
        .args([
            "jobs",
            "run",
            "--on",
            "box",
            "--",
            "/bin/sh",
            "-c",
            "FOO=1 echo hi",
        ])
        .output()
        .unwrap();
    assert_ne!(inline_env.status.code(), Some(0));

    let secret_env = agent_cli_cmd(&flow, &full_env, &cli)
        .env("GITHUB_TOKEN", "secret-val")
        .args([
            "jobs",
            "run",
            "--on",
            "box",
            "--env",
            "GITHUB_TOKEN",
            "--",
            "/bin/sh",
            "-c",
            "exit 0",
        ])
        .output()
        .unwrap();
    assert_ne!(secret_env.status.code(), Some(0));

    let local_path = agent_cli_cmd(&flow, &full_env, &cli)
        .args([
            "jobs",
            "run",
            "--on",
            "box",
            "--",
            "cat",
            "/var/custom/local-only.txt",
        ])
        .output()
        .unwrap();
    assert_ne!(local_path.status.code(), Some(0));

    fs::write(flow.project_dir.join(".env"), "API_KEY=secret\n").unwrap();
    let secret_file = agent_cli_cmd(&flow, &full_env, &cli)
        .args([
            "jobs", "run", "--on", "box", "--", "/bin/sh", "-c", "exit 0",
        ])
        .output()
        .unwrap();
    assert_ne!(secret_file.status.code(), Some(0));
    fs::remove_file(flow.project_dir.join(".env")).unwrap();

    let bridge = TestClient::connect(
        Endpoint::Socket(runner.endpoint().socket),
        ClientOptions {
            id: "bridge-validation-test".to_owned(),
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
    .unwrap();

    let bad_id = bridge
        .call::<JobsStart>(JobStartParams {
            app: Some(AppId::MINICODE),
            job_id: "../escape".to_owned(),
            purpose: JobPurpose::Job,
            origin: "origin-1".to_owned(),
            workspace_key: "ws_val".to_owned(),
            title: "bad id".to_owned(),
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
    assert!(matches!(bad_id, CallError::Server(_)));

    let bad_inc = bridge
        .call::<JobsStart>(JobStartParams {
            app: Some(AppId::MINICODE),
            job_id: "valid-id-1".to_owned(),
            purpose: JobPurpose::Job,
            origin: "origin-1".to_owned(),
            workspace_key: "ws_val".to_owned(),
            title: "bad inc".to_owned(),
            commit: None,
            source: None,
            includes: vec![TransferPartMeta {
                name: "../evil".to_owned(),
                bytes: 10,
                sha256: "0".repeat(64),
            }],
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
    assert!(matches!(bad_inc, CallError::Server(_)));

    let bad_rel = bridge
        .call::<JobsStart>(JobStartParams {
            app: Some(AppId::MINICODE),
            job_id: "valid-id-2".to_owned(),
            purpose: JobPurpose::Job,
            origin: "origin-1".to_owned(),
            workspace_key: "ws_val".to_owned(),
            title: "bad rel".to_owned(),
            commit: None,
            source: None,
            includes: vec![],
            collect: vec![],
            relative_cwd: Some("../outside".to_owned()),
            command: vec!["/bin/sh".to_owned(), "-c".to_owned(), "exit 0".to_owned()],
            env: BTreeMap::new(),
            locks: vec![],
            timeout_ms: None,
            max_wait_ms: None,
            fresh: false,
        })
        .await
        .unwrap_err();
    assert!(matches!(bad_rel, CallError::Server(_)));

    release(&flow, HELD_TURNS[0]);
    release(&flow, HELD_TURNS[1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_concurrent_uploads_exceeding_free_space_reserve_atomically() {
    const MIB: u64 = 1 << 20;
    const GIB: u64 = 1 << 30;
    let root = tempfile::Builder::new()
        .prefix("mcjobdisk")
        .tempdir_in("/tmp")
        .unwrap();
    fs::write(
        root.path().join("free-space"),
        format!("{} {}", 2 * GIB + 600 * MIB, 100 * GIB),
    )
    .unwrap();
    let runner = Daemon::start(DaemonOptions {
        env: vec![(
            "MINICODE_TEST_ROOT".to_owned(),
            root.path().display().to_string(),
        )],
    });
    let cli = runner.connect().await;
    enable_runner(&cli, 2).await;

    let bridge = TestClient::connect(
        Endpoint::Socket(runner.endpoint().socket),
        ClientOptions {
            id: "bridge-disk-test".to_owned(),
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
    .unwrap();

    let make_params = |id: &str| JobStartParams {
        app: Some(AppId::MINICODE),
        job_id: id.to_owned(),
        purpose: JobPurpose::Job,
        origin: "origin-1".to_owned(),
        workspace_key: "ws_disk".to_owned(),
        title: id.to_owned(),
        commit: None,
        source: Some(TransferPartMeta {
            name: "bundle".to_owned(),
            bytes: 400 * MIB,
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
    };

    let (r1, r2) = tokio::join!(
        bridge.call::<JobsStart>(make_params("disk-a")),
        bridge.call::<JobsStart>(make_params("disk-b")),
    );
    let ok_count = usize::from(r1.is_ok()) + usize::from(r2.is_ok());
    let err_count = usize::from(r1.is_err()) + usize::from(r2.is_err());
    assert_eq!(ok_count, 1, "r1={r1:?} r2={r2:?}");
    assert_eq!(err_count, 1, "r1={r1:?} r2={r2:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_job_ending_in_runner_queue_ends_on_origin() {
    let runner = Daemon::start(DaemonOptions::default());
    let runner_cli = runner.connect().await;
    let runner_env = runner_cli.welcome().environment_id.clone();
    enable_runner(&runner_cli, 0).await;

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
    let (_session_id, env) =
        start_held_session(&flow, &origin_cli, &project, "fullAccess", "create-q", 0).await;

    let cli = link_cli(flow.daemon.sandbox().root());
    let out = agent_cli_cmd(&flow, &env, &cli)
        .args([
            "jobs",
            "run",
            "--on",
            "box",
            "--max-wait",
            "1s",
            "--",
            "/bin/sh",
            "-c",
            "exit 0",
        ])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(75),
        "queue max-wait expiry on runner should exit 75: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn jobs_submit_owner_ref_validation_and_follow_sanity() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let cwd = daemon.sandbox().home().display().to_string();
    let self_ref = ProcessRef {
        pid: std::process::id(),
        started_at: minicode_platform::process::started_at(std::process::id())
            .unwrap_or_else(|| "self".to_owned()),
    };
    let res = client
        .call::<JobsSubmit>(JobSubmitParams {
            app: None,
            job_id: "sanity-1".to_owned(),
            cwd,
            title: "sanity".to_owned(),
            locks: vec![],
            timeout_ms: None,
            max_wait_ms: None,
            owner: self_ref,
            on: None,
            remote: None,
        })
        .await
        .unwrap();
    assert!(res.admitted);
    let mut follow = client
        .subscribe::<JobsFollowTopic>(JobFollowParams {
            app: None,
            job_id: "sanity-1".to_owned(),
        })
        .await
        .unwrap();
    assert!(matches!(
        follow.next().await,
        Step::Snapshot {
            data: JobFollowEvent::Admitted,
            ..
        }
    ));
}
