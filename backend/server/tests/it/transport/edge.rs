use minicode_protocol::ServerFrame;
use minicode_protocol::auth::{AuthTicket, AuthTicketParams};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use super::{Raw, Server, Setup, hello, req};
use crate::client::SchemaCheck;

async fn http_socket(server: &Server) -> TcpStream {
    let mut stream = TcpStream::connect(("127.0.0.1", server.port))
        .await
        .unwrap();
    http_reply(&mut stream).await;
    stream
}

async fn http_reply(stream: &mut TcpStream) {
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut reply = Vec::new();
    while !reply.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        assert_eq!(
            stream.read(&mut byte).await.unwrap(),
            1,
            "HTTP socket was refused"
        );
        reply.push(byte[0]);
    }
    assert!(reply.starts_with(b"HTTP/1.1 404"));
}

async fn webview(server: &Server, ticket: &str, id: &str) -> Raw {
    let mut request = format!("ws://127.0.0.1:{}/ws", server.port)
        .into_client_request()
        .unwrap();
    request
        .headers_mut()
        .insert("origin", "tauri://localhost".parse().unwrap());
    request.headers_mut().insert(
        "sec-websocket-protocol",
        format!("minicode.1, ticket.{ticket}").parse().unwrap(),
    );
    let stream: Box<dyn super::Io> = Box::new(
        TcpStream::connect(("127.0.0.1", server.port))
            .await
            .unwrap(),
    );
    let (ws, _) = tokio_tungstenite::client_async(request, stream)
        .await
        .unwrap();
    let mut raw = Raw {
        ws,
        parts: minicode_protocol::parts::Reassembler::new(),
    };
    raw.send(&hello(id)).await;
    assert!(matches!(raw.frame().await, ServerFrame::Welcome(_)));
    raw
}

#[tokio::test]
async fn header_trickle_closed() {
    let server = Server::start().await;
    let mut stream = http_socket(&server).await;
    stream.write_all(b"GET / HTTP/1.1\r\nHost:").await.unwrap();
    tokio::time::pause();
    let mut byte = [0];
    let closed =
        tokio::time::timeout(std::time::Duration::from_secs(31), stream.read(&mut byte)).await;
    tokio::time::resume();
    assert_eq!(closed.expect("header timeout was not enforced").unwrap(), 0);
}

