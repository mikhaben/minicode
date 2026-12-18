use minicode_client::{CallError, ConnectError};
use minicode_kernel::error::ErrorCode;
use minicode_protocol::backend::{BackendStop, BackendStopParams};
use minicode_protocol::{Namespace, PROTOCOL_GENERATION};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::{assert_exit, stdout};
use crate::support::daemon::{Daemon, DaemonOptions};

#[tokio::test]
async fn socket_and_ticket_paths_connect_and_the_rest_is_refused() {
    let mut daemon = Daemon::start(DaemonOptions::default());
    let record = daemon.endpoint();

    let socket = daemon.connect().await;
    let welcome = socket.welcome();
    assert_eq!(
        (
            welcome.protocol,
            welcome.namespace,
            welcome.boot_id.as_str()
        ),
        (PROTOCOL_GENERATION, Namespace::Dev, record.boot_id.as_str())
    );
    for method in ["auth.ticket", "backend.stop"] {
        assert!(
            welcome.methods.iter().any(|name| name == method),
            "{method}"
        );
    }

    let webview = daemon.connect_webview("tauri://localhost").await.unwrap();
    let refused = webview
        .call::<BackendStop>(BackendStopParams {})
        .await
        .unwrap_err();
    let CallError::Server(error) = refused else {
        panic!("expected a server error, got {refused:?}");
    };
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::Forbidden, Some("socket_only"))
    );

    match daemon.connect_webview("https://evil.example").await {
        Err(ConnectError::Io(message)) => assert!(message.contains("403"), "{message}"),
        Err(other) => panic!("expected a 403, got {other:?}"),
        Ok(_) => panic!("a foreign origin upgraded"),
    }
    drop((socket, webview));

    let stopped = daemon.cli(&["stop"]);
    assert_exit(&stopped, 0);
    assert_eq!(stdout(&stopped), "stopped\n");
    assert!(daemon.wait_exited().success());
}

#[tokio::test(flavor = "multi_thread")]
async fn holders_on_the_tcp_port_stop_no_ticket_request_or_webview() {
    let daemon = Daemon::start(DaemonOptions::default());
    let port = daemon.endpoint().port;
    let mut holders = Vec::with_capacity(128);
    for index in 0..128 {
        let mut holder = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        if index % 2 == 1 {
            holder
                .write_all(b"GET /nothing HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .await
                .unwrap();
        }
        holders.push(holder);
    }

    let mut peer = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    peer.write_all(b"POST /auth/ticket HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\n\r\n{}")
        .await
        .unwrap();
    let mut answer = [0; 8];
    peer.read_exact(&mut answer)
        .await
        .expect("the ticket request was dropped unanswered");
    assert_eq!(&answer, b"HTTP/1.1");

    let webview = daemon.connect_webview("tauri://localhost").await.unwrap();
    assert_eq!(webview.welcome().protocol, PROTOCOL_GENERATION);
    drop(holders);
}
