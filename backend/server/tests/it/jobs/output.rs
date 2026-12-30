use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures::{SinkExt, StreamExt};
use minicode_client::{CallError, Step};
use minicode_kernel::error::ErrorCode;
use minicode_protocol::Method;
use minicode_protocol::jobs::{
    JobFinishedParams, JobLogAppendParams, JobLogAppendResult, JobLogChunk, JobLogParams,
    JobLogReadParams, JobLogReadResult, JobOutcome, JobStartedParams, JobsFinished, JobsList,
    JobsListParams, JobsLogAppend, JobsLogRead, JobsLogTopic, JobsStarted, JobsSubmit,
};
use rustix::process::{Pid, Signal, kill_process};
use rustix::pty::OpenptFlags;
use tokio::sync::Notify;
use tokio_tungstenite::tungstenite::Message;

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

async fn job_id_of(client: &TestClient, label: &str) -> String {
    let listed = client
        .call::<JobsList>(JobsListParams {
            include_ended: Some(true),
            ..JobsListParams::default()
        })
        .await
        .unwrap();
    listed
        .jobs
        .iter()
        .find(|job| job.title == label)
        .unwrap_or_else(|| panic!("no job {label}: {:?}", listed.jobs))
        .id
        .clone()
}

async fn log_of(client: &TestClient, label: &str) -> JobLogReadResult {
    let job_id = job_id_of(client, label).await;
    client
        .call::<JobsLogRead>(JobLogReadParams {
            app: None,
            job_id,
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
async fn a_redirected_file_reaches_the_command_itself_and_is_not_recorded() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let path = daemon.sandbox().root().join("redirected.log");
    let file = File::create(&path).unwrap();

    let script = "echo to-out; echo to-err >&2; \
                  printf tail | /bin/dd bs=1 seek=4 conv=notrunc 2>/dev/null";
    let status = run_job(&daemon, "redirected", script)
        .stdout(file.try_clone().unwrap())
        .stderr(file)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(0), "the command could not seek");
    assert_eq!(fs::read(&path).unwrap(), b"to-out\nto-err\n\0\0\0\0tail");
    assert_eq!(log_of(&client, "redirected").await.total_bytes, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_piped_stream_is_recorded_when_the_other_is_a_socket() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let (mut caller, socket) = UnixStream::pair().unwrap();

    let out = run_job(&daemon, "mixed", "echo to-socket; echo to-pipe >&2")
        .stdout(OwnedFd::from(socket))
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(out.stderr, b"to-pipe\n");
    let mut seen = String::new();
    caller.read_to_string(&mut seen).unwrap();
    assert_eq!(seen, "to-socket\n");

    let log = log_of(&client, "mixed").await;
    assert_eq!(log.total_bytes, 8);
    assert_eq!(log.text.trim_end(), "to-pipe");
}

#[tokio::test(flavor = "multi_thread")]
async fn streams_sharing_one_pipe_keep_their_order_for_the_caller_and_in_the_log() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let (mut caller, shared) = std::io::pipe().unwrap();

    let script = "i=0; while [ $i -lt 3000 ]; do echo out-$i; echo err-$i >&2; i=$((i+1)); done";
    let mut child = run_job(&daemon, "shared", script)
        .stdout(shared.try_clone().unwrap())
        .stderr(shared)
        .spawn()
        .unwrap();
    let (seen, status) = tokio::task::spawn_blocking(move || {
        let mut seen = String::new();
        caller.read_to_string(&mut seen).unwrap();
        (seen, child.wait().unwrap())
    })
    .await
    .unwrap();
    assert_eq!(status.code(), Some(0));

    let expected: String = (0..3000).map(|i| format!("out-{i}\nerr-{i}\n")).collect();
    assert!(
        seen == expected,
        "the caller's output differs from what the command wrote"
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
    for size in [262_145, 262_147, 262_148] {
        let (code, _, message) = refusal(append(&client, 4, &vec![b'x'; size]).await);
        assert_eq!(code, ErrorCode::LimitExceeded);
        assert!(
            message.ends_with(&format!("job_log_append_bytes=262144, asked for {size}")),
            "{message}"
        );
    }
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

fn signal_daemon(daemon: &Daemon, signal: Signal) {
    let pid = Pid::from_raw(i32::try_from(daemon.pid()).unwrap()).unwrap();
    kill_process(pid, signal).unwrap();
}

async fn open_gate(gate: PathBuf) {
    tokio::task::spawn_blocking(move || fs::write(gate, "go\n").unwrap())
        .await
        .unwrap();
}

async fn freeze_daemon_under(daemon: &Daemon, label: &str, script: &str) -> Child {
    let root = daemon.sandbox().root();
    let (ready, gate) = (root.join("ready"), root.join("gate"));
    make_fifo(&ready);
    make_fifo(&gate);
    let script = format!(
        "echo ready > '{}'; read line < '{}'; {script}",
        ready.display(),
        gate.display()
    );
    let child = run_job(daemon, label, &script)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    tokio::task::spawn_blocking(move || fs::read_to_string(ready).unwrap())
        .await
        .unwrap();
    signal_daemon(daemon, Signal::STOP);
    open_gate(gate).await;
    child
}

fn assert_only_marked_bytes_are_missing(log: &[u8], written: &[u8]) -> usize {
    let log = std::str::from_utf8(log).unwrap();
    let mut pieces = log.split("\n[minicode: ");
    let first = pieces.next().unwrap().as_bytes();
    assert!(written.starts_with(first), "the log starts differently");
    let mut at = first.len();
    let mut missing = 0;
    for piece in pieces {
        let (marker, kept) = piece.split_once("]\n").unwrap();
        let count: usize = marker
            .strip_suffix(" bytes of output are missing here; the job log could not keep up")
            .unwrap_or_else(|| panic!("unexpected marker {marker:?}"))
            .parse()
            .unwrap();
        missing += count;
        at += count;
        assert!(
            written[at..].starts_with(kept.as_bytes()),
            "the log differs after {count} missing bytes"
        );
        at += kept.len();
    }
    assert_eq!(at, written.len(), "the log lost the newest output");
    missing
}

#[tokio::test(flavor = "multi_thread")]
async fn output_past_the_buffer_keeps_the_newest_bytes_and_says_how_many_are_missing() {
    const BUFFER_BYTES: usize = 8 * 1024 * 1024;
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let written: String = (0..810_000).map(|i| format!("line-{i:07}\n")).collect();
    let written = written.into_bytes();
    let source = daemon.sandbox().root().join("written.txt");
    fs::write(&source, &written).unwrap();
    let done = daemon.sandbox().root().join("done");
    make_fifo(&done);

    let script = format!(
        "/bin/cat '{}'; read line < '{}'",
        source.display(),
        done.display()
    );
    let mut child = freeze_daemon_under(&daemon, "overflow", &script).await;
    let mut stdout = child.stdout.take().unwrap();
    let mut seen = vec![0_u8; written.len()];
    let seen = tokio::task::spawn_blocking(move || {
        stdout.read_exact(&mut seen).unwrap();
        seen
    })
    .await
    .unwrap();
    assert!(seen == written, "the caller's output differs");
    signal_daemon(&daemon, Signal::CONT);

    let mut live = client
        .subscribe::<JobsLogTopic>(JobLogParams {
            app: None,
            job_id: job_id_of(&client, "overflow").await,
            offset: 0,
        })
        .await
        .unwrap();
    let mut log = Vec::new();
    while !log.ends_with(b"line-0809999\n") {
        let (Step::Snapshot { data, .. } | Step::Event { data, .. }) = live.next().await else {
            panic!("the log ended without its newest output");
        };
        log.extend(BASE64.decode(data.data_base64).unwrap());
    }
    let missing = assert_only_marked_bytes_are_missing(&log, &written);
    assert!(missing > 0, "the output never outgrew the buffer");
    assert!(written.len() - missing >= BUFFER_BYTES);

    open_gate(done).await;
    let status = tokio::task::spawn_blocking(move || child.wait().unwrap())
        .await
        .unwrap();
    assert_eq!(status.code(), Some(0));
}

#[tokio::test(flavor = "multi_thread")]
async fn output_the_daemon_never_took_is_reported_and_the_exit_code_still_stands() {
    let daemon = Daemon::start(DaemonOptions::default());
    let mut child = freeze_daemon_under(&daemon, "unsent", "echo end; exit 3").await;
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let (line, stderr) = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        stderr.read_line(&mut line).unwrap();
        (line, stderr)
    })
    .await
    .unwrap();
    assert!(
        line.starts_with("minicode: the job log is missing the end of this output"),
        "{line}"
    );
    signal_daemon(&daemon, Signal::CONT);

    let output = tokio::task::spawn_blocking(move || child.wait_with_output().unwrap())
        .await
        .unwrap();
    drop(stderr);
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(output.stdout, b"end\n");
}

#[derive(Default)]
struct HeldAnswer {
    stored: Notify,
    finishing: Notify,
    sender_gone: Notify,
}

fn asks_for<M: Method>(frame: &Message) -> bool {
    matches!(frame, Message::Text(text) if text.contains(&format!("\"{}\"", M::NAME)))
}

async fn hold_first_append_answer(
    cli: tokio::net::UnixStream,
    daemon: tokio::net::UnixStream,
    held: Arc<HeldAnswer>,
) {
    let mut cli = tokio_tungstenite::accept_async(cli).await.unwrap();
    let (mut daemon, _) = tokio_tungstenite::client_async("ws://localhost/ws", daemon)
        .await
        .unwrap();
    let mut answer = None;
    let mut is_sender = false;
    loop {
        tokio::select! {
            frame = cli.next() => {
                let Some(Ok(frame)) = frame else {
                    break;
                };
                if asks_for::<JobsFinished>(&frame) {
                    held.finishing.notify_one();
                    held.sender_gone.notified().await;
                }
                let first_append = !is_sender && asks_for::<JobsLogAppend>(&frame);
                if daemon.send(frame).await.is_err() {
                    break;
                }
                if first_append {
                    is_sender = true;
                    answer = Some(daemon.next().await.unwrap().unwrap());
                    held.stored.notify_one();
                }
            }
            frame = daemon.next(), if answer.is_none() => {
                let Some(Ok(frame)) = frame else {
                    break;
                };
                if cli.send(frame).await.is_err() {
                    break;
                }
            }
            () = held.finishing.notified(), if answer.is_some() => {
                if cli.send(answer.take().unwrap()).await.is_err() {
                    break;
                }
            }
        }
    }
    if is_sender {
        held.sender_gone.notify_one();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cli_that_gave_up_on_the_log_sends_nothing_more_before_the_job_ends() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let gate = daemon.sandbox().root().join("gate");
    make_fifo(&gate);
    let socket = daemon.endpoint().socket;
    let real_socket = socket.with_file_name("real.sock");
    fs::rename(&socket, &real_socket).unwrap();
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let held = Arc::new(HeldAnswer::default());
    let proxied = Arc::clone(&held);
    let proxy = tokio::spawn(async move {
        loop {
            let (cli, _) = listener.accept().await.unwrap();
            let daemon = tokio::net::UnixStream::connect(&real_socket).await.unwrap();
            tokio::spawn(hold_first_append_answer(cli, daemon, Arc::clone(&proxied)));
        }
    });

    let script = format!(
        "printf first; read line < '{}'; printf rest; exit 3",
        gate.display()
    );
    let child = run_job(&daemon, "gave-up", &script)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    held.stored.notified().await;
    let mut live = client
        .subscribe::<JobsLogTopic>(JobLogParams {
            app: None,
            job_id: job_id_of(&client, "gave-up").await,
            offset: 0,
        })
        .await
        .unwrap();
    open_gate(gate).await;
    let output = tokio::task::spawn_blocking(move || child.wait_with_output().unwrap())
        .await
        .unwrap();
    proxy.abort();
    assert_eq!(output.status.code(), Some(3));
    assert_eq!(output.stdout, b"firstrest");
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("the job log is missing the end of this output"),
        "{stderr}"
    );

    let mut seen = Vec::new();
    loop {
        let (Step::Snapshot { data, .. } | Step::Event { data, .. }) = live.next().await else {
            panic!("the log ended without its last chunk");
        };
        seen.extend(BASE64.decode(data.data_base64).unwrap());
        if data.eof {
            break;
        }
    }
    assert_eq!(seen, b"first", "the CLI kept sending after it gave up");
    assert_eq!(log_of(&client, "gave-up").await.total_bytes, 5);
}
