use futures::StreamExt;
use minicode_protocol::parts::Reassembler;
use minicode_protocol::{MAX_FRAME_BYTES, ServerFrame};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

use super::{Raw, Server, sub};
use crate::client::SchemaCheck;
use crate::support::schema::assert_frame;
use crate::support::test_module::{Size, TestLarge, WAIT};

const MIB: usize = 1024 * 1024;

async fn joined(raw: &mut Raw) -> (ServerFrame, usize) {
    let mut parts = Reassembler::new();
    let mut count = 0;
    loop {
        let Some(Ok(Message::Text(text))) = tokio::time::timeout(WAIT, raw.ws.next())
            .await
            .expect("the server went quiet")
        else {
            panic!("expected a text frame");
        };
        let value: Value = serde_json::from_str(text.as_str()).unwrap();
        assert_frame(&value);
        let ServerFrame::Part(part) = serde_json::from_value(value).unwrap() else {
            assert_eq!(count, 0, "a frame between parts");
            return (serde_json::from_str(text.as_str()).unwrap(), 0);
        };
        assert!(
            part.chunk.len() <= MAX_FRAME_BYTES,
            "{} bytes",
            part.chunk.len()
        );
        count += 1;
        if let Some(json) = parts.push(part).unwrap() {
            let value: Value = serde_json::from_str(&json).unwrap();
            assert_frame(&value);
            return (serde_json::from_value(value).unwrap(), count);
        }
    }
}

#[tokio::test]
async fn a_result_over_4_mib_arrives_as_parts() {
    let server = Server::start().await;
    let check = SchemaCheck::default();
    let client = server.client("large", &check).await;
    let text = client
        .call::<TestLarge>(Size { bytes: 5 * MIB })
        .await
        .unwrap();
    assert_eq!(text, "é🙂".repeat(5 * MIB / 6 + 1));
    assert_eq!(check.reassembled(), 1);
    check.assert_clean();
}

#[tokio::test]
async fn a_snapshot_over_4_mib_leaves_as_parts_before_its_event() {
    let server = Server::start().await;
    let mut raw = server.raw().await;
    raw.hello("large-snapshot").await;
    raw.send(&sub(
        1,
        "test.delta",
        json!({ "snapshotBytes": 17 * MIB, "events": [{ "n": 2 }] }),
        None,
    ))
    .await;

    let (snapshot, parts) = joined(&mut raw).await;
    let ServerFrame::Snap {
        id: 1,
        data,
        cursor,
        ..
    } = snapshot
    else {
        panic!("expected the snapshot");
    };
    assert!(parts >= 5, "{parts} parts");
    assert_eq!(cursor, "d1");
    assert_eq!(
        data["fill"].as_str().unwrap(),
        "é🙂".repeat((17 * MIB).div_ceil(6))
    );

    let (event, parts) = joined(&mut raw).await;
    assert_eq!(parts, 0);
    let ServerFrame::Evt {
        id: 1,
        data,
        cursor,
        ..
    } = event
    else {
        panic!("expected the event, got {event:?}");
    };
    assert_eq!((data, cursor.as_str()), (json!({ "n": 2 }), "d2"));
}
