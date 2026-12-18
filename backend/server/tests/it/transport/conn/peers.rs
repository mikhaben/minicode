use super::*;

#[tokio::test]
async fn slow_non_multiplexed_reader_stays_connected() {
    use minicode_protocol::parts::Reassembler;
    use tokio::io::AsyncReadExt;
    let server = Server::start().await;
    let mut raw = server.raw().await;
    raw.hello("slow-reader").await;
    raw.send(&req(
        1,
        "test.large",
        json!({ "bytes": 8 * 1024 * 1024 }),
        None,
    ))
    .await;
    let mut stream = raw.ws.into_inner();
    let (hold, release) = std::sync::mpsc::channel::<()>();
    let blocker = tokio::task::spawn_blocking(move || {
        let _ = release.recv();
    });
    tokio::time::pause();
    let mut buffer = Vec::new();
    let mut chunk = vec![0; 64 * 1024];
    let mut parts = Reassembler::new();
    let mut answer = None;
    while answer.is_none() {
        let received = stream.read(&mut chunk).await.unwrap();
        assert_ne!(received, 0, "slow reader lost its connection");
        buffer.extend_from_slice(&chunk[..received]);
        tokio::time::advance(Duration::from_secs_f64(received as f64 / 65536.0)).await;
        while let Some((opcode, payload, consumed)) = complete_wire_message(&buffer) {
            if opcode == 1 {
                let frame: ServerFrame = serde_json::from_slice(payload).unwrap();
                match frame {
                    ServerFrame::Part(part) => {
                        if let Some(text) = parts.push(part).unwrap() {
                            answer = Some(serde_json::from_str::<ServerFrame>(&text).unwrap());
                        }
                    }
                    ServerFrame::Bye {
                        reason, message, ..
                    } => panic!("slow reader ended {reason:?}: {message}"),
                    other => panic!("expected parts, got {other:?}"),
                }
            } else {
                assert_eq!(opcode, 9, "unexpected WebSocket opcode {opcode}");
            }
            buffer.drain(..consumed);
        }
    }
    tokio::time::resume();
    drop(hold);
    blocker.await.unwrap();
    let Some(ServerFrame::Res {
        id: 1,
        outcome: minicode_protocol::Outcome::Ok(value),
        ..
    }) = answer
    else {
        panic!("missing answer");
    };
    assert_eq!(value, json!("é🙂".repeat(8 * 1024 * 1024 / 6 + 1)));
}

fn complete_wire_message(bytes: &[u8]) -> Option<(u8, &[u8], usize)> {
    if bytes.len() < 2 {
        return None;
    }
    assert_eq!(bytes[1] & 0x80, 0);
    let (header, length) = match bytes[1] & 0x7f {
        126 => (
            4,
            u16::from_be_bytes(bytes.get(2..4)?.try_into().unwrap()) as usize,
        ),
        127 => (
            10,
            u64::from_be_bytes(bytes.get(2..10)?.try_into().unwrap()) as usize,
        ),
        length => (2, length as usize),
    };
    Some((
        bytes[0] & 0xf,
        bytes.get(header..header + length)?,
        header + length,
    ))
}

#[tokio::test]
async fn blackholed_idle_connection_closed() {
    let server = Server::start().await;
    let mut detached = server.clients.on_detach();
    let mut raw = server.raw().await;
    raw.hello("blackhole").await;
    let mut stream = raw.ws.into_inner();
    tokio::time::pause();
    let start = tokio::time::Instant::now();
    assert_eq!(
        detached.recv().await.unwrap(),
        ClientId("blackhole".to_owned())
    );
    assert!(tokio::time::Instant::now() - start <= Duration::from_secs(40));
    tokio::time::resume();
    let mut bytes = Vec::new();
    tokio::io::AsyncReadExt::read_to_end(&mut stream, &mut bytes)
        .await
        .unwrap();
    let mut found = false;
    while let Some((opcode, payload, consumed)) = complete_wire_message(&bytes) {
        if opcode == 1 {
            assert!(matches!(
                serde_json::from_slice::<ServerFrame>(payload).unwrap(),
                ServerFrame::Bye {
                    reason: ByeReason::Unresponsive,
                    ..
                }
            ));
            found = true;
        }
        bytes.drain(..consumed);
    }
    assert!(found, "idle peer never got its unresponsive bye");
}

