use super::*;

#[tokio::test]
async fn ticket_redeems_once() {
    let server = Server::start().await;
    let check = SchemaCheck::default();
    let ticket = mint(&server, &check, "minter").await;
    assert_eq!(ticket.ticket.len(), 43, "32 bytes in base64url");

    let webview = server
        .webview("webview", &ticket.ticket, &check)
        .await
        .unwrap();
    let echoed = webview
        .call::<TestEcho>(Word {
            word: "over tcp".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(echoed.word, "over tcp");

    assert_eq!(
        upgrade(server.port, "/ws", Some(ORIGIN), &offer(&ticket.ticket)).await,
        StatusCode::UNAUTHORIZED
    );
    check.assert_clean();
}

#[tokio::test]
async fn ticket_expires_after_30s() {
    let clock = ManualClock::new(1_000_000);
    let server = Server::with(Setup {
        clock: clock.clock(),
        ..Setup::default()
    })
    .await;
    let check = SchemaCheck::default();
    let first = mint(&server, &check, "first").await;
    let second = mint(&server, &check, "second").await;
    assert_eq!(first.expires_at, 1_030_000);

    clock.set_ms(1_029_999);
    assert_eq!(
        upgrade(server.port, "/ws", Some(ORIGIN), &offer(&first.ticket)).await,
        StatusCode::SWITCHING_PROTOCOLS
    );
    clock.set_ms(1_030_000);
    assert_eq!(
        upgrade(server.port, "/ws", Some(ORIGIN), &offer(&second.ticket)).await,
        StatusCode::UNAUTHORIZED
    );
    check.assert_clean();
}

#[tokio::test]
async fn foreign_origin_is_403() {
    let server = Server::with(Setup {
        namespace: minicode_protocol::Namespace::Prod,
        ..Setup::default()
    })
    .await;
    let check = SchemaCheck::default();
    let ticket = mint(&server, &check, "minter").await;
    for origin in [
        Some("https://attacker.example"),
        Some("http://localhost:1420"),
        Some("http://127.0.0.1:1420"),
        Some("http://localhost:1430"),
        Some("http://127.0.0.1:1430"),
        None,
    ] {
        assert_eq!(
            upgrade(server.port, "/ws", origin, &offer(&ticket.ticket)).await,
            StatusCode::FORBIDDEN,
            "{origin:?}"
        );
    }
    assert_eq!(
        upgrade(
            server.port,
            "/ws",
            Some(ORIGIN),
            &format!("ticket.{}", ticket.ticket)
        )
        .await,
        StatusCode::FORBIDDEN,
        "no minicode.1"
    );
    assert_eq!(
        upgrade(server.port, "/ws", Some(ORIGIN), &offer(&ticket.ticket)).await,
        StatusCode::SWITCHING_PROTOCOLS
    );
}

#[tokio::test]
async fn url_ticket_is_ignored() {
    let server = Server::start().await;
    let check = SchemaCheck::default();
    let ticket = mint(&server, &check, "minter").await;
    assert_eq!(
        upgrade(
            server.port,
            &format!("/ws?ticket={}", ticket.ticket),
            Some(ORIGIN),
            "minicode.1"
        )
        .await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        upgrade(server.port, "/ws", Some(ORIGIN), &offer(&ticket.ticket)).await,
        StatusCode::SWITCHING_PROTOCOLS
    );
}

#[tokio::test]
async fn socket_only_method_refused_over_tcp() {
    let server = Server::start().await;
    let check = SchemaCheck::default();
    let ticket = mint(&server, &check, "minter").await;
    let webview = server
        .webview("webview", &ticket.ticket, &check)
        .await
        .unwrap();

    let refused = webview
        .call::<AuthTicket>(AuthTicketParams::default())
        .await;
    let Err(CallError::Server(error)) = refused else {
        panic!("expected forbidden, got {refused:?}");
    };
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::Forbidden, Some("socket_only"))
    );

    let mut topic = webview
        .subscribe_raw(RawSubscribe {
            topic: "test.delta".to_owned(),
            params: json!({}),
            cursor: None,
            env: None,
        })
        .await
        .unwrap();
    assert!(matches!(
        topic.next().await,
        Some(RawStep::End {
            reason: EndReason::Forbidden,
            resume_cursor: None,
            error: Some(error),
        }) if error.code == ErrorCode::Forbidden
    ));
    check.assert_clean();
}

