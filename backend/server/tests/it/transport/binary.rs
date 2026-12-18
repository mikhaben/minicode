use bytes::Bytes;
use futures::{SinkExt, StreamExt};
use minicode_client::{RawStep, RawSubscribe};
use minicode_protocol::binary::{self, BinaryFrame, InputKind, MAX_TERMINAL_INPUT_BYTES};
use minicode_protocol::{
    AppId, ClientFrame, ClientKind, EndReason, Hello, HelloClient, PROTOCOL_GENERATION, ServerFrame,
};
use minicode_runtime::TopicStep;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

use super::{BOOT, Server, sub};
use crate::client::{SchemaCheck, next};

fn stream(params: Value) -> RawSubscribe {
    RawSubscribe {
        topic: "test.stream".to_owned(),
        params,
        cursor: None,
        env: None,
    }
}

#[tokio::test]
async fn output_and_input_reach_their_subscription() {
    let server = Server::start().await;
    let check = SchemaCheck::default();
    let client = server
        .connect("terminal", vec!["binary".to_owned()], &check)
        .await
        .unwrap();
    let mut terminal = client.subscribe_raw(stream(json!({}))).await.unwrap();
    assert_eq!(
        next(&mut terminal).await,
        Some(RawStep::Snapshot {
            data: json!({ "received": null }),
            cursor: format!("{BOOT}.0"),
        })
    );

    terminal
        .input(Bytes::from_static(b"hi"), InputKind::Unit(1))
        .await
        .unwrap();
    server.module.logged("input:hi").await;
    assert_eq!(
        next(&mut terminal).await,
        Some(RawStep::Bytes {
            offset: 0,
            bytes: Bytes::from_static(b"hi")
        })
    );
    terminal
        .input(Bytes::from_static(b"r"), InputKind::Reply)
        .await
        .unwrap();
    server.module.logged("reply:r").await;
    assert_eq!(
        next(&mut terminal).await,
        Some(RawStep::Bytes {
            offset: 2,
            bytes: Bytes::from_static(b"r")
        })
    );

    let output: Vec<u8> = (0..100 * 1024).map(|n| (n % 251) as u8).collect();
    server.module.emit(TopicStep::Bytes {
        offset: 3,
        bytes: Bytes::from(output.clone()),
    });
    let mut received = Vec::new();
    let mut offsets = Vec::new();
    while received.len() < output.len() {
        let Some(RawStep::Bytes { offset, bytes }) = next(&mut terminal).await else {
            panic!("expected bytes");
        };
        assert!(bytes.len() <= binary::MAX_TERMINAL_CHUNK_BYTES);
        offsets.push(offset);
        received.extend_from_slice(&bytes);
    }
    assert_eq!(received, output);
    assert_eq!(offsets, [3, 3 + 64 * 1024]);
    check.assert_clean();
}

#[tokio::test]
async fn a_client_without_binary_gets_no_bytes() {
    let server = Server::start().await;
    let check = SchemaCheck::default();
    let client = server.client("text-only", &check).await;

    let mut refused = client.subscribe_raw(stream(json!({}))).await.unwrap();
    assert!(matches!(
        next(&mut refused).await,
        Some(RawStep::End {
            reason: EndReason::Failed,
            resume_cursor: None,
            error: Some(error),
        }) if error.code == minicode_protocol::ErrorCode::Unsupported
            && error.reason.as_deref() == Some("binary_required")
    ));

    let mut careless = client
        .subscribe_raw(stream(json!({ "ignoreFeatures": true })))
        .await
        .unwrap();
    assert!(matches!(
        next(&mut careless).await,
        Some(RawStep::Snapshot { .. })
    ));
    server.module.emit(TopicStep::Bytes {
        offset: 0,
        bytes: Bytes::from_static(b"x"),
    });
    assert_eq!(
        next(&mut careless).await,
        Some(RawStep::End {
            reason: EndReason::Failed,
            resume_cursor: None,
            error: None,
        })
    );
    check.assert_clean();
}

#[tokio::test]
async fn input_over_terminal_write_bytes_ends_the_subscription() {
    let server = Server::start().await;
    let mut raw = server.raw().await;
    raw.send(&ClientFrame::Hello(Hello {
        protocol: PROTOCOL_GENERATION,
        client: HelloClient {
            id: "big-paste".to_owned(),
            kind: ClientKind::Desktop,
            name: "raw".to_owned(),
            app: Some(AppId::MINICODE),
            device: None,
            version: None,
            stamp: None,
        },
        features: vec!["binary".to_owned()],
        grant: None,
        dial: None,
    }))
    .await;
    assert!(matches!(raw.frame().await, ServerFrame::Welcome(_)));
    raw.send(&sub(1, "test.stream", json!({}), None)).await;
    assert!(matches!(raw.frame().await, ServerFrame::Snap { id: 1, .. }));

    let paste = vec![b'p'; MAX_TERMINAL_INPUT_BYTES + 1];
    let frame = binary::encode(&BinaryFrame::TerminalInput {
        sub: 1,
        seq: 1,
        bytes: &paste,
    });
    raw.ws.send(Message::binary(frame)).await.unwrap();
    let ServerFrame::End { id, reason, .. } = raw.frame().await else {
        panic!("expected the end");
    };
    assert_eq!((id, reason), (1, EndReason::LimitExceeded));

    raw.send(&super::req(
        2,
        "test.echo",
        json!({ "word": "alive" }),
        None,
    ))
    .await;
    assert_eq!(raw.res(2).await.0.unwrap(), json!({ "word": "alive" }));
    assert!(
        !server
            .module
            .log()
            .iter()
            .any(|entry| entry.starts_with("input:"))
    );
}