async fn stalled_body_releases_slot(path: &str, framing: &str, partial: &[u8]) {
    let server = Server::with(Setup {
        tcp_connections: 1,
        ..Setup::default()
    })
    .await;
    let mut stream = http_socket(&server).await;
    stream
        .write_all(
            format!(
                "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nExpect: 100-continue\r\n{framing}\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut interim = [0; 25];
    stream.read_exact(&mut interim).await.unwrap();
    assert_eq!(&interim, b"HTTP/1.1 100 Continue\r\n\r\n");
    stream.write_all(partial).await.unwrap();
    let mut refused = TcpStream::connect(("127.0.0.1", server.port))
        .await
        .unwrap();
    let mut byte = [0];
    assert!(matches!(refused.read(&mut byte).await, Ok(0) | Err(_)));

    tokio::time::pause();
    let closed = tokio::time::timeout(
        std::time::Duration::from_secs(13),
        stream.read_to_end(&mut Vec::new()),
    )
    .await;
    tokio::time::resume();
    closed
        .expect("incomplete body retained its TCP slot beyond the deadline")
        .unwrap();
    let _replacement = http_socket(&server).await;
}

#[tokio::test]
async fn fixed_length_body_stall_releases_slot() {
    for path in ["/auth/pair", "/auth/ticket"] {
        stalled_body_releases_slot(path, "Content-Length: 100", b"{").await;
    }
}

#[tokio::test]
async fn chunked_body_stall_releases_slot() {
    for path in ["/auth/pair", "/auth/ticket"] {
        stalled_body_releases_slot(path, "Transfer-Encoding: chunked", b"1\r\n{\r\n").await;
    }
}

#[tokio::test]
async fn body_deadline_expires_at_the_body_reader() {
    use http_body_util::BodyExt;
    use minicode_host::internals::listen::serve_tcp;

    let listener = minicode_host::transport::bind_loopback(0).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let (finished, mut observed) = tokio::sync::mpsc::unbounded_channel();
    let router = axum::Router::new().route(
        "/",
        axum::routing::post(move |request: axum::extract::Request| {
            let finished = finished.clone();
            async move {
                let started = tokio::time::Instant::now();
                let result = request.into_body().collect().await;
                finished.send((started.elapsed(), result.is_err())).unwrap();
                axum::http::StatusCode::BAD_REQUEST
            }
        }),
    );
    let stop = tokio_util::sync::CancellationToken::new();
    let serving = tokio::spawn(serve_tcp(listener, router, 1, stop.clone()));
    let (release, held) = std::sync::mpsc::channel();
    let (entered, waiting) = tokio::sync::oneshot::channel();
    let clock_hold = tokio::task::spawn_blocking(move || {
        entered.send(()).unwrap();
        let _ = held.recv();
    });
    waiting.await.unwrap();
    tokio::time::pause();
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    stream.write_all(b"POST / HTTP/1.1\r\nHost: localhost\r\nContent-Length: 100\r\nExpect: 100-continue\r\n\r\n").await.unwrap();
    let mut interim = [0; 25];
    stream.read_exact(&mut interim).await.unwrap();
    assert_eq!(&interim, b"HTTP/1.1 100 Continue\r\n\r\n");
    release.send(()).unwrap();
    clock_hold.await.unwrap();
    let (elapsed, failed) =
        tokio::time::timeout(std::time::Duration::from_secs(13), observed.recv())
            .await
            .unwrap()
            .unwrap();
    tokio::time::resume();
    assert!(failed, "incomplete body was accepted");
    assert!(
        elapsed <= std::time::Duration::from_millis(12_001),
        "body reader elapsed: {elapsed:?}"
    );
    assert!(
        elapsed >= std::time::Duration::from_secs(12),
        "body reader expired early: {elapsed:?}"
    );
    stop.cancel();
    serving.await.unwrap().unwrap();
}

#[tokio::test]
async fn websocket_outlives_http_body_deadline() {
    let server = Server::start().await;
    let check = SchemaCheck::default();
    let admin = server.client("body-admin", &check).await;
    let ticket = admin
        .call::<AuthTicket>(AuthTicketParams::default())
        .await
        .unwrap();
    let mut raw = webview(&server, &ticket.ticket, "body-webview").await;
    tokio::time::pause();
    tokio::time::advance(std::time::Duration::from_secs(13)).await;
    tokio::time::resume();
    raw.send(&req(1, "test.echo", json!({"word":"still-open"}), None))
        .await;
    assert_eq!(raw.res(1).await.0.unwrap(), json!({"word":"still-open"}));
    check.assert_clean();
}

#[tokio::test]
async fn tcp_cap_counts_upgraded_sockets() {
    let server = Server::with(Setup {
        tcp_connections: 4,
        ..Setup::default()
    })
    .await;
    let mut first = http_socket(&server).await;
    let _second = http_socket(&server).await;
    let check = SchemaCheck::default();
    let admin = server.client("edge-admin", &check).await;
    let ticket = admin
        .call::<AuthTicket>(AuthTicketParams::default())
        .await
        .unwrap();
    let mut third = webview(&server, &ticket.ticket, "edge-third").await;
    let ticket = admin
        .call::<AuthTicket>(AuthTicketParams::default())
        .await
        .unwrap();
    let mut fourth = webview(&server, &ticket.ticket, "edge-fourth").await;
    let mut fifth = TcpStream::connect(("127.0.0.1", server.port))
        .await
        .unwrap();
    fifth
        .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut byte = [0];
    assert!(
        matches!(fifth.read(&mut byte).await, Ok(0) | Err(_)),
        "fifth socket was served over the cap"
    );
    http_reply(&mut first).await;
    fourth
        .send(&req(1, "test.echo", json!({"word":"still-open"}), None))
        .await;
    assert!(fourth.res(1).await.0.is_ok());
    third.ws.close(None).await.unwrap();
    let mut ended = third.ws.into_inner();
    ended.read_to_end(&mut Vec::new()).await.unwrap();
    let _replacement = http_socket(&server).await;
    check.assert_clean();
}

#[tokio::test]
async fn hello_over_cap_refused() {
    let server = Server::start().await;
    let mut raw = server.raw().await;
    let mut frame = serde_json::to_value(hello("large-hello")).unwrap();
    frame["padding"] = json!("x".repeat(64 * 1024));
    let text = frame.to_string();
    raw.send_text(&text).await;
    let (reason, message, code) = raw.bye().await;
    assert_eq!(
        (reason, code),
        (minicode_protocol::ByeReason::HelloRequired, Some(4400))
    );
    assert!(message.ends_with(&format!("hello_bytes=65536, asked for {}", text.len())));
}

#[tokio::test]
async fn requests_in_flight_cap() {
    let server = Server::start().await;
    let mut raw = server.raw().await;
    raw.hello("request-cap").await;
    for id in 1..=512 {
        raw.feed(&req(id, "test.slow", json!({"label":id.to_string()}), None))
            .await;
    }
    use futures::SinkExt;
    raw.ws.flush().await.unwrap();
    server.module.logged("slow:512:started").await;
    raw.send(&req(513, "test.echo", json!({"word":"over-cap"}), None))
        .await;
    let error = raw.res(513).await.0.unwrap_err();
    assert_limit(&error, "requests_in_flight", 512, 513);
    raw.send(&minicode_protocol::ClientFrame::Cancel { id: 1 })
        .await;
    assert_eq!(
        raw.res(1).await.0.unwrap_err().code,
        minicode_kernel::error::ErrorCode::Cancelled
    );
    raw.send(&req(514, "test.echo", json!({"word":"slot-freed"}), None))
        .await;
    assert!(raw.res(514).await.0.is_ok());
}

#[tokio::test]
async fn subscriptions_cap() {
    use futures::SinkExt;
    let server = Server::start().await;
    let mut raw = server.raw().await;
    raw.hello("subscription-cap").await;
    for id in 1..=1024 {
        raw.feed(&super::sub(id, "test.value", json!({}), None))
            .await;
    }
    raw.ws.flush().await.unwrap();
    for _ in 1..=1024 {
        assert!(matches!(raw.frame().await, ServerFrame::Snap { .. }));
    }
    raw.send(&super::sub(1025, "test.value", json!({}), None))
        .await;
    let ServerFrame::End {
        id: 1025,
        reason: minicode_protocol::EndReason::LimitExceeded,
        error: Some(error),
        ..
    } = raw.frame().await
    else {
        panic!("missing subscription limit");
    };
    assert_limit(&error, "subscriptions", 1024, 1025);
    raw.send(&super::sub(1, "test.value", json!({}), None))
        .await;
    assert!(matches!(raw.frame().await, ServerFrame::Snap { id: 1, .. }));
    raw.send(&minicode_protocol::ClientFrame::Unsub { id: 1 })
        .await;
    assert!(matches!(raw.frame().await, ServerFrame::End { id: 1, .. }));
    raw.send(&super::sub(1026, "test.value", json!({}), None))
        .await;
    assert!(matches!(
        raw.frame().await,
        ServerFrame::Snap { id: 1026, .. }
    ));
}

#[tokio::test]
async fn tickets_outstanding_cap() {
    let server = Server::start().await;
    let mut raw = server.raw().await;
    raw.hello("ticket-cap").await;
    let mut ticket = String::new();
    for id in 1..=64 {
        raw.send(&req(id, "auth.ticket", json!({}), None)).await;
        ticket = raw.res(id).await.0.unwrap()["ticket"]
            .as_str()
            .unwrap()
            .to_owned();
    }
    raw.send(&req(65, "auth.ticket", json!({}), None)).await;
    assert_limit(
        &raw.res(65).await.0.unwrap_err(),
        "tickets_outstanding",
        64,
        65,
    );
    let _redeemed = webview(&server, &ticket, "redeemed-ticket").await;
    raw.send(&req(66, "auth.ticket", json!({}), None)).await;
    assert!(raw.res(66).await.0.is_ok());
}

fn assert_limit(error: &minicode_kernel::error::BackendError, name: &str, max: u64, actual: u64) {
    assert_eq!(error.code, minicode_kernel::error::ErrorCode::LimitExceeded);
    let limit = error.limit.as_ref().unwrap();
    assert_eq!(
        (limit.name.as_str(), limit.max, limit.actual),
        (name, max, actual)
    );
    assert!(
        error
            .message
            .ends_with(&format!("{name}={max}, asked for {actual}"))
    );
}
