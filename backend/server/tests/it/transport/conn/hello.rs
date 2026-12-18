use super::*;

#[tokio::test]
async fn hello_rejects_control_characters() {
    let server = Server::start().await;
    for (field, value) in [("name", "unsafe\nname"), ("id", "unsafe\u{7f}id")] {
        let mut raw = server.raw().await;
        let mut frame = serde_json::to_value(hello("identity")).unwrap();
        frame["client"][field] = json!(value);
        raw.send_text(&frame.to_string()).await;
        let (reason, message, code) = raw.bye().await;
        assert_eq!((reason, code), (ByeReason::HelloRequired, Some(4400)));
        assert!(message.contains(&format!("client.{field}")));
        assert!(message.contains("control"));
    }
    assert!(server.clients.attached(None).is_empty());
}

#[tokio::test]
async fn a_ui_hello_without_an_app_is_refused() {
    let server = Server::start().await;
    for kind in ["desktop", "web", "mobile"] {
        let mut raw = server.raw().await;
        let mut frame = serde_json::to_value(hello(&format!("no-app-{kind}"))).unwrap();
        frame["client"]["kind"] = json!(kind);
        frame["client"].as_object_mut().unwrap().remove("app");
        raw.send_text(&frame.to_string()).await;
        let (reason, message, _) = raw.bye().await;
        assert_eq!(
            (reason, message),
            (
                ByeReason::HelloRequired,
                format!("app is required for {kind} clients")
            )
        );
    }
    assert!(server.clients.attached(None).is_empty());
    for kind in ["cli", "bridge"] {
        let mut raw = server.raw().await;
        let mut frame = serde_json::to_value(hello(&format!("no-app-{kind}"))).unwrap();
        frame["client"]["kind"] = json!(kind);
        frame["client"].as_object_mut().unwrap().remove("app");
        raw.send_text(&frame.to_string()).await;
        assert!(matches!(raw.frame().await, ServerFrame::Welcome(_)));
    }
    let mut raw = server.raw().await;
    let mut frame = serde_json::to_value(hello("bad-app")).unwrap();
    frame["client"]["app"] = json!("Mini Bot");
    raw.send_text(&frame.to_string()).await;
    let (reason, message, _) = raw.bye().await;
    assert_eq!(reason, ByeReason::InvalidFrame);
    assert!(message.contains("an id starts with a-z"), "{message}");
}

#[tokio::test]
async fn a_hello_app_reaches_the_client_info() {
    let server = Server::start().await;
    let mut raw = server.raw().await;
    let mut frame = serde_json::to_value(hello("phone")).unwrap();
    frame["client"]["kind"] = json!("mobile");
    frame["client"]["app"] = json!("minibot");
    raw.send_text(&frame.to_string()).await;
    assert!(matches!(raw.frame().await, ServerFrame::Welcome(_)));
    let attached = server.clients.attached(None);
    assert_eq!(attached.len(), 1);
    assert_eq!(attached[0].app, Some(AppId::new("minibot")));
}

#[tokio::test]
async fn welcome_lists_sorted_methods_topics_and_capabilities() {
    let server = Server::start().await;
    let check = SchemaCheck::default();
    let client = server.client("welcome", &check).await;
    let welcome = client.welcome();
    assert_eq!(welcome.boot_id, super::super::BOOT);
    assert_eq!(
        welcome.methods,
        [
            "auth.devices.list",
            "auth.devices.revoke",
            "auth.devices.update",
            "auth.pairing.create",
            "auth.ticket",
            "test.echo",
            "test.effect",
            "test.gate",
            "test.large",
            "test.record",
            "test.slow"
        ]
    );
    assert_eq!(
        welcome.topics,
        ["test.delta", "test.flood", "test.stream", "test.value"]
    );
    assert_eq!(welcome.capabilities, ["test.capability"]);
    check.assert_clean();
}

#[tokio::test]
async fn a_frame_before_hello_is_refused() {
    let server = Server::start().await;
    let mut raw = server.raw().await;
    raw.send(&req(1, "test.echo", json!({ "word": "x" }), None))
        .await;
    let (reason, _, code) = raw.bye().await;
    assert_eq!((reason, code), (ByeReason::HelloRequired, Some(4400)));
}

