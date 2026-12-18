use std::time::Instant;

use futures::{SinkExt, StreamExt};
use minicode_client::Step;
use minicode_kernel::error::BackendError;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::binary::{self, BinaryFrame, MAX_TERMINAL_INPUT_BYTES};
use minicode_protocol::terminals::{
    TerminalEvent, TerminalInputAck, TerminalInputState, TerminalSnapshot, TerminalTopic,
};
use minicode_protocol::{
    AppId, ClientFrame, ClientKind, EndReason, Hello, HelloClient, PROTOCOL_GENERATION,
    ServerFrame, Welcome,
};
use rustix::process::{Pid, Signal, kill_process};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

use super::{FEATURES, Shell, attach, create};
use crate::support::daemon::{DAEMON_WAIT, Daemon, TestSubscription};
use crate::support::schema::assert_frame;
use crate::transport::{Raw, sub};

const MIB: usize = 1024 * 1024;

#[allow(
    clippy::large_enum_variant,
    reason = "a test reader's frames are read one at a time"
)]
enum Read {
    Frame(ServerFrame),
    Output { bytes: Vec<u8> },
}

async fn read(raw: &mut Raw) -> Read {
    loop {
        let message = tokio::time::timeout(DAEMON_WAIT, raw.ws.next())
            .await
            .expect("the daemon went quiet")
            .expect("the connection stays open")
            .unwrap();
        match message {
            Message::Text(text) => {
                let value: Value = serde_json::from_str(text.as_str()).unwrap();
                assert_frame(&value);
                return Read::Frame(serde_json::from_value(value).unwrap());
            }
            Message::Binary(frame) => match binary::decode(&frame).unwrap() {
                BinaryFrame::TerminalOutput { bytes, .. } => {
                    return Read::Output {
                        bytes: bytes.to_vec(),
                    };
                }
                BinaryFrame::TerminalReplay { .. } => {}
                other => panic!("unexpected binary frame {other:?}"),
            },
            _ => {}
        }
    }
}

async fn frame(raw: &mut Raw) -> ServerFrame {
    loop {
        if let Read::Frame(frame) = read(raw).await {
            return frame;
        }
    }
}

async fn refusal(raw: &mut Raw) -> BackendError {
    match frame(raw).await {
        ServerFrame::Evt { id: 1, data, .. } => {
            assert!(data.get("inputAck").is_none(), "{data}");
            serde_json::from_value(data["inputRefused"].clone()).unwrap()
        }
        other => panic!("expected an inputRefused event, got {other:?}"),
    }
}

async fn raw_client(daemon: &Daemon, id: &str) -> (Raw, Welcome) {
    let stream = tokio::net::UnixStream::connect(daemon.endpoint().socket)
        .await
        .unwrap();
    let mut raw = Raw::over(Box::new(stream)).await;
    raw.send(&ClientFrame::Hello(Hello {
        protocol: PROTOCOL_GENERATION,
        client: HelloClient {
            id: id.to_owned(),
            kind: ClientKind::Desktop,
            name: "raw".to_owned(),
            app: Some(AppId::MINICODE),
            device: None,
            version: None,
            stamp: None,
        },
        features: FEATURES
            .iter()
            .map(|feature| (*feature).to_owned())
            .collect(),
        grant: None,
        dial: None,
    }))
    .await;
    match frame(&mut raw).await {
        ServerFrame::Welcome(welcome) => (raw, welcome),
        other => panic!("expected welcome, got {other:?}"),
    }
}

async fn watch_with_stream(raw: &mut Raw, terminal: &str, stream: &str) -> TerminalSnapshot {
    watch(
        raw,
        json!({ "terminalId": terminal, "inputStream": stream }),
    )
    .await
}

async fn watch(raw: &mut Raw, params: Value) -> TerminalSnapshot {
    raw.send(&sub(1, "terminal", params, None)).await;
    match frame(raw).await {
        ServerFrame::Snap { id: 1, data, .. } => serde_json::from_value(data).unwrap(),
        other => panic!("expected the terminal's snapshot, got {other:?}"),
    }
}

