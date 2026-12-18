use bytes::Bytes;
use minicode_client::{Client, Endpoint, QUEUE_BYTES, RawStep, RawSubscribe};
use minicode_protocol::binary::{self, BinaryFrame, InputKind};
use minicode_protocol::{ClientFrame, EndReason};
use serde_json::json;

use super::server::{COUNTER, TestServer};
use super::{SchemaCheck, next, options};

fn counter() -> RawSubscribe {
    RawSubscribe {
        topic: COUNTER.to_owned(),
        params: json!({}),
        cursor: None,
        env: None,
    }
}

#[tokio::test]
async fn a_consumer_16_mib_behind_ends_overflow_with_its_last_cursor() {
    let server = TestServer::on_socket();
    let check = SchemaCheck::default();
    let client = Client::connect(Endpoint::Socket(server.socket().into()), options(&check))
        .await
        .unwrap();
    let mut subscription = client.subscribe_raw(counter()).await.unwrap();
    let sub = server.hub().subs()[0].0;

    let mib = 1024 * 1024;
    for _ in 0..(QUEUE_BYTES / mib + 2) {
        server.publish(mib);
    }
    server
        .until("the client's unsub", |hub| {
            hub.frames.contains(&ClientFrame::Unsub { id: sub })
        })
        .await;

    let mut queued = 0;
    let mut last = None;
    let end = loop {
        match next(&mut subscription).await {
            Some(RawStep::Snapshot { .. }) => {}
            Some(RawStep::Event { cursor, .. }) => {
                queued += 1;
                last = Some(cursor);
            }
            Some(step @ RawStep::End { .. }) => break step,
            other => panic!("unexpected step {other:?}"),
        }
    };
    assert_eq!(
        end,
        RawStep::End {
            reason: EndReason::Overflow,
            resume_cursor: last.clone(),
            error: None,
        }
    );
    assert!(
        (15..=16).contains(&queued),
        "{queued} items of 1 MiB queued under a 16 MiB budget"
    );
    assert_eq!(next(&mut subscription).await, None);
    check.assert_clean();
}

#[tokio::test]
async fn binary_output_and_input_address_the_subscription() {
    let server = TestServer::on_socket();
    let check = SchemaCheck::default();
    let mut opts = options(&check);
    opts.features = vec!["binary".to_owned()];
    let client = Client::connect(Endpoint::Socket(server.socket().into()), opts)
        .await
        .unwrap();
    let mut subscription = client.subscribe_raw(counter()).await.unwrap();
    let sub = server.hub().subs()[0].0;
    assert!(matches!(
        next(&mut subscription).await,
        Some(RawStep::Snapshot { .. })
    ));

    server.output(sub, 5, b"hi");
    assert_eq!(
        next(&mut subscription).await,
        Some(RawStep::Bytes {
            offset: 5,
            bytes: Bytes::from_static(b"hi"),
        })
    );

    subscription
        .input(Bytes::from_static(b"ls\r"), InputKind::Unit(3))
        .await
        .unwrap();
    subscription
        .input(Bytes::from_static(b"\x1b[0n"), InputKind::Reply)
        .await
        .unwrap();
    server
        .until("both input frames", |hub| hub.binary.len() == 2)
        .await;
    let frames = server.hub().binary.clone();
    assert_eq!(
        binary::decode(&frames[0]).unwrap(),
        BinaryFrame::TerminalInput {
            sub,
            seq: 3,
            bytes: b"ls\r"
        }
    );
    assert_eq!(
        binary::decode(&frames[1]).unwrap(),
        BinaryFrame::TerminalReply {
            sub,
            bytes: b"\x1b[0n"
        }
    );
    check.assert_clean();
}
