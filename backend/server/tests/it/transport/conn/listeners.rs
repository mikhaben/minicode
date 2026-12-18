use super::*;

#[tokio::test]
async fn takeover_socket_and_webview() {
    use minicode_protocol::auth::{AuthTicket, AuthTicketParams};
    let server = Server::start().await;
    let mut first = server.raw().await;
    first.hello("socket-takeover").await;
    let mut second = server.raw().await;
    second.hello("socket-takeover").await;
    assert_eq!(first.bye().await.0, ByeReason::Replaced);
    let check = SchemaCheck::default();
    let admin = server.client("ticket-admin", &check).await;
    let ticket = admin
        .call::<AuthTicket>(AuthTicketParams::default())
        .await
        .unwrap();
    let first = server
        .webview("webview-takeover", &ticket.ticket, &check)
        .await
        .unwrap();
    let ticket = admin
        .call::<AuthTicket>(AuthTicketParams::default())
        .await
        .unwrap();
    let second = server
        .webview("webview-takeover", &ticket.ticket, &check)
        .await
        .unwrap();
    assert_eq!(
        second.welcome().protocol,
        minicode_protocol::PROTOCOL_GENERATION
    );
    let ticket = admin
        .call::<AuthTicket>(AuthTicketParams::default())
        .await
        .unwrap();
    let refused = server
        .webview("socket-takeover", &ticket.ticket, &check)
        .await;
    assert!(matches!(
        refused,
        Err(ConnectError::Refused {
            reason: ByeReason::DuplicateClient,
            ..
        })
    ));
    drop((first, second));
    check.assert_clean();
}

#[tokio::test]
async fn listeners_are_loopback_and_a_private_socket_within_the_path_limit() {
    let listener = bind_loopback(0).await.unwrap();
    let addr = listener.local_addr().unwrap();
    assert!(addr.ip().is_loopback() && addr.port() != 0, "bound {addr}");

    let server = Server::start().await;
    let mode = std::fs::metadata(&server.socket)
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);

    let sandbox = Sandbox::new();
    let limit = if cfg!(target_os = "macos") { 104 } else { 108 };
    let base = sandbox.root().as_os_str().len() + 1;
    let fits = sandbox.root().join("f".repeat(limit - 1 - base));
    bind_socket(&fits).expect("a path that fits with its NUL binds");
    let too_long = sandbox.root().join("t".repeat(limit - base));
    let error = bind_socket(&too_long).unwrap_err().to_string();
    assert!(
        error.contains(&format!(
            "socket_path_bytes={limit}, asked for {}",
            limit + 1
        )),
        "{error}"
    );
    assert!(!too_long.exists());
}

#[tokio::test]
async fn other_paths_are_404() {
    let server = Server::start().await;
    for request in ["GET /other HTTP/1.1", "GET /ws/extra HTTP/1.1"] {
        let mut stream = tokio::net::UnixStream::connect(&server.socket)
            .await
            .unwrap();
        stream
            .write_all(
                format!("{request}\r\nHost: localhost\r\nConnection: close\r\n\r\n").as_bytes(),
            )
            .await
            .unwrap();
        let mut response = String::new();
        tokio::io::AsyncReadExt::read_to_string(&mut stream, &mut response)
            .await
            .unwrap();
        assert!(response.starts_with("HTTP/1.1 404"), "{response}");
    }
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", server.port))
        .await
        .unwrap();
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut response = String::new();
    tokio::io::AsyncReadExt::read_to_string(&mut stream, &mut response)
        .await
        .unwrap();
    assert!(response.starts_with("HTTP/1.1 404"), "{response}");
}