#[allow(
    clippy::large_enum_variant,
    reason = "a test reader's frames are read one at a time"
)]
enum Frame {
    Text(ServerFrame),
    Output { offset: u64, len: u64 },
    Replay,
}

async fn frame(raw: &mut crate::transport::Raw) -> Frame {
    loop {
        let message = tokio::time::timeout(crate::support::test_module::WAIT, raw.ws.next())
            .await
            .expect("the server went quiet")
            .expect("the connection stays open")
            .unwrap();
        match message {
            Message::Text(text) => {
                let value: Value = serde_json::from_str(text.as_str()).unwrap();
                crate::support::schema::assert_frame(&value);
                return Frame::Text(serde_json::from_value(value).unwrap());
            }
            Message::Binary(bytes) => {
                return match binary::decode(&bytes).unwrap() {
                    BinaryFrame::TerminalOutput { offset, bytes, .. } => Frame::Output {
                        offset,
                        len: bytes.len() as u64,
                    },
                    BinaryFrame::TerminalReplay { .. } => Frame::Replay,
                    other => panic!("unexpected {other:?}"),
                };
            }
            _ => {}
        }
    }
}

async fn refusal_cursor(raw: &mut crate::transport::Raw) -> String {
    match frame(raw).await {
        Frame::Text(ServerFrame::Evt {
            id: 1,
            data,
            cursor,
            ..
        }) => {
            assert!(data["refused"].is_string(), "{data}");
            cursor
        }
        _ => panic!("expected a refusal event"),
    }
}

async fn send_input(raw: &mut crate::transport::Raw, sub: u64, bytes: &[u8]) {
    let frame = binary::encode(&BinaryFrame::TerminalInput { sub, seq: 1, bytes });
    raw.ws.send(Message::binary(frame)).await.unwrap();
}

#[tokio::test]
async fn refusals_and_replay_keep_the_raw_cursor_and_an_overflow_resumes_after_the_last_output() {
    const MIB: usize = 1024 * 1024;
    let server = Server::start().await;
    let mut raw = server.raw().await;
    raw.send(&ClientFrame::Hello(Hello {
        protocol: PROTOCOL_GENERATION,
        client: HelloClient {
            id: "raw-cursor".to_owned(),
            kind: ClientKind::Desktop,
            name: "raw".to_owned(),
            app: Some(AppId::MINICODE),
            device: None,
            version: None,
            stamp: None,
        },
        features: vec!["binary".to_owned()],
        grant: None,
        dial: None,
    }))
    .await;
    assert!(matches!(raw.frame().await, ServerFrame::Welcome(_)));
    raw.send(&sub(
        1,
        "test.stream",
        json!({ "reportRefusals": true, "refusalBytes": 17 * MIB }),
        None,
    ))
    .await;
    let ServerFrame::Snap { id: 1, cursor, .. } = raw.frame().await else {
        panic!("expected the snapshot");
    };
    assert_eq!(cursor, format!("{BOOT}.0"));

    server.module.emit(TopicStep::Bytes {
        offset: 0,
        bytes: Bytes::from_static(b"abc"),
    });
    assert!(matches!(
        frame(&mut raw).await,
        Frame::Output { offset: 0, len: 3 }
    ));
    send_input(&mut raw, 1, b"!one").await;
    assert_eq!(refusal_cursor(&mut raw).await, format!("{BOOT}.3"));
    server.module.emit(TopicStep::Replay {
        bytes: Bytes::from_static(b"zz"),
    });
    assert!(matches!(frame(&mut raw).await, Frame::Replay));
    send_input(&mut raw, 1, b"!two").await;
    assert_eq!(refusal_cursor(&mut raw).await, format!("{BOOT}.3"));

    server.module.emit(TopicStep::Bytes {
        offset: 3,
        bytes: Bytes::from_static(b"def"),
    });
    assert!(matches!(
        frame(&mut raw).await,
        Frame::Output { offset: 3, len: 3 }
    ));

    server.module.emit(TopicStep::Bytes {
        offset: 6,
        bytes: Bytes::from(vec![b'x'; MIB]),
    });
    server.module.logged("stream:next:6").await;
    send_input(&mut raw, 1, b"!overflow").await;
    server.module.logged("stream:dropped").await;
    let mut next = 6;
    let resume = loop {
        match frame(&mut raw).await {
            Frame::Output { offset, len } => {
                assert_eq!(offset, next, "output skipped or repeated");
                next += len;
            }
            Frame::Text(ServerFrame::End {
                id: 1,
                reason,
                resume_cursor,
                ..
            }) => {
                assert_eq!(reason, EndReason::Overflow);
                break resume_cursor;
            }
            _ => panic!("unexpected frame"),
        }
    };
    assert_eq!(resume, Some(format!("{BOOT}.{next}")));

    raw.send(&sub(2, "test.stream", json!({}), None)).await;
    assert!(matches!(raw.frame().await, ServerFrame::Snap { id: 2, .. }));
    send_input(&mut raw, 2, b"!three").await;
    let Frame::Text(ServerFrame::End { id: 2, reason, .. }) = frame(&mut raw).await else {
        panic!("expected the end");
    };
    assert_eq!(reason, EndReason::Failed);
}
