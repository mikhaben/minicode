use axum::serve::Listener;
use minicode_host::internals::listen::PeerChecked;
use minicode_host::transport::bind_socket;
use minicode_platform::fs::{current_uid, peer_uid};
use tokio::io::AsyncReadExt;
use tokio::net::UnixStream;

#[tokio::test]
async fn foreign_uid_is_dropped() {
    let dir = tempfile::Builder::new()
        .prefix("mc")
        .tempdir_in("/tmp")
        .unwrap();
    let path = dir.path().join("host.sock");
    let mut foreign = PeerChecked::new(bind_socket(&path).unwrap(), current_uid() + 1);
    let accepting = tokio::spawn(async move { foreign.accept().await });

    let mut stream = UnixStream::connect(&path).await.unwrap();
    let mut byte = [0u8; 1];
    assert_eq!(
        stream.read(&mut byte).await.unwrap(),
        0,
        "the peer was served"
    );
    assert!(!accepting.is_finished());
    accepting.abort();

    let path = dir.path().join("own.sock");
    let mut own = PeerChecked::new(bind_socket(&path).unwrap(), current_uid());
    let _client = UnixStream::connect(&path).await.unwrap();
    let (accepted, _) = own.accept().await;
    assert_eq!(peer_uid(&accepted).unwrap(), current_uid());
}

#[tokio::test(start_paused = true)]
async fn shutdown_drops_an_http_response_that_never_finishes() {
    use axum::body::Body;
    use axum::routing::get;
    use minicode_host::internals::listen::{HTTP_DRAIN, serve_tcp};
    use std::sync::Arc;
    use tokio::io::AsyncWriteExt;
    use tokio_util::sync::CancellationToken;

    let (started, begun) = tokio::sync::oneshot::channel::<()>();
    let started = Arc::new(std::sync::Mutex::new(Some(started)));
    let router = axum::Router::new().route(
        "/endless",
        get(move || {
            if let Some(started) = started.lock().unwrap().take() {
                started.send(()).ok();
            }
            async {
                Body::from_stream(futures::stream::repeat_with(|| {
                    Ok::<_, std::convert::Infallible>(bytes::Bytes::from_static(&[b'x'; 65536]))
                }))
            }
        }),
    );
    let listener = minicode_host::transport::bind_loopback(0).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let shutdown = CancellationToken::new();
    let serving = tokio::spawn(serve_tcp(listener, router, 8, shutdown.clone()));

    let mut peer = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    peer.write_all(b"GET /endless HTTP/1.1\r\nhost: x\r\n\r\n")
        .await
        .unwrap();
    begun.await.unwrap();
    shutdown.cancel();
    tokio::time::timeout(HTTP_DRAIN + std::time::Duration::from_secs(1), serving)
        .await
        .expect("shutdown is bounded by HTTP_DRAIN")
        .unwrap()
        .unwrap();
}