#[tokio::test]
async fn another_generation_gets_protocol_mismatch() {
    let server = Server::start().await;
    let mut raw = server.raw().await;
    raw.send_text(r#"{"t":"hello","protocol":2,"who":{"renamed":"field"}}"#)
        .await;
    let (reason, message, code) = raw.bye().await;
    assert_eq!((reason, code), (ByeReason::ProtocolMismatch, Some(4426)));
    assert!(
        message.contains(&format!(
            "protocol {}",
            minicode_protocol::PROTOCOL_GENERATION
        )),
        "{message}"
    );
}

#[tokio::test]
async fn a_second_hello_and_an_undecodable_frame_close_the_connection() {
    let server = Server::start().await;
    let mut raw = server.raw().await;
    raw.hello("twice").await;
    raw.send(&hello("twice")).await;
    let (reason, _, code) = raw.bye().await;
    assert_eq!((reason, code), (ByeReason::DuplicateHello, Some(4400)));

    let mut raw = server.raw().await;
    raw.hello("garbled").await;
    raw.send_text(r#"{"t":"req","id":"not a number"}"#).await;
    let (reason, _, code) = raw.bye().await;
    assert_eq!((reason, code), (ByeReason::InvalidFrame, Some(4400)));
}

#[tokio::test]
async fn a_second_connection_under_one_client_id_is_refused() {
    let server = Server::start().await;
    let check = SchemaCheck::default();
    let _first = server.client("same", &check).await;
    use minicode_protocol::auth::{AuthTicket, AuthTicketParams};
    let ticket = _first
        .call::<AuthTicket>(AuthTicketParams::default())
        .await
        .unwrap();
    let refused = server.webview("same", &ticket.ticket, &check).await;
    let Err(ConnectError::Refused { reason, .. }) = refused else {
        panic!("expected a refusal, got {:?}", refused.map(|_| ()));
    };
    assert_eq!(reason, ByeReason::DuplicateClient);
    check.assert_clean();
}

#[tokio::test]
async fn no_hello_within_ten_seconds_is_refused() {
    let server = Server::start().await;
    let start = tokio::time::Instant::now();
    let mut raw = server.raw().await;
    tokio::time::pause();
    let Ok(Some(Ok(Message::Text(text)))) =
        tokio::time::timeout(Duration::from_secs(60), raw.ws.next()).await
    else {
        panic!("expected bye");
    };
    assert!(
        start.elapsed() >= Duration::from_secs(10),
        "{:?}",
        start.elapsed()
    );
    let frame: Value = serde_json::from_str(text.as_str()).unwrap();
    crate::support::schema::assert_frame(&frame);
    let ServerFrame::Bye {
        reason, message, ..
    } = serde_json::from_value(frame).unwrap()
    else {
        panic!("expected bye, got {text}");
    };
    assert_eq!(reason, ByeReason::HelloTimeout);
    assert!(message.contains("hello_timeout=10 s"), "{message}");
    let Read::Closed(code) = raw.read().await else {
        panic!("expected the close after bye");
    };
    assert_eq!(code, Some(4408));
}

#[tokio::test]
async fn hello_dial_is_optional_and_logged_only_when_opened() {
    let captured = crate::support::logs::Captured::install();
    let server = Server::start().await;
    for (id, dial) in [
        ("dial", Some(json!({"attempt": 2, "waitedMs": 3456}))),
        ("no-dial", None),
        (
            "future-dial",
            Some(json!({"attempt": 1, "waitedMs": 5, "extra": true})),
        ),
    ] {
        let mut raw = server.raw().await;
        let mut frame = serde_json::to_value(hello(id)).unwrap();
        if let Some(dial) = &dial {
            frame["dial"] = dial.clone();
        }
        raw.send_text(&frame.to_string()).await;
        let ServerFrame::Welcome(welcome) = raw.frame().await else {
            panic!("a valid optional dial must open");
        };
        let connection_id = welcome.connection_id.unwrap();
        let opened = captured
            .wait_for("connection.opened", |record| {
                record["connection_id"] == connection_id
            })
            .await;
        if let Some(dial) = dial {
            assert_eq!(opened["dial_attempt"], dial["attempt"]);
            assert_eq!(opened["dial_waited_ms"], dial["waitedMs"]);
        } else {
            assert!(opened.get("dial_attempt").is_none());
            assert!(opened.get("dial_waited_ms").is_none());
        }
        raw.ws.close(None).await.unwrap();
        let ended = ended(&captured, &connection_id).await;
        assert!(ended.get("dial_attempt").is_none());
        assert!(ended.get("dial_waited_ms").is_none());
    }
}

#[tokio::test]
async fn hello_dial_rejects_negative_and_non_integer_values_as_invalid_frames() {
    let server = Server::start().await;
    for dial in [
        json!({"attempt": 1, "waitedMs": -1}),
        json!({"attempt": -1, "waitedMs": 5}),
        json!({"attempt": 1, "waitedMs": 0.5}),
        json!({"attempt": 1.5, "waitedMs": 5}),
    ] {
        let mut raw = server.raw().await;
        let mut frame = serde_json::to_value(hello("bad-dial")).unwrap();
        frame["dial"] = dial;
        raw.send_text(&frame.to_string()).await;
        let (reason, _, code) = raw.bye().await;
        assert_eq!((reason, code), (ByeReason::InvalidFrame, Some(4400)));
    }
    assert!(server.clients.attached(None).is_empty());
}
