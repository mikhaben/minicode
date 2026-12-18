use super::*;

#[tokio::test]
async fn every_connection_ending_has_one_terminal_record() {
    use tokio_tungstenite::tungstenite::protocol::CloseFrame;
    use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
    let captured = crate::support::logs::Captured::install();
    let mut server = Server::start().await;

    let mut raw = server.raw().await;
    let welcome = raw.hello("leaves").await;
    let id = welcome.connection_id.clone().unwrap();
    raw.ws
        .close(Some(CloseFrame {
            code: CloseCode::Away,
            reason: "".into(),
        }))
        .await
        .unwrap();
    let record = ended(&captured, &id).await;
    assert_eq!(
        (
            record["phase"].as_str(),
            record["end"].as_str(),
            record["initiator"].as_str(),
            record["close_code"].as_u64(),
            record["client_id"].as_str(),
        ),
        (
            Some("attached"),
            Some("peer_close"),
            Some("client"),
            Some(1001),
            Some("leaves")
        )
    );
    assert!(record["frames_in"].as_u64().unwrap() >= 1);
    let opened = captured
        .wait_for("connection.opened", |record| {
            record["connection_id"] == id.as_str()
        })
        .await;
    assert_eq!(opened["client_kind"], "desktop");
    assert_eq!(opened["via"], "socket");

    let mut raw = server.raw().await;
    let id = raw.hello("vanishes").await.connection_id.unwrap();
    drop(raw);
    let record = ended(&captured, &id).await;
    assert_eq!(record["phase"], "attached");
    assert_eq!(record["end"], "eof", "{record}");
    assert!(record["error_kind"].is_null(), "{record}");
    assert_eq!(record["initiator"], "client");

    let mut raw = server.raw().await;
    raw.ws.close(None).await.unwrap();
    let record = captured
        .wait_for("connection.ended", |record| {
            record["phase"] == "handshake" && record["end"] == "peer_close"
        })
        .await;
    assert!(record.get("client_id").is_none());

    let mut raw = server.raw().await;
    raw.ws
        .send(Message::Binary(vec![1, 2, 3].into()))
        .await
        .unwrap();
    assert_eq!(raw.bye().await.0, ByeReason::HelloRequired);
    let record = captured
        .wait_for("connection.ended", |record| {
            record["reason"] == "hello_required"
        })
        .await;
    assert_eq!(
        (
            record["phase"].as_str(),
            record["end"].as_str(),
            record["initiator"].as_str(),
            record["close_code"].as_u64(),
            record["bye_delivered"].as_bool(),
        ),
        (
            Some("handshake"),
            Some("bye"),
            Some("server"),
            Some(4400),
            Some(true)
        )
    );

    let mut raw = server.raw().await;
    let id = raw.hello("twice").await.connection_id.unwrap();
    raw.send(&hello("twice")).await;
    assert_eq!(raw.bye().await.0, ByeReason::DuplicateHello);
    let record = ended(&captured, &id).await;
    assert_eq!(
        (record["reason"].as_str(), record["close_code"].as_u64()),
        (Some("duplicate_hello"), Some(4400))
    );

    let mut raw = server.raw().await;
    let id = raw.hello("stays").await.connection_id.unwrap();
    server.shutdown.cancel();
    assert_eq!(raw.bye().await.0, ByeReason::Shutdown);
    server.served.take().unwrap().await.unwrap().unwrap();
    let record = ended(&captured, &id).await;
    assert_eq!(
        (record["reason"].as_str(), record["close_code"].as_u64()),
        (Some("shutdown"), Some(1001))
    );

    let ended = captured.of("connection.ended");
    let mut ids: Vec<&str> = ended
        .iter()
        .map(|record| record["connection_id"].as_str().unwrap())
        .collect();
    ids.sort_unstable();
    let count = ids.len();
    ids.dedup();
    assert_eq!(ids.len(), count, "{}", captured.text());
    assert_eq!(count, 6, "{}", captured.text());
}

#[tokio::test]
async fn hello_timeout_and_unresponsive_endings_are_recorded() {
    let captured = crate::support::logs::Captured::install();
    let server = Server::start().await;
    let mut detached = server.clients.on_detach();
    let mut silent = server.raw().await;
    let id = silent.hello("blackhole").await.connection_id.unwrap();
    let mut mute = server.raw().await;
    tokio::time::pause();
    let record = captured
        .wait_for("connection.ended", |record| {
            record["reason"] == "hello_timeout"
        })
        .await;
    assert_eq!(
        (record["phase"].as_str(), record["close_code"].as_u64()),
        (Some("handshake"), Some(4408))
    );
    assert_eq!(
        detached.recv().await.unwrap(),
        ClientId("blackhole".to_owned())
    );
    let record = ended(&captured, &id).await;
    assert_eq!(
        (record["reason"].as_str(), record["close_code"].as_u64()),
        (Some("unresponsive"), Some(4408))
    );
    assert!(record["silent_ms"].as_u64().unwrap() >= 30_000, "{record}");
    tokio::time::resume();
    drop((silent, mute.ws.close(None).await));
}

#[tokio::test]
async fn the_welcomes_connection_id_names_the_connections_records() {
    use minicode_protocol::auth::{AuthTicket, AuthTicketParams};
    let captured = crate::support::logs::Captured::install();
    let server = Server::start().await;
    let check = SchemaCheck::default();
    let admin = server.client("ids-admin", &check).await;
    let ticket = admin
        .call::<AuthTicket>(AuthTicketParams::default())
        .await
        .unwrap();
    let issued = captured
        .wait_for("auth.ticket.completed", |record| record["via"] == "socket")
        .await;
    assert_eq!(issued["outcome"], "issued");
    let webview = server
        .webview("ids-webview", &ticket.ticket, &check)
        .await
        .unwrap();
    let connection_id = webview.welcome().connection_id.clone().unwrap();
    let opened = captured
        .wait_for("connection.opened", |record| {
            record["connection_id"] == connection_id.as_str()
        })
        .await;
    assert_eq!(opened["via"], "webview");
    assert_eq!(opened["client_id"], "ids-webview");
    assert_ne!(
        admin.welcome().connection_id.as_deref(),
        Some(connection_id.as_str())
    );
    assert!(!captured.text().contains(&ticket.ticket));
}
