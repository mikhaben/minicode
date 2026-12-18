use axum::http::{HeaderMap, Method, Request, StatusCode};
use bytes::Bytes;
use http_body_util::{BodyExt, Empty};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpStream, UnixStream};

use super::auth::{daemon_pair, device_raw, token_ticket};
use crate::support::daemon::{Daemon, DaemonOptions};

async fn request(
    stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
    method: Method,
    path: &str,
) -> (StatusCode, HeaderMap, Bytes) {
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .unwrap();
    let driven = tokio::spawn(connection);
    let response = sender
        .send_request(
            Request::builder()
                .method(method)
                .uri(path)
                .header("host", "localhost")
                .header("connection", "close")
                .body(Empty::<Bytes>::new())
                .unwrap(),
        )
        .await
        .unwrap();
    let (parts, body) = response.into_parts();
    let bytes = body.collect().await.unwrap().to_bytes();
    drop(sender);
    driven.abort();
    let _ = driven.await;
    (parts.status, parts.headers, bytes)
}

#[tokio::test]
async fn daemon_has_no_website_but_keeps_pairing_tickets_and_websockets() {
    let mut daemon = Daemon::start(DaemonOptions::default());
    let endpoint = daemon.endpoint();
    for method in [Method::GET, Method::HEAD] {
        for path in [
            "/",
            "/index.html",
            "/sessions/nested",
            "/pair",
            "/assets/app-abc.js",
        ] {
            let (status, _, body) = request(
                TcpStream::connect(("127.0.0.1", endpoint.port))
                    .await
                    .unwrap(),
                method.clone(),
                path,
            )
            .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {path}");
            assert!(body.is_empty(), "{method} {path}");
        }
    }
    let (status, _, body) = request(
        UnixStream::connect(&endpoint.socket).await.unwrap(),
        Method::GET,
        "/",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body.is_empty());

    let (status, headers, body) = request(
        TcpStream::connect(("127.0.0.1", endpoint.port))
            .await
            .unwrap(),
        Method::POST,
        "/auth/ticket",
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(headers["cache-control"], "no-store");
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body).unwrap()["reason"],
        "invalid_device_token"
    );

    let paired = daemon_pair(&daemon).await;
    let ticket = token_ticket(endpoint.port, &paired.device_token).await;
    let mut raw = device_raw(endpoint.port, &ticket.ticket, None).await;
    let welcome = raw.hello("no-website-phone").await;
    assert_eq!(welcome.boot_id, endpoint.boot_id);
    drop(raw);
    daemon.stop();
}
