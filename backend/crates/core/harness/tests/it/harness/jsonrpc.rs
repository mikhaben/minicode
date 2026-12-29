use std::time::Duration;

use futures::FutureExt;
use minicode_harness::shared::jsonrpc::{
    Incoming, RpcClient, RpcError, RpcId, RpcOptions, with_timeout,
};
use minicode_harness::shared::line_client::{RPC_WRITE_QUEUE, RPC_WRITE_TIMEOUT};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines};
use tokio::sync::mpsc;

const PATIENCE: Duration = Duration::from_secs(5);

struct Peer {
    lines: Lines<BufReader<DuplexStream>>,
    stdout: DuplexStream,
}

impl Peer {
    async fn read(&mut self) -> Value {
        let line = tokio::time::timeout(PATIENCE, self.lines.next_line())
            .await
            .expect("the client wrote nothing")
            .expect("read")
            .expect("stdin closed");
        serde_json::from_str(&line).expect("the client wrote JSON")
    }

    async fn send(&mut self, message: Value) {
        let mut line = message.to_string();
        line.push('\n');
        self.stdout.write_all(line.as_bytes()).await.expect("write");
    }
}

fn start(header: bool, incoming_capacity: usize) -> (RpcClient, mpsc::Receiver<Incoming>, Peer) {
    let (client_stdin, child_stdin) = tokio::io::duplex(64 * 1024);
    let (child_stdout, client_stdout) = tokio::io::duplex(64 * 1024);
    let (client, incoming) = RpcClient::start(
        client_stdin,
        client_stdout,
        RpcOptions {
            header,
            label: "test",
            incoming_capacity,
        },
    );
    let peer = Peer {
        lines: BufReader::new(child_stdin).lines(),
        stdout: child_stdout,
    };
    (client, incoming, peer)
}

async fn answer_in_time(
    call: minicode_harness::shared::jsonrpc::PendingCall,
) -> Result<Value, RpcError> {
    tokio::time::timeout(PATIENCE, call)
        .await
        .expect("the call was never resolved")
}

#[tokio::test]
async fn re_encoded_ids_resolve_their_call() {
    for echoed in [json!(5), json!("5"), json!(5.0)] {
        let (client, _incoming, mut peer) = start(true, 16);
        let mut calls = Vec::new();
        for n in 1..=5 {
            calls.push(client.call(&format!("m{n}"), json!({})).expect("call"));
        }
        for _ in 1..=5 {
            peer.read().await;
        }
        peer.send(json!({"jsonrpc": "2.0", "id": echoed, "result": {"n": 5}}))
            .await;
        let fifth = calls.pop().expect("call 5");
        assert_eq!(
            answer_in_time(fifth).await.expect("ok"),
            json!({"n": 5}),
            "{echoed}"
        );
    }
}

#[tokio::test]
async fn a_call_after_eof_fails_at_once_and_writes_nothing() {
    let (client, mut incoming, mut peer) = start(true, 16);
    drop(peer.stdout);
    assert!(matches!(
        tokio::time::timeout(PATIENCE, incoming.recv()).await,
        Ok(Some(Incoming::Closed { .. }))
    ));
    let result = client.call("session/prompt", json!({}));
    assert!(matches!(result, Err(RpcError::Closed { ref method }) if method == "session/prompt"));
    drop(client);
    assert_eq!(
        tokio::time::timeout(PATIENCE, peer.lines.next_line())
            .await
            .expect("stdin closes once the client is gone")
            .expect("read"),
        None
    );
}

#[tokio::test]
async fn a_call_is_on_the_wire_before_a_later_notification() {
    let (client, _incoming, mut peer) = start(true, 16);
    let call = client.call("a", json!({})).expect("call");
    client.notify("b", None).expect("notify");
    assert_eq!(peer.read().await["method"], "a");
    assert_eq!(peer.read().await["method"], "b");
    drop(call);
}

