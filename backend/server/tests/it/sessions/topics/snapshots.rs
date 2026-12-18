use super::*;

#[tokio::test]
async fn model_changes_are_advertised_and_subscribable() {
    use minicode_protocol::sessions::ModelsChangedTopic;
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("model-changes", &check).await;
    let mut subscription = client
        .subscribe::<ModelsChangedTopic>(minicode_protocol::backend::NoParams {}, None)
        .await
        .unwrap();
    let step = step(&mut subscription).await;
    let Step::Snapshot { data, .. } = step else {
        panic!("model topic needs a snapshot");
    };
    assert!(data.harnesses.is_empty());
    assert_payload(
        SchemaRef::TopicSnapshot("models.changed"),
        &serde_json::to_value(data).unwrap(),
    );
    check.assert_clean();
}

#[tokio::test]
async fn deflate_session_snapshot_roundtrips() {
    use futures::StreamExt;
    use std::io::Read as _;
    use tokio_tungstenite::tungstenite::Message;

    async fn frame(raw: &mut Raw) -> (bool, usize, Value) {
        loop {
            match tokio::time::timeout(WAIT, raw.ws.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap()
            {
                Message::Text(text) => {
                    return (false, text.len(), serde_json::from_str(&text).unwrap());
                }
                Message::Binary(bytes) => {
                    assert_eq!(bytes[0], 0x03);
                    let declared = u32::from_be_bytes(bytes[1..5].try_into().unwrap()) as usize;
                    assert!(declared <= minicode_protocol::MAX_FRAME_BYTES);
                    let mut text = String::new();
                    flate2::read::DeflateDecoder::new(&bytes[5..])
                        .read_to_string(&mut text)
                        .unwrap();
                    assert_eq!(declared, text.len());
                    return (true, bytes.len(), serde_json::from_str(&text).unwrap());
                }
                other => assert!(matches!(other, Message::Ping(_) | Message::Pong(_))),
            }
        }
    }

    let host = Host::start().await;
    let fixture = include_str!("../../../captures/t3code/subagent/codex_transcript.ndjson");
    let value = host.fixture.session("s1", vec![assistant("a", fixture)]);
    host.publish(&value, None, fields()).await;
    let socket = tokio::net::UnixStream::connect(&host.socket).await.unwrap();
    let mut raw = Raw::over(Box::new(socket)).await;
    let minicode_protocol::ClientFrame::Hello(mut hello) = hello("deflate-session") else {
        unreachable!()
    };
    hello.features = vec!["deflate-v1".to_owned()];
    raw.send(&minicode_protocol::ClientFrame::Hello(hello))
        .await;
    let (_, _, welcome) = frame(&mut raw).await;
    assert_eq!(welcome["t"], "welcome");
    assert!(
        welcome["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("session-append-v1"))
    );
    raw.send(&sub(1, "session", json!({"sessionId":"s1"}), None))
        .await;
    let (compressed, envelope_bytes, snapshot) = frame(&mut raw).await;
    assert!(compressed);
    assert_eq!(snapshot["t"], "snap");
    assert_eq!(
        snapshot["data"],
        serde_json::to_value(SessionSync::Snapshot {
            value,
            window: None
        })
        .unwrap()
    );
    let json_bytes = serde_json::to_vec(&snapshot).unwrap().len();
    println!(
        "CH22 actual session snapshot: {json_bytes} JSON bytes, {envelope_bytes} envelope bytes, ratio {:.6}",
        envelope_bytes as f64 / json_bytes as f64
    );
}
