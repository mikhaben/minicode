use super::{Server, req, sub};
use futures::SinkExt;
use minicode_protocol::binary::{self, BinaryFrame};
use minicode_protocol::{EndReason, ServerFrame};
use serde_json::json;
use tokio_tungstenite::tungstenite::Message;

#[tokio::test]
async fn rh_malformed_replacement_retires_the_slot_without_harming_siblings() {
    let server = Server::start().await;
    let mut raw = server.raw().await;
    raw.hello("replacement").await;
    raw.send(&sub(
        7,
        "test.stream",
        json!({ "ignoreFeatures": true }),
        None,
    ))
    .await;
    assert!(matches!(raw.frame().await, ServerFrame::Snap { id: 7, .. }));
    raw.send(&sub(8, "test.value", json!({}), None)).await;
    assert!(matches!(raw.frame().await, ServerFrame::Snap { id: 8, .. }));
    raw.send_text(r#"{"t":"sub","id":7,"topic":42}"#).await;
    assert!(matches!(
        raw.frame().await,
        ServerFrame::End {
            id: 7,
            reason: EndReason::Failed,
            ..
        }
    ));
    server.module.logged("stream:dropped").await;
    let input = binary::encode(&BinaryFrame::TerminalInput {
        sub: 7,
        seq: 1,
        bytes: b"retired",
    });
    raw.ws.send(Message::binary(input)).await.unwrap();
    raw.send(&req(9, "test.echo", json!({ "word": "alive" }), None))
        .await;
    assert_eq!(raw.res(9).await.0.unwrap(), json!({ "word": "alive" }));
    assert!(
        !server
            .module
            .log()
            .iter()
            .any(|entry| entry == "input:retired")
    );
    server.module.publish(json!({ "n": 1 }), "c1");
    assert!(matches!(raw.frame().await, ServerFrame::Evt { id: 8, .. }));
}