#[tokio::test]
async fn dev_origins_require_exact_hosts_ports_and_valid_tickets() {
    let server = Server::start().await;
    let check = SchemaCheck::default();
    let mut ticket = mint(&server, &check, "minter").await;
    for origin in [
        "http://attacker.example:1430",
        "http://localhost:1431",
        "http://127.0.0.1:1431",
        "http://localhost.attacker.example:1430",
        "http://127.0.0.1.attacker.example:1430",
    ] {
        assert_eq!(
            upgrade(server.port, "/ws", Some(origin), &offer(&ticket.ticket)).await,
            StatusCode::FORBIDDEN,
            "{origin}"
        );
    }
    for origin in [
        "http://localhost:1430",
        "http://127.0.0.1:1430",
        "http://localhost:1420",
        "http://127.0.0.1:1420",
        "tauri://localhost",
        "http://tauri.localhost",
        "https://tauri.localhost",
    ] {
        assert_eq!(
            upgrade(server.port, "/ws", Some(origin), &offer(&ticket.ticket)).await,
            StatusCode::SWITCHING_PROTOCOLS,
            "{origin}"
        );
        assert_eq!(
            upgrade(server.port, "/ws", Some(origin), &offer(&ticket.ticket)).await,
            StatusCode::UNAUTHORIZED,
            "{origin}: a spent ticket must not work twice"
        );
        ticket = mint(&server, &check, "minter").await;
    }
    check.assert_clean();
}

fn admission_headers(origin: Option<&str>, protocols: &str) -> axum::http::HeaderMap {
    use axum::http::{HeaderMap, HeaderValue, header};
    let mut headers = HeaderMap::new();
    if let Some(origin) = origin {
        headers.insert(header::ORIGIN, HeaderValue::from_str(origin).unwrap());
    }
    headers.insert(
        header::SEC_WEBSOCKET_PROTOCOL,
        HeaderValue::from_str(protocols).unwrap(),
    );
    headers
}

#[test]
fn origin_and_ticket_entries_are_checked_per_namespace() {
    use axum::http::StatusCode;
    use minicode_host::internals::auth::{Tickets, offered_ticket};
    use minicode_protocol::Namespace;

    let headers = admission_headers;
    let tickets = Tickets::new(ManualClock::new(0).clock());
    let ok = "minicode.1, ticket.abc";
    assert_eq!(
        offered_ticket(
            &headers(Some("tauri://localhost"), ok),
            Namespace::Prod,
            &tickets
        ),
        Ok("abc".to_owned())
    );
    assert_eq!(
        offered_ticket(
            &headers(Some("http://localhost:1420"), ok),
            Namespace::Prod,
            &tickets
        ),
        Err(StatusCode::FORBIDDEN)
    );
    assert_eq!(
        offered_ticket(
            &headers(Some("http://localhost:1420"), ok),
            Namespace::Dev,
            &tickets
        ),
        Ok("abc".to_owned())
    );
    assert_eq!(
        offered_ticket(&headers(None, ok), Namespace::Dev, &tickets),
        Err(StatusCode::FORBIDDEN)
    );
    assert_eq!(
        offered_ticket(
            &headers(Some("tauri://localhost"), "ticket.abc"),
            Namespace::Dev,
            &tickets
        ),
        Err(StatusCode::FORBIDDEN)
    );
    assert_eq!(
        offered_ticket(
            &headers(Some("tauri://localhost"), "minicode.1, ticket.a, ticket.b"),
            Namespace::Dev,
            &tickets
        ),
        Err(StatusCode::UNAUTHORIZED)
    );
    assert_eq!(
        offered_ticket(
            &headers(Some("tauri://localhost"), "minicode.1"),
            Namespace::Dev,
            &tickets
        ),
        Err(StatusCode::UNAUTHORIZED)
    );
}
