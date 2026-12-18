use futures::StreamExt;
use minicode_protocol::ClientFrame;
use serde_json::json;
use tokio_tungstenite::tungstenite::Message;

use super::{Raw, Server, hello, req, sub};
use crate::support::logs::Captured;
use crate::support::test_module::WAIT;

async fn received_message_and_bytes(raw: &mut Raw) -> (Message, u64) {
    loop {
        let message = tokio::time::timeout(WAIT, raw.ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let bytes = match &message {
            Message::Text(text) => text.len(),
            Message::Binary(bytes) => bytes.len(),
            _ => continue,
        };
        return (message, bytes as u64);
    }
}

async fn send_counting_bytes(raw: &mut Raw, frame: &ClientFrame) -> u64 {
    let text = serde_json::to_string(frame).unwrap();
    raw.send_text(&text).await;
    text.len() as u64
}

#[tokio::test]
async fn connection_ended_counts_every_frame_and_written_byte_both_ways_after_compression() {
    let captured = Captured::install();
    let server = Server::start().await;
    for deflate in [false, true] {
        let client_id = format!("traffic-{deflate}");
        let mut raw = server.raw().await;
        let ClientFrame::Hello(mut hello) = hello(&client_id) else {
            unreachable!();
        };
        if deflate {
            hello.features.push("deflate-v1".to_owned());
        }
        raw.send(&ClientFrame::Hello(hello)).await;
        let (_, mut bytes_out) = received_message_and_bytes(&mut raw).await;
        let mut bytes_in =
            send_counting_bytes(&mut raw, &sub(1, "test.value", json!({}), None)).await;
        bytes_in += send_counting_bytes(
            &mut raw,
            &req(2, "test.large", json!({"bytes": 4096}), None),
        )
        .await;
        let mut compressed = false;
        for _ in 0..2 {
            let (message, bytes) = received_message_and_bytes(&mut raw).await;
            compressed |= matches!(message, Message::Binary(_));
            bytes_out += bytes;
        }
        assert_eq!(compressed, deflate);
        raw.ws.close(None).await.unwrap();
        let record = captured
            .wait_for("connection.ended", |record| {
                record["client_id"] == client_id
            })
            .await;
        assert_eq!(
            (
                record["frames_in"].as_u64(),
                record["bytes_in"].as_u64(),
                record["frames_out"].as_u64(),
                record["bytes_out"].as_u64(),
            ),
            (Some(3), Some(bytes_in), Some(3), Some(bytes_out)),
            "{record}"
        );
    }
}