#[tokio::test]
async fn a_long_stall_does_not_end_a_connection_with_its_pong_waiting() {
    let server = Server::start().await;
    let mut raw = server.raw().await;
    raw.hello("stalled").await;
    tokio::time::pause();
    let start = tokio::time::Instant::now();
    tokio::time::sleep_until(start + Duration::from_secs(25)).await;
    raw.ws.send(Message::Pong(Vec::new().into())).await.unwrap();
    tokio::time::advance(Duration::from_secs(3600)).await;
    tokio::time::resume();

    raw.send(&req(1, "test.echo", json!({ "word": "awake" }), None))
        .await;
    loop {
        match raw.read().await {
            Read::Frame(ServerFrame::Res { id: 1, .. }) => break,
            Read::Frame(ServerFrame::Bye {
                reason, message, ..
            }) => panic!("the connection ended {reason:?}: {message}"),
            Read::Closed(code) => panic!("the connection closed with {code:?}"),
            Read::Frame(_) | Read::Binary => {}
        }
    }
}

async fn silent_peers(port: u16, count: usize) -> Vec<TcpStream> {
    let mut peers = Vec::with_capacity(count);
    for _ in 0..count {
        peers.push(TcpStream::connect(("127.0.0.1", port)).await.unwrap());
    }
    peers
}

async fn peers_with_a_complete_head(port: u16, count: usize) -> Vec<TcpStream> {
    let mut peers = silent_peers(port, count).await;
    for peer in &mut peers {
        peer.write_all(b"GET /nothing HTTP/1.1\r\nHost: localhost\r\n\r\n")
            .await
            .unwrap();
    }
    peers
}

async fn ticket_request_status(port: u16) -> String {
    let mut peer = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    peer.write_all(b"POST /auth/ticket HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\n\r\n{}")
        .await
        .unwrap();
    let mut reply = Vec::new();
    while !reply.ends_with(b"\r\n") {
        let mut byte = [0];
        assert_eq!(
            peer.read(&mut byte).await.unwrap_or(0),
            1,
            "the ticket request was dropped unanswered"
        );
        reply.push(byte[0]);
    }
    String::from_utf8(reply).unwrap()
}

async fn echoes(client: &minicode_client::Client) {
    let word = "still here".to_owned();
    let echoed = client
        .call::<TestEcho>(Word { word: word.clone() })
        .await
        .unwrap();
    assert_eq!(echoed.word, word);
}

#[tokio::test]
async fn silent_peers_stop_no_ticket_request_or_webview() {
    let logs = Captured::install();
    let server = Server::start().await;
    let check = SchemaCheck::default();
    let admin = server.client("slots-admin", &check).await;
    let first = ticket(&admin).await;
    let working = server
        .webview("slots-working", &first, &check)
        .await
        .unwrap();

    let peers = silent_peers(server.port, 128).await;
    assert!(
        ticket_request_status(server.port)
            .await
            .starts_with("HTTP/1.1 ")
    );
    let next = ticket(&admin).await;
    let newest = server.webview("slots-newest", &next, &check).await.unwrap();
    echoes(&newest).await;
    echoes(&working).await;
    logs.wait_for("listener.pre_upgrade_limit", |record| {
        record["outcome"] == "limit_exceeded"
            && record["pre_upgrade_connections"] == 64
            && record["asked_for"] == 65
    })
    .await;
    drop(peers);
    check.assert_clean();
}

#[tokio::test]
async fn peers_with_complete_heads_stop_no_ticket_request_or_webview() {
    let logs = Captured::install();
    let server = Server::start().await;
    let check = SchemaCheck::default();
    let admin = server.client("heads-admin", &check).await;
    let peers = peers_with_a_complete_head(server.port, 128).await;
    assert!(
        ticket_request_status(server.port)
            .await
            .starts_with("HTTP/1.1 ")
    );
    let first = ticket(&admin).await;
    let webview = server
        .webview("heads-webview", &first, &check)
        .await
        .unwrap();
    echoes(&webview).await;
    logs.wait_for("listener.pre_upgrade_limit", |_| true).await;
    drop(peers);
    check.assert_clean();
}

#[tokio::test]
async fn sixty_four_held_peers_leave_room_for_sixty_four_webviews() {
    let server = Server::start().await;
    let check = SchemaCheck::default();
    let admin = server.client("room-admin", &check).await;
    let peers = silent_peers(server.port, 64).await;
    let mut webviews = Vec::with_capacity(64);
    for index in 0..64 {
        let granted = ticket(&admin).await;
        let name = format!("room-{index}");
        webviews.push(server.webview(&name, &granted, &check).await.unwrap());
    }
    assert!(
        ticket_request_status(server.port)
            .await
            .starts_with("HTTP/1.1 ")
    );
    for webview in &webviews {
        echoes(webview).await;
    }
    drop(peers);
    check.assert_clean();
}

