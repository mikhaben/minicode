mod api;
mod flow;
mod golden;
mod input;
mod stream;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use minicode_client::RawRequest;
use minicode_client::Step;
use minicode_kernel::CommandId;
use minicode_protocol::terminals::{
    TerminalExit, TerminalSnapshot, TerminalTopic, TerminalTopicParams,
};
use minicode_testkit::shell::{LOG_ENV, PS_TABLE_ENV};
use serde_json::{Value, json};

use crate::support::FAKE;
use crate::support::daemon::{DAEMON_WAIT, DaemonOptions, TestClient, TestSubscription};
use crate::support::sandbox::Sandbox;
use crate::support::schema::{SchemaRef, assert_payload};

pub const FEATURES: &[&str] = &["binary", "terminal-v1"];

const POLL: Duration = Duration::from_millis(20);

pub struct Shell {
    dir: tempfile::TempDir,
    pub sandbox: Arc<Sandbox>,
}

impl Shell {
    pub fn new() -> Shell {
        let sandbox = Arc::new(Sandbox::new());
        let dir = tempfile::Builder::new()
            .prefix("mcterm")
            .tempdir_in(sandbox.root())
            .expect("create the fake shell's folder");
        for name in ["fake-shell", "ps"] {
            std::os::unix::fs::symlink(FAKE, dir.path().join(name)).expect("link the fake");
        }
        Shell { dir, sandbox }
    }

    pub fn start(&self, options: DaemonOptions) -> crate::support::daemon::Daemon {
        let mut daemon =
            crate::support::daemon::Daemon::in_sandbox(options, Arc::clone(&self.sandbox));
        daemon.launch();
        daemon
    }

    pub fn path(&self) -> PathBuf {
        self.dir.path().join("fake-shell")
    }

    pub fn options(&self) -> DaemonOptions {
        let text = |path: PathBuf| path.display().to_string();
        DaemonOptions {
            env: vec![
                ("MINICODE_TERMINAL_SHELL".into(), text(self.path())),
                (LOG_ENV.into(), text(self.dir.path().join("shell.log"))),
                (
                    "MINICODE_PS_BINARY".into(),
                    text(self.dir.path().join("ps")),
                ),
                (PS_TABLE_ENV.into(), text(self.dir.path().join("ps-table"))),
            ],
        }
    }

    pub fn lines(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("shell.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    pub async fn logged(&self, prefix: &str, count: usize) -> Vec<String> {
        let deadline = Instant::now() + DAEMON_WAIT;
        loop {
            let found: Vec<String> = self
                .lines()
                .into_iter()
                .filter(|line| line.starts_with(prefix))
                .collect();
            if found.len() >= count {
                return found;
            }
            assert!(
                Instant::now() < deadline,
                "the shell logged {} of {count} `{prefix}` lines: {:?}",
                found.len(),
                self.lines()
            );
            tokio::time::sleep(POLL).await;
        }
    }

    pub async fn pids(&self, count: usize) -> Vec<u32> {
        self.logged("started ", count)
            .await
            .iter()
            .map(|line| line.split_whitespace().nth(1).unwrap().parse().unwrap())
            .collect()
    }
}

pub fn create_request(command_id: &str, cwd: &Path) -> RawRequest {
    RawRequest {
        method: "terminals.create".to_owned(),
        params: json!({ "cwd": cwd.display().to_string(), "cols": 80, "rows": 24 }),
        command_id: Some(CommandId(command_id.to_owned())),
        env: None,
    }
}

pub async fn create(client: &TestClient, command_id: &str, cwd: &Path) -> String {
    let created = client
        .request(create_request(command_id, cwd))
        .await
        .expect("create a terminal");
    assert_payload(SchemaRef::MethodResult("terminals.create"), &created);
    terminal_id(&created)
}

pub fn terminal_id(created: &Value) -> String {
    created["terminalId"].as_str().unwrap().to_owned()
}

pub fn watching(terminal_id: &str) -> TerminalTopicParams {
    static STREAMS: AtomicU64 = AtomicU64::new(0);
    let stream = STREAMS.fetch_add(1, Ordering::Relaxed) + 1;
    TerminalTopicParams {
        app: None,
        terminal_id: terminal_id.to_owned(),
        input_stream: Some(format!("stream-{stream}")),
    }
}

pub async fn attach(
    client: &TestClient,
    terminal_id: &str,
    cursor: Option<String>,
) -> (TerminalSnapshot, String, TestSubscription<TerminalTopic>) {
    let mut subscription = client
        .subscribe_from::<TerminalTopic>(watching(terminal_id), cursor)
        .await
        .unwrap();
    match subscription.next().await {
        Step::Snapshot { data, cursor } => (data, cursor, subscription),
        other => panic!("expected the terminal's snapshot, got {other:?}"),
    }
}

pub async fn replay(subscription: &mut TestSubscription<TerminalTopic>, count: u64) -> Vec<u8> {
    let mut replayed = Vec::new();
    while (replayed.len() as u64) < count {
        match subscription.next().await {
            Step::Replay { bytes } => replayed.extend_from_slice(&bytes),
            other => panic!("expected replay, got {other:?}"),
        }
    }
    assert_eq!(replayed.len() as u64, count);
    replayed
}

pub async fn next_unanswered(
    subscription: &mut TestSubscription<TerminalTopic>,
) -> Step<TerminalTopic> {
    loop {
        match subscription.next().await {
            Step::Event { data, .. }
                if data.input_ack.is_some()
                    && data.input_refused.is_none()
                    && data.exit.is_none() => {}
            step => return step,
        }
    }
}

pub async fn output(
    subscription: &mut TestSubscription<TerminalTopic>,
    from: u64,
    tail: &[u8],
) -> Vec<u8> {
    let mut read = Vec::new();
    while !read.ends_with(tail) {
        match next_unanswered(subscription).await {
            Step::Bytes { offset, bytes } => {
                assert_eq!(
                    offset,
                    from + read.len() as u64,
                    "output skipped or repeated"
                );
                read.extend_from_slice(&bytes);
            }
            other => panic!(
                "expected output ending {:?}, got {other:?} after {:?}",
                String::from_utf8_lossy(tail),
                String::from_utf8_lossy(&read)
            ),
        }
    }
    read
}

pub async fn answered_output(
    subscription: &mut TestSubscription<TerminalTopic>,
    seq: u64,
    from: u64,
    tail: &[u8],
) -> Vec<u8> {
    let mut read = Vec::new();
    let mut answered = false;
    while !answered || !read.ends_with(tail) {
        match subscription.next().await {
            Step::Bytes { offset, bytes } => {
                assert_eq!(
                    offset,
                    from + read.len() as u64,
                    "output skipped or repeated"
                );
                read.extend_from_slice(&bytes);
            }
            Step::Event { data, .. } if data.input_ack.is_some() => {
                assert_eq!(data.input_refused, None);
                answered = data.input_ack.is_some_and(|ack| ack.applied >= seq);
            }
            other => panic!("expected unit {seq}'s answer and output, got {other:?}"),
        }
    }
    read
}

pub async fn exit_event(subscription: &mut TestSubscription<TerminalTopic>) -> TerminalExit {
    match next_unanswered(subscription).await {
        Step::Event { data, .. } => data.exit.expect("an exit event"),
        other => panic!("expected the exit, got {other:?}"),
    }
}

pub fn boot(cursor: &str) -> &str {
    cursor.rsplit_once('.').unwrap().0
}