async fn send_unit(raw: &mut Raw, seq: u64, bytes: &[u8]) {
    let frame = binary::encode(&BinaryFrame::TerminalInput { sub: 1, seq, bytes });
    raw.ws.send(Message::binary(frame)).await.unwrap();
}

#[derive(Default)]
struct Seen {
    events: Vec<TerminalEvent>,
    output: Vec<u8>,
}

impl Seen {
    async fn read(&mut self, raw: &mut Raw, events: usize, tail: &[u8]) {
        while self.events.len() < events || !self.output.ends_with(tail) {
            match read(raw).await {
                Read::Frame(ServerFrame::Evt { id: 1, data, .. }) => {
                    self.events.push(serde_json::from_value(data).unwrap());
                }
                Read::Frame(other) => panic!("expected an event, got {other:?}"),
                Read::Output { bytes, .. } => self.output.extend_from_slice(&bytes),
            }
        }
    }

    fn answer(&self, index: usize) -> (TerminalInputAck, Option<(ErrorCode, Option<&str>)>) {
        let event = &self.events[index];
        let refused = event
            .input_refused
            .as_ref()
            .map(|error| (error.code, error.reason.as_deref()));
        (event.input_ack.expect("an inputAck"), refused)
    }
}

fn ack(seq: u64, applied: u64) -> TerminalInputAck {
    TerminalInputAck { seq, applied }
}

#[tokio::test(flavor = "multi_thread")]
async fn input_reaches_the_shell_once_across_a_reconnect() {
    let shell = Shell::new();
    let daemon = shell.start(shell.options());
    let control = daemon.connect_with(FEATURES, None).await;
    let terminal = create(&control, "terminal-1", daemon.sandbox().home()).await;
    shell.logged("started ", 1).await;

    let (mut first, _) = raw_client(&daemon, "raw-first").await;
    let snapshot = watch_with_stream(&mut first, &terminal, "stream-1").await;
    assert_eq!(
        snapshot.input,
        Some(TerminalInputState {
            applied: 0,
            started: true
        })
    );
    let mut seen = Seen::default();
    send_unit(&mut first, 1, b"echo a\n").await;
    seen.read(&mut first, 1, b"a\n").await;
    assert_eq!(seen.answer(0), (ack(1, 1), None));
    send_unit(&mut first, 2, b"echo b\n").await;
    let mut lost = Seen::default();
    lost.read(&mut first, 0, b"b\n").await;
    drop(first);

    let (mut second, _) = raw_client(&daemon, "raw-second").await;
    let snapshot = watch_with_stream(&mut second, &terminal, "stream-1").await;
    assert_eq!(
        snapshot.input,
        Some(TerminalInputState {
            applied: 2,
            started: false
        })
    );
    let resent = unit(&mut second, 2, b"echo b\n", b"").await;
    assert_eq!(resent.answer(0), (ack(2, 2), None));
    let early = unit(&mut second, 4, b"echo d\n", b"").await;
    assert_eq!(
        early.answer(0),
        (ack(4, 2), Some((ErrorCode::Conflict, Some("input_gap"))))
    );
    let counted = unit(&mut second, 3, b"count\n", b"\n").await;
    assert_eq!(counted.answer(0), (ack(3, 3), None));
    assert_eq!(String::from_utf8_lossy(&counted.output), "count 14\n");
    let fourth = unit(&mut second, 4, b"echo d\n", b"\n").await;
    assert_eq!(fourth.answer(0), (ack(4, 4), None));
    assert_eq!(String::from_utf8_lossy(&fourth.output), "d\n");
    let last = unit(&mut second, 5, b"count\n", b"\n").await;
    assert_eq!(last.answer(0), (ack(5, 5), None));
    assert_eq!(String::from_utf8_lossy(&last.output), "count 27\n");
}