#[tokio::test]
async fn over_128_upgraded_connections_a_peer_is_refused_with_its_limit_logged() {
    let logs = Captured::install();
    let server = Server::start().await;
    let check = SchemaCheck::default();
    let admin = server.client("cap-admin", &check).await;
    let mut webviews = Vec::with_capacity(128);
    for index in 0..128 {
        let granted = ticket(&admin).await;
        let name = format!("cap-{index}");
        webviews.push(server.webview(&name, &granted, &check).await.unwrap());
    }
    let mut refused = TcpStream::connect(("127.0.0.1", server.port))
        .await
        .unwrap();
    let mut byte = [0];
    assert!(matches!(refused.read(&mut byte).await, Ok(0) | Err(_)));
    logs.wait_for("listener.limit", |record| {
        record["tcp_connections"] == 128 && record["asked_for"] == 129
    })
    .await;
    echoes(&webviews[0]).await;
    echoes(&webviews[127]).await;
    check.assert_clean();
}

async fn big_response_server(
    chunks: u64,
) -> (
    u16,
    Arc<std::sync::atomic::AtomicU64>,
    tokio_util::sync::CancellationToken,
    tokio::task::JoinHandle<std::io::Result<()>>,
) {
    use std::sync::atomic::{AtomicU64, Ordering};
    let produced = Arc::new(AtomicU64::new(0));
    let counter = Arc::clone(&produced);
    let router = axum::Router::new().route(
        "/big",
        axum::routing::get(move || {
            let counter = Arc::clone(&counter);
            async move {
                axum::body::Body::from_stream(futures::stream::iter((0..chunks).map(move |_| {
                    counter.fetch_add(1, Ordering::SeqCst);
                    Ok::<_, std::convert::Infallible>(bytes::Bytes::from_static(&[b'x'; 65536]))
                })))
            }
        }),
    );
    let listener = bind_loopback(0).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let stop = tokio_util::sync::CancellationToken::new();
    let serving = tokio::spawn(minicode_host::internals::listen::serve_tcp(
        listener,
        router,
        8,
        stop.clone(),
    ));
    (port, produced, stop, serving)
}

async fn until_blocked(produced: &std::sync::atomic::AtomicU64) {
    use std::sync::atomic::Ordering;
    let mut seen = 0;
    let mut steady = 0;
    while steady < 20 {
        tokio::time::sleep(Duration::from_millis(10)).await;
        let now = produced.load(Ordering::SeqCst);
        steady = if now == seen && now > 0 {
            steady + 1
        } else {
            0
        };
        seen = now;
    }
}

#[tokio::test]
async fn a_peer_that_stops_reading_loses_its_slot_after_thirty_seconds() {
    let (port, produced, stop, serving) = big_response_server(u64::MAX).await;
    let mut peer = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    peer.write_all(b"GET /big HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    until_blocked(&produced).await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(31)).await;
    tokio::time::resume();
    let closed = tokio::time::timeout(Duration::from_secs(30), async {
        let mut sink = vec![0; 1 << 20];
        while peer.read(&mut sink).await.is_ok_and(|read| read > 0) {}
    })
    .await;
    assert!(closed.is_ok(), "the stalled response kept its connection");
    stop.cancel();
    serving.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_slow_reader_that_keeps_reading_finishes_its_response() {
    use std::sync::atomic::Ordering;
    const CHUNKS: u64 = 1024;
    let (port, produced, stop, serving) = big_response_server(CHUNKS).await;
    let mut peer = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    peer.write_all(b"GET /big HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let mut body = Vec::new();
    for _ in 0..4 {
        until_blocked(&produced).await;
        let before = produced.load(Ordering::SeqCst);
        let mut part = vec![0; 16 << 20];
        let mut read = 0;
        while produced.load(Ordering::SeqCst) == before {
            read += peer.read(&mut part[read..]).await.unwrap();
            tokio::task::yield_now().await;
        }
        body.extend_from_slice(&part[..read]);
        until_blocked(&produced).await;
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(20)).await;
        tokio::time::resume();
    }
    peer.read_to_end(&mut body).await.unwrap();
    assert_eq!(produced.load(Ordering::SeqCst), CHUNKS);
    assert!(body.ends_with(b"0\r\n\r\n"), "the response was cut");
    stop.cancel();
    serving.await.unwrap().unwrap();
}
