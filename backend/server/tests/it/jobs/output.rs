use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use minicode_client::{CallError, Step};
use minicode_kernel::error::ErrorCode;
use minicode_protocol::jobs::{
    JobFinishedParams, JobLogAppendParams, JobLogAppendResult, JobLogChunk, JobLogParams,
    JobLogReadParams, JobLogReadResult, JobOutcome, JobStartedParams, JobsFinished, JobsList,
    JobsListParams, JobsLogAppend, JobsLogRead, JobsLogTopic, JobsStarted, JobsSubmit,
};
use rustix::pty::OpenptFlags;

use super::two_daemon::link_cli;
use super::{owner, submit};
use crate::support::daemon::{Daemon, DaemonOptions, TestClient};

fn run_job(daemon: &Daemon, label: &str, script: &str) -> Command {
    let cli = link_cli(daemon.sandbox().root());
    let mut cmd = daemon.sandbox().command(&cli);
    cmd.env("MINICODE_NAMESPACE", "dev")
        .args(["jobs", "run", "--label", label, "--data-dir"])
        .arg(daemon.data_dir())
        .args(["--", "/bin/sh", "-c", script]);
    cmd
}

async fn log_of(client: &TestClient, label: &str) -> JobLogReadResult {
    let listed = client
        .call::<JobsList>(JobsListParams {
            include_ended: Some(true),
            ..JobsListParams::default()
        })
        .await
        .unwrap();
    let job = listed
        .jobs
        .iter()
        .find(|job| job.title == label)
        .unwrap_or_else(|| panic!("no job {label}: {:?}", listed.jobs));
    client
        .call::<JobsLogRead>(JobLogReadParams {
            app: None,
            job_id: job.id.clone(),
            tail_lines: Some(200),
            max_bytes: None,
        })
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_piped_local_job_keeps_its_streams_and_exit_code_and_its_output_is_in_the_log() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;

    let out = run_job(&daemon, "streams", "echo to-out; echo to-err >&2; exit 3")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(out.stdout, b"to-out\n");
    assert_eq!(out.stderr, b"to-err\n");

    let log = log_of(&client, "streams").await;
    assert_eq!(log.total_bytes, 14);
    assert!(log.text.contains("to-out") && log.text.contains("to-err"));
}

#[tokio::test(flavor = "multi_thread")]
async fn streams_sharing_one_file_keep_their_order_and_are_complete_when_the_cli_exits() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let path = daemon.sandbox().root().join("shared.log");
    let shared = File::create(&path).unwrap();

    let script = "i=0; while [ $i -lt 3000 ]; do echo out-$i; echo err-$i >&2; i=$((i+1)); done";
    let status = run_job(&daemon, "shared", script)
        .stdout(shared.try_clone().unwrap())
        .stderr(shared)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(0));

    let expected: String = (0..3000).map(|i| format!("out-{i}\nerr-{i}\n")).collect();
    assert!(
        fs::read_to_string(&path).unwrap() == expected,
        "the caller's file differs from what the command wrote"
    );
    let log = log_of(&client, "shared").await;
    assert_eq!(log.total_bytes, expected.len() as u64);
    assert!(log.text.trim_end().ends_with("out-2999\nerr-2999"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_writer_left_behind_neither_holds_the_cli_nor_loses_the_callers_pipe() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let gate = daemon.sandbox().root().join("gate");
    make_fifo(&gate);

    let script = format!("(read line < '{}'; echo late) & echo now", gate.display());
    let mut child = run_job(&daemon, "left-behind", &script)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let status = tokio::task::spawn_blocking(move || child.wait().unwrap())
        .await
        .unwrap();
    assert_eq!(status.code(), Some(0));
    assert_eq!(log_of(&client, "left-behind").await.text.trim_end(), "now");

    let seen = tokio::task::spawn_blocking(move || {
        fs::write(&gate, "go\n").unwrap();
        let mut seen = String::new();
        stdout.read_to_string(&mut seen).unwrap();
        seen
    })
    .await
    .unwrap();
    assert_eq!(seen, "now\nlate\n");
}

fn make_fifo(path: &Path) {
    let made = Command::new("/usr/bin/mkfifo").arg(path).status().unwrap();
    assert!(made.success());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_stays_a_terminal_and_is_not_recorded() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let master = rustix::pty::openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
    rustix::pty::grantpt(&master).unwrap();
    rustix::pty::unlockpt(&master).unwrap();
    let name = rustix::pty::ptsname(&master, Vec::new()).unwrap();
    let terminal = File::from(
        rustix::fs::open(
            name.as_c_str(),
            rustix::fs::OFlags::RDWR | rustix::fs::OFlags::NOCTTY,
            rustix::fs::Mode::empty(),
        )
        .unwrap(),
    );

    let status = run_job(&daemon, "terminal", "echo shown; test -t 1 && test -t 2")
        .stdout(terminal.try_clone().unwrap())
        .stderr(terminal.try_clone().unwrap())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(0));
    assert_eq!(log_of(&client, "terminal").await.total_bytes, 0);

    let mut shown = [0_u8; 5];
    File::from(master).read_exact(&mut shown).unwrap();
    assert_eq!(&shown, b"shown");
}