async fn unit(raw: &mut Raw, seq: u64, bytes: &[u8], tail: &[u8]) -> Seen {
    send_unit(raw, seq, bytes).await;
    let mut seen = Seen::default();
    seen.read(raw, 1, tail).await;
    seen
}

#[tokio::test(flavor = "multi_thread")]
async fn after_the_exit_input_is_refused_and_the_snapshot_says_what_applied() {
    let shell = Shell::new();
    let daemon = shell.start(shell.options());
    let control = daemon.connect_with(FEATURES, None).await;
    let terminal = create(&control, "terminal-1", daemon.sandbox().home()).await;
    shell.logged("started ", 1).await;

    let (mut raw, _) = raw_client(&daemon, "raw-terminal").await;
    watch_with_stream(&mut raw, &terminal, "stream-1").await;
    let mut seen = Seen::default();
    send_unit(&mut raw, 1, b"exit 3\n").await;
    seen.read(&mut raw, 2, b"").await;
    let (answers, exits): (Vec<_>, Vec<_>) = seen
        .events
        .iter()
        .partition(|event| event.input_ack.is_some());
    assert_eq!(answers[0].input_ack, Some(ack(1, 1)));
    assert_eq!(exits[0].exit.and_then(|exit| exit.code), Some(3));

    let mut late = Seen::default();
    send_unit(&mut raw, 2, b"echo late\n").await;
    late.read(&mut raw, 1, b"").await;
    assert_eq!(
        late.answer(0),
        (ack(2, 1), Some((ErrorCode::NotFound, None)))
    );
    drop(raw);

    let (mut again, _) = raw_client(&daemon, "raw-again").await;
    let snapshot = watch_with_stream(&mut again, &terminal, "stream-1").await;
    assert_eq!(snapshot.exit.and_then(|exit| exit.code), Some(3));
    assert_eq!(
        snapshot.input,
        Some(TerminalInputState {
            applied: 1,
            started: false
        })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_burst_resent_after_the_exit_is_answered_not_found_throughout() {
    let shell = Shell::new();
    let daemon = shell.start(shell.options());
    let control = daemon.connect_with(FEATURES, None).await;
    let terminal = create(&control, "terminal-1", daemon.sandbox().home()).await;
    shell.logged("started ", 1).await;

    let (mut raw, _) = raw_client(&daemon, "raw-terminal").await;
    watch_with_stream(&mut raw, &terminal, "stream-1").await;
    let mut seen = Seen::default();
    send_unit(&mut raw, 1, b"exit 3\n").await;
    seen.read(&mut raw, 2, b"").await;
    drop(raw);

    let (mut again, _) = raw_client(&daemon, "raw-again").await;
    let snapshot = watch_with_stream(&mut again, &terminal, "stream-1").await;
    assert_eq!(snapshot.exit.and_then(|exit| exit.code), Some(3));
    for (seq, bytes) in [(2, b"echo b\n"), (3, b"echo c\n"), (4, b"echo d\n")] {
        send_unit(&mut again, seq, bytes).await;
    }
    let mut answers = Seen::default();
    while answers
        .events
        .last()
        .is_none_or(|event| event.input_ack.is_none_or(|ack| ack.seq < 4))
    {
        answers
            .read(&mut again, answers.events.len() + 1, b"")
            .await;
    }
    for index in 0..answers.events.len() {
        let (ack, refused) = answers.answer(index);
        assert_eq!(
            (ack.applied, refused),
            (1, Some((ErrorCode::NotFound, None))),
            "unit {}",
            ack.seq
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn after_a_daemon_restart_a_stale_stream_reaches_no_shell() {
    let shell = Shell::new();
    let mut daemon = shell.start(shell.options());
    let control = daemon.connect_with(FEATURES, None).await;
    let terminal = create(&control, "terminal-1", daemon.sandbox().home()).await;
    shell.logged("started ", 1).await;
    let (mut raw, _) = raw_client(&daemon, "raw-terminal").await;
    watch_with_stream(&mut raw, &terminal, "stream-1").await;
    let mut seen = Seen::default();
    send_unit(&mut raw, 1, b"echo a\n").await;
    seen.read(&mut raw, 1, b"a\n").await;
    drop(raw);
    drop(control);

    daemon.stop();
    daemon.restart();
    let (mut raw, _) = raw_client(&daemon, "raw-terminal").await;
    raw.send(&sub(
        1,
        "terminal",
        json!({ "terminalId": terminal, "inputStream": "stream-1" }),
        None,
    ))
    .await;
    match frame(&mut raw).await {
        ServerFrame::End {
            id: 1,
            reason: EndReason::NotFound,
            ..
        } => {}
        other => panic!("expected the old terminal to be gone, got {other:?}"),
    }

    let control = daemon.connect_with(FEATURES, None).await;
    let fresh = create(&control, "terminal-2", daemon.sandbox().home()).await;
    assert_ne!(fresh, terminal);
    let snapshot = watch_with_stream(&mut raw, &fresh, "stream-1").await;
    assert_eq!(
        snapshot.input,
        Some(TerminalInputState {
            applied: 0,
            started: true
        })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_subscription_without_a_stream_watches_and_sends_nothing() {
    let shell = Shell::new();
    let daemon = shell.start(shell.options());
    let control = daemon.connect_with(FEATURES, None).await;
    let terminal = create(&control, "terminal-1", daemon.sandbox().home()).await;
    shell.logged("started ", 1).await;

    let (mut raw, _) = raw_client(&daemon, "raw-terminal").await;
    let snapshot = watch(&mut raw, json!({ "terminalId": terminal })).await;
    assert_eq!(snapshot.input, None);
    send_unit(&mut raw, 1, b"echo typed\n").await;
    let refused = refusal(&mut raw).await;
    assert_eq!(
        (refused.code, refused.reason.as_deref()),
        (ErrorCode::BadRequest, Some("input_stream_required"))
    );
    let reply = binary::encode(&BinaryFrame::TerminalReply {
        sub: 1,
        bytes: b"\x1b[1;1R",
    });
    raw.ws.send(Message::binary(reply)).await.unwrap();
    let refused = refusal(&mut raw).await;
    assert_eq!(refused.reason.as_deref(), Some("input_stream_required"));

    let (mut typist, _) = raw_client(&daemon, "raw-typist").await;
    watch_with_stream(&mut typist, &terminal, "stream-1").await;
    let counted = unit(&mut typist, 1, b"count\n", b"\n").await;
    assert_eq!(String::from_utf8_lossy(&counted.output), "count 0\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_oversized_frame_and_input_after_the_exit_are_reported_and_the_subscription_goes_on() {
    let shell = Shell::new();
    let daemon = shell.start(shell.options());
    let control = daemon.connect_with(FEATURES, None).await;
    let terminal = create(&control, "terminal-1", daemon.sandbox().home()).await;
    shell.logged("started ", 1).await;

    let (mut raw, _) = raw_client(&daemon, "raw-terminal").await;
    watch_with_stream(&mut raw, &terminal, "stream-1").await;

    send_unit(&mut raw, 1, &vec![b'p'; MAX_TERMINAL_INPUT_BYTES + 1]).await;
    let refused = refusal(&mut raw).await;
    assert_eq!(refused.code, ErrorCode::LimitExceeded);
    let limit = refused.limit.unwrap();
    assert_eq!(
        (limit.name.as_str(), limit.max, limit.actual),
        ("terminal_write_bytes", 4_194_304, 4_194_305)
    );

    let answered = unit(&mut raw, 1, b"echo ok\n", b"\n").await;
    assert_eq!(answered.answer(0), (ack(1, 1), None));
    assert_eq!(answered.output, b"ok\n");

    let mut exited = Seen::default();
    send_unit(&mut raw, 2, b"exit 3\n").await;
    exited.read(&mut raw, 2, b"").await;
    assert!(
        exited
            .events
            .iter()
            .any(|event| event.exit.and_then(|exit| exit.code) == Some(3)),
        "no exit among {:?}",
        exited.events
    );
    for _ in 0..2 {
        let late = unit(&mut raw, 3, b"echo late\n", b"").await;
        assert_eq!(
            late.answer(0),
            (ack(3, 2), Some((ErrorCode::NotFound, None)))
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paste_past_the_pending_input_is_refused_whole() {
    let shell = Shell::new();
    let daemon = shell.start(shell.options());
    let client = daemon.connect_admin(FEATURES, None).await;
    let terminal = create(&client, "terminal-1", daemon.sandbox().home()).await;
    let (_, _, mut subscription) = attach(&client, &terminal, None).await;
    let pid = shell.pids(1).await[0];

    subscription.input(b"hold\n", false).await.unwrap();
    shell.logged("holding", 1).await;
    subscription
        .input(&vec![b'p'; 4 * MIB], false)
        .await
        .unwrap();
    shell.logged("held ", 1).await;
    subscription
        .input(&vec![b'q'; 2 * MIB], false)
        .await
        .unwrap();
    let refusing = Instant::now();
    let (answer, refused) = loop {
        let Some(step) = subscription.next_or_quiet().await else {
            panic!(
                "refusal phase: no step within {DAEMON_WAIT:?} ({:?} after the refused frame); \
                 shell log:\n{}",
                refusing.elapsed(),
                shell.lines().join("\n")
            );
        };
        match step {
            Step::Event { data, .. } if applied(&data) => {}
            Step::Event { data, .. } => break (data.input_ack, data.input_refused.unwrap()),
            other => panic!("expected the refusal, got {other:?}"),
        }
    };
    assert_eq!(answer, Some(ack(3, 2)));
    let refusal_took = refusing.elapsed();
    assert_eq!(refused.code, ErrorCode::LimitExceeded);
    let limit = refused.limit.unwrap();
    assert_eq!(limit.name, "terminal_input_pending_bytes");
    assert_eq!(limit.max, 4_194_304);
    assert!(limit.actual > limit.max, "{limit:?}");
    assert!(refused.message.ends_with(&format!(
        "terminal_input_pending_bytes=4194304, asked for {}",
        limit.actual
    )));

    kill_process(
        Pid::from_raw(pid.try_into().unwrap()).unwrap(),
        Signal::USR1,
    )
    .unwrap();
    shell.logged("resumed", 1).await;
    let resumed = Instant::now();
    subscription.unit(b"\ncount\n", 3).await.unwrap();
    let counted = count_output(&mut subscription, &shell, resumed).await;
    assert_eq!(
        String::from_utf8(counted).unwrap(),
        format!("count {}\n", 5 + 4 * MIB + 1)
    );
    println!(
        "refusal phase {refusal_took:?}, count phase {:?}; shell log:\n{}",
        resumed.elapsed(),
        shell.lines().join("\n")
    );
}

async fn count_output(
    subscription: &mut TestSubscription<TerminalTopic>,
    shell: &Shell,
    resumed: Instant,
) -> Vec<u8> {
    let mut read = Vec::new();
    while !read.ends_with(b"\n") {
        let Some(step) = subscription.next_or_quiet().await else {
            panic!(
                "count phase: no step within {DAEMON_WAIT:?} ({:?} after `resumed`, {} bytes \
                 read); shell log:\n{}",
                resumed.elapsed(),
                read.len(),
                shell.lines().join("\n")
            );
        };
        match step {
            Step::Bytes { offset, bytes } => {
                assert_eq!(offset, read.len() as u64, "output skipped or repeated");
                read.extend_from_slice(&bytes);
            }
            Step::Event { data, .. } if applied(&data) => {}
            other => panic!(
                "expected output ending \"\\n\", got {other:?} after {:?}",
                String::from_utf8_lossy(&read)
            ),
        }
    }
    read
}

fn applied(event: &TerminalEvent) -> bool {
    event.input_ack.is_some() && event.input_refused.is_none() && event.exit.is_none()
}