#[tokio::test]
async fn a_slow_consumer_holds_back_the_reader_until_it_drains() {
    let (client, mut incoming, mut peer) = start(true, 4);
    let mut call = client.call("x", json!({})).expect("call");
    peer.read().await;
    for n in 0..10 {
        peer.send(json!({"jsonrpc": "2.0", "method": "note", "params": {"n": n}}))
            .await;
    }
    peer.send(json!({"jsonrpc": "2.0", "id": 1, "result": "done"}))
        .await;
    tokio::time::timeout(PATIENCE, async {
        while incoming.len() < 4 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the reader never filled the incoming channel");
    assert!(
        (&mut call).now_or_never().is_none(),
        "the response arrived while notifications ahead of it were unread"
    );
    for n in 0..10 {
        let note = tokio::time::timeout(PATIENCE, incoming.recv())
            .await
            .expect("a notification")
            .expect("open");
        assert_eq!(
            note,
            Incoming::Notification {
                method: "note".into(),
                params: json!({"n": n})
            }
        );
    }
    assert_eq!(answer_in_time(call).await.expect("ok"), json!("done"));
}

#[tokio::test]
async fn a_late_response_for_a_dropped_call_is_ignored() {
    let (client, mut incoming, mut peer) = start(true, 16);
    let call = client.call("slow", json!({})).expect("call");
    peer.read().await;
    assert!(matches!(
        with_timeout(call, "slow", Duration::from_millis(20)).await,
        Err(RpcError::Timeout { ref method, limit_ms: 20 }) if method == "slow"
    ));
    peer.send(json!({"jsonrpc": "2.0", "id": 1, "result": "late"}))
        .await;
    let next = client.call("next", json!({})).expect("call");
    peer.read().await;
    peer.send(json!({"jsonrpc": "2.0", "id": 2, "result": "fresh"}))
        .await;
    assert_eq!(answer_in_time(next).await.expect("ok"), json!("fresh"));
    assert!(
        incoming.try_recv().is_err(),
        "the late response was forwarded"
    );
}

#[tokio::test]
async fn header_mode_decides_the_jsonrpc_member() {
    for header in [false, true] {
        let (client, _incoming, mut peer) = start(header, 16);
        let call = client.call("a", json!({"x": 1})).expect("call");
        client.notify("b", Some(json!({}))).expect("notify");
        client
            .respond(&RpcId::Str("r1".into()), json!({}))
            .expect("respond");
        client
            .respond_error(&RpcId::Num(9), -32601, "Method not found: z")
            .expect("respond_error");
        for _ in 0..4 {
            let frame = peer.read().await;
            assert_eq!(frame.get("jsonrpc").is_some(), header, "{frame}");
        }
        drop(call);
    }
}

#[tokio::test]
async fn a_full_write_queue_is_an_error_naming_the_limit() {
    let (client_stdin, _child_stdin) = tokio::io::duplex(16);
    let (_child_stdout, client_stdout) = tokio::io::duplex(1024);
    let (client, _incoming) = RpcClient::start(
        client_stdin,
        client_stdout,
        RpcOptions {
            header: true,
            label: "test",
            incoming_capacity: 16,
        },
    );
    for n in 0..RPC_WRITE_QUEUE {
        client
            .notify("fill", Some(json!({"n": n})))
            .unwrap_or_else(|e| panic!("write {n} was refused: {e}"));
    }
    let error = client.notify("one too many", None).expect_err("queue full");
    assert!(matches!(error, RpcError::QueueFull(_)));
    assert_eq!(error.to_string(), "rpc_write_queue=256, asked for 257");
}

#[tokio::test(start_paused = true)]
async fn a_stalled_write_fails_its_call_and_later_ones() {
    let (client_stdin, _child_stdin) = tokio::io::duplex(16);
    let (_child_stdout, client_stdout) = tokio::io::duplex(1024);
    let (client, _incoming) = RpcClient::start(
        client_stdin,
        client_stdout,
        RpcOptions {
            header: true,
            label: "test",
            incoming_capacity: 16,
        },
    );
    let call = client
        .call("stuck", json!({"pad": "x".repeat(64)}))
        .expect("call");
    let queued = client.call("queued", json!({})).expect("call");
    let limit_ms = RPC_WRITE_TIMEOUT.as_millis() as u64;
    assert!(matches!(call.await, Err(RpcError::WriteStalled { limit_ms: l }) if l == limit_ms));
    assert!(matches!(queued.await, Err(RpcError::WriteStalled { .. })));
    assert!(matches!(
        client.call("later", json!({})),
        Err(RpcError::WriteStalled { .. })
    ));
    assert!(client.is_closed());
}

#[tokio::test(start_paused = true)]
async fn a_response_writer_failure_reaches_the_driver_and_already_written_calls() {
    let (client, mut incoming, mut peer) = start(true, 16);
    let waiting = client.call("turn/start", json!({})).expect("call");
    peer.read().await;
    client
        .respond(&RpcId::Num(77), json!({"answer":"x".repeat(128 * 1024)}))
        .expect("enqueue");
    let failure = client.failure().await;
    assert_eq!(
        failure,
        minicode_harness::shared::line_client::CallError::Stalled
    );
    assert!(matches!(
        incoming.recv().await,
        Some(Incoming::Failed {
            error: RpcError::WriteStalled { .. }
        })
    ));
    assert!(matches!(waiting.await, Err(RpcError::WriteStalled { .. })));
    assert!(matches!(
        client.respond(&RpcId::Num(77), json!({})),
        Err(RpcError::WriteStalled { .. })
    ));
}

#[tokio::test]
async fn an_oversized_frame_fails_pending_work_with_a_named_limit_before_eof() {
    use minicode_harness::shared::jsonl::HARNESS_LINE_BYTES;
    let (client, mut incoming, mut peer) = start(true, 16);
    let waiting = client.call("turn/start", json!({})).expect("call");
    peer.read().await;
    let writer = tokio::spawn(async move {
        let bytes = vec![b'x'; HARNESS_LINE_BYTES + 1];
        peer.stdout.write_all(&bytes).await.expect("oversized line");
        peer.stdout.write_all(b"\n").await.expect("newline");
        peer
    });
    let failed = incoming.recv().await.expect("failure before EOF");
    assert!(
        matches!(failed, Incoming::Failed { error:RpcError::LimitExceeded(limit) } if limit.name == "harness_line_bytes" && limit.limit == HARNESS_LINE_BYTES as u64 && limit.actual == HARNESS_LINE_BYTES as u64 + 1)
    );
    assert!(matches!(waiting.await, Err(RpcError::LimitExceeded(_))));
    let _open_peer = writer.await.expect("stdout stays open");
}

#[tokio::test]
async fn eof_fails_pending_calls_and_closes_last() {
    let (client, mut incoming, mut peer) = start(true, 16);
    let call = client.call("never", json!({})).expect("call");
    peer.read().await;
    peer.send(json!({"jsonrpc": "2.0", "id": "srv-1", "method": "ask", "params": {}}))
        .await;
    drop(peer.stdout);
    assert!(matches!(
        answer_in_time(call).await,
        Err(RpcError::Closed { ref method }) if method == "never"
    ));
    assert_eq!(
        incoming.recv().await,
        Some(Incoming::Request {
            id: RpcId::Str("srv-1".into()),
            method: "ask".into(),
            params: json!({})
        })
    );
    assert!(matches!(
        incoming.recv().await,
        Some(Incoming::Closed { .. })
    ));
    assert!(client.is_closed());
}

#[tokio::test]
async fn an_error_response_keeps_code_message_and_data() {
    let (client, _incoming, mut peer) = start(false, 16);
    let call = client.call("turn/start", json!({})).expect("call");
    peer.read().await;
    peer.stdout
        .write_all(b"warning: not json\n")
        .await
        .expect("write");
    peer.send(
        json!({"id": 1, "error": {"code": -32600, "message": "busy", "data": {"why": "turn"}}}),
    )
    .await;
    match answer_in_time(call).await {
        Err(RpcError::Remote {
            method,
            code,
            message,
            data,
        }) => {
            assert_eq!(method, "turn/start");
            assert_eq!(code, Some(-32600));
            assert_eq!(message, "busy");
            assert_eq!(data.as_deref(), Some(&json!({"why": "turn"})));
        }
        other => panic!("expected a remote error, got {other:?}"),
    }
}