async fn append(
    client: &TestClient,
    offset: u64,
    bytes: &[u8],
) -> Result<JobLogAppendResult, CallError> {
    client
        .call::<JobsLogAppend>(JobLogAppendParams {
            app: None,
            job_id: "appended".to_owned(),
            offset,
            data_base64: BASE64.encode(bytes),
        })
        .await
}

fn refusal(result: Result<JobLogAppendResult, CallError>) -> (ErrorCode, Option<String>, String) {
    match result {
        Err(CallError::Server(error)) => (error.code, error.reason, error.message),
        other => panic!("the append was not refused: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn appended_output_reaches_a_live_reader_once_and_stops_with_the_job() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let cwd = daemon.sandbox().home().display().to_string();
    client
        .call::<JobsSubmit>(submit("appended", &cwd, vec![]))
        .await
        .unwrap();
    let (code, reason, _) = refusal(append(&client, 0, b"early").await);
    assert_eq!(code, ErrorCode::Conflict);
    assert_eq!(reason.as_deref(), Some("job_not_running"));
    client
        .call::<JobsStarted>(JobStartedParams {
            app: None,
            job_id: "appended".to_owned(),
            pid: owner().pid,
            started_at: owner().started_at,
        })
        .await
        .unwrap();
    let mut live = client
        .subscribe::<JobsLogTopic>(JobLogParams {
            app: None,
            job_id: "appended".to_owned(),
            offset: 0,
        })
        .await
        .unwrap();

    assert_eq!(append(&client, 0, b"one ").await.unwrap().total_bytes, 4);
    assert_eq!(append(&client, 0, b"one ").await.unwrap().total_bytes, 4);
    let (_, reason, _) = refusal(append(&client, 9, b"gap").await);
    assert_eq!(reason.as_deref(), Some("log_gap"));
    let (code, _, message) = refusal(append(&client, 4, &vec![b'x'; 262_145]).await);
    assert_eq!(code, ErrorCode::LimitExceeded);
    assert!(
        message.ends_with("job_log_append_bytes=262144, asked for 262145"),
        "{message}"
    );
    assert_eq!(append(&client, 4, b"two").await.unwrap().total_bytes, 7);
    client
        .call::<JobsFinished>(JobFinishedParams {
            app: None,
            job_id: "appended".to_owned(),
            outcome: JobOutcome::Exited { code: 0 },
        })
        .await
        .unwrap();
    let (_, reason, _) = refusal(append(&client, 7, b"after").await);
    assert_eq!(reason.as_deref(), Some("job_not_running"));

    let mut seen = Vec::new();
    loop {
        let (Step::Snapshot { data, .. } | Step::Event { data, .. }) = live.next().await else {
            panic!("the log ended without its last chunk");
        };
        let JobLogChunk {
            data_base64, eof, ..
        } = data;
        seen.extend(BASE64.decode(data_base64).unwrap());
        if eof {
            break;
        }
    }
    assert_eq!(seen, b"one two");
}
