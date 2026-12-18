use super::*;

#[tokio::test]
async fn auth_bodies_complete_before_deadline() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn delayed_body(
        port: u16,
        path: &str,
        body: &str,
        token: &str,
        chunked: bool,
    ) -> serde_json::Value {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let framing = if chunked {
            "Transfer-Encoding: chunked".to_owned()
        } else {
            format!("Content-Length: {}", body.len())
        };
        stream.write_all(format!(
            "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nAuthorization: Bearer {token}\r\nConnection: close\r\nExpect: 100-continue\r\n{framing}\r\n\r\n"
        ).as_bytes()).await.unwrap();
        let mut interim = [0; 25];
        stream.read_exact(&mut interim).await.unwrap();
        assert_eq!(&interim, b"HTTP/1.1 100 Continue\r\n\r\n");
        tokio::time::pause();
        tokio::time::advance(std::time::Duration::from_secs(11)).await;
        tokio::time::resume();
        let body = if chunked {
            format!("{:x}\r\n{body}\r\n0\r\n\r\n", body.len())
        } else {
            body.to_owned()
        };
        stream.write_all(body.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.unwrap();
        let response = String::from_utf8(response).unwrap();
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
    }

    let host = AuthHost::start().await;
    for chunked in [false, true] {
        let code = host.code().await;
        let body =
            json!({"code":code.code,"device":{"name":"phone","kind":"mobile","app":"minicode"}})
                .to_string();
        let paired = delayed_body(host.port, "/auth/pair", &body, "", chunked).await;
        let paired: minicode_protocol::auth::PairResponse = serde_json::from_value(paired).unwrap();
        let ticket = delayed_body(
            host.port,
            "/auth/ticket",
            "{}",
            &paired.device_token,
            chunked,
        )
        .await;
        let ticket: WebviewTicket = serde_json::from_value(ticket).unwrap();
        let mut raw = device_raw(host.port, &ticket.ticket, None).await;
        raw.hello(if chunked {
            "delayed-chunked"
        } else {
            "delayed-fixed"
        })
        .await;
        raw.ws.close(None).await.unwrap();
    }
    host.finish().await;
}

#[tokio::test]
async fn garbage_bearer_does_not_write() {
    let host = AuthHost::start().await;
    let writer = rusqlite::Connection::open(host.db.canonicalize().unwrap()).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    let answer = http(
        host.port,
        "POST",
        "/auth/ticket",
        &[("Authorization", "Bearer garbage")],
        "",
    )
    .await;
    writer.execute_batch("ROLLBACK").unwrap();
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{}", answer.body);
    host.finish().await;
}

#[tokio::test]
async fn idle_device_expires() {
    let host = AuthHost::start().await;
    let paired = host.pair().await;
    host.clock.set_ms(1000 + 91 * 24 * 60 * 60 * 1000);
    let answer = http(
        host.port,
        "POST",
        "/auth/ticket",
        &[("Authorization", &format!("Bearer {}", paired.device_token))],
        "",
    )
    .await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{}", answer.body);
    assert_eq!(answer.body["reason"], "device_expired");
    let count: i64 = host
        .store
        .read(|conn| Ok(conn.query_row("SELECT count(*) FROM devices", [], |row| row.get(0))?))
        .await
        .unwrap();
    assert_eq!(count, 0);
    host.finish().await;
}

#[tokio::test]
async fn concurrent_auth_queues_one_refresh() {
    let host = AuthHost::start().await;
    let paired = host.pair().await;
    host.clock.set_ms(61_000);
    host.store.write(|tx| {
        tx.execute_batch("CREATE TABLE refreshes (n INTEGER NOT NULL); INSERT INTO refreshes VALUES (0); CREATE TRIGGER count_refresh AFTER UPDATE ON devices BEGIN UPDATE refreshes SET n = n + 1; END;")?;
        Ok(())
    }).await.unwrap();
    let (entered, waiting) = tokio::sync::oneshot::channel();
    let (release, blocked) = std::sync::mpsc::channel();
    let store = host.store.clone();
    let writer = tokio::spawn(async move {
        store
            .write(move |_| {
                entered.send(()).unwrap();
                blocked.recv().unwrap();
                Ok(())
            })
            .await
            .unwrap()
    });
    waiting.await.unwrap();
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(33));
    let (done, mut answers) = tokio::sync::mpsc::unbounded_channel();
    let mut tasks = Vec::new();
    for _ in 0..32 {
        let barrier = barrier.clone();
        let done = done.clone();
        let token = paired.device_token.clone();
        let port = host.port;
        tasks.push(tokio::spawn(async move {
            barrier.wait().await;
            let answer = http(
                port,
                "POST",
                "/auth/ticket",
                &[("Authorization", &format!("Bearer {token}"))],
                "",
            )
            .await;
            done.send(answer.status).unwrap();
        }));
    }
    barrier.wait().await;
    for _ in 0..31 {
        assert_eq!(answers.recv().await.unwrap(), StatusCode::OK);
    }
    release.send(()).unwrap();
    assert_eq!(answers.recv().await.unwrap(), StatusCode::OK);
    writer.await.unwrap();
    for task in tasks {
        task.await.unwrap();
    }
    let count: i64 = host
        .store
        .read(|conn| Ok(conn.query_row("SELECT n FROM refreshes", [], |row| row.get(0))?))
        .await
        .unwrap();
    assert_eq!(count, 1);
    host.finish().await;
}

#[tokio::test]
async fn active_connection_keeps_device() {
    let host = AuthHost::start().await;
    let paired = host.pair().await;
    let ticket = token_ticket(host.port, &paired.device_token).await;
    let mut raw = device_raw(host.port, &ticket.ticket, None).await;
    raw.hello("active-device").await;
    for (id, days) in [(1, 89), (2, 91)] {
        host.clock.set_ms(1000 + days * 24 * 60 * 60 * 1000);
        raw.send(&super::super::req(id, "not.a.method", json!({}), None))
            .await;
        assert_eq!(raw.res(id).await.0.unwrap_err().code, ErrorCode::NotFound);
    }
    token_ticket(host.port, &paired.device_token).await;
    let last_seen: i64 = host
        .store
        .read(|conn| Ok(conn.query_row("SELECT last_seen_at FROM devices", [], |row| row.get(0))?))
        .await
        .unwrap();
    assert_eq!(last_seen, 1000 + 91 * 24 * 60 * 60 * 1000);
    drop(raw);
    host.finish().await;
}

#[tokio::test]
async fn device_name_control_refused() {
    let host = AuthHost::start().await;
    let code = host.code().await;
    for name in ["bad\nname", "bad\u{1b}[0m", "bad\u{7f}", "   "] {
        let answer = http(
            host.port,
            "POST",
            "/auth/pair",
            &[("Content-Type", "application/json")],
            &json!({"code":code.code,"device":{"name":name,"kind":"mobile","app":"minicode"}})
                .to_string(),
        )
        .await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST);
        assert_eq!(answer.body["reason"], "invalid_device_name");
    }
    let answer = http(
        host.port,
        "POST",
        "/auth/pair",
        &[("Content-Type", "application/json")],
        &json!({"code":code.code,"device":{"name":" Phone ","kind":"mobile","app":"minicode"}})
            .to_string(),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    let stored: String = host
        .store
        .read(|conn| Ok(conn.query_row("SELECT name FROM devices", [], |row| row.get(0))?))
        .await
        .unwrap();
    assert_eq!(stored, "Phone");
    host.finish().await;
}

#[tokio::test]
async fn auth_responses_no_store() {
    let host = AuthHost::start().await;
    let paired = host.pair().await;
    let token = format!("Bearer {}", paired.device_token);
    let big = "x".repeat(4097);
    for (method, path, body, headers) in [
        (
            "POST",
            "/auth/ticket",
            "",
            vec![("Authorization", token.as_str())],
        ),
        (
            "POST",
            "/auth/ticket",
            "",
            vec![("Authorization", "Bearer garbage")],
        ),
        (
            "POST",
            "/auth/pair",
            "{",
            vec![("Content-Type", "application/json")],
        ),
        (
            "POST",
            "/auth/pair",
            big.as_str(),
            vec![("Content-Type", "application/json")],
        ),
        ("GET", "/auth/pair", "", vec![]),
        (
            "OPTIONS",
            "/auth/ticket",
            "",
            vec![
                ("Origin", ORIGIN),
                ("Access-Control-Request-Method", "POST"),
            ],
        ),
    ] {
        let answer = http(host.port, method, path, &headers, body).await;
        assert_eq!(
            answer.headers["cache-control"], "no-store",
            "{method} {path}: {}",
            answer.status
        );
    }
    host.finish().await;
}

#[tokio::test]
async fn store_error_is_generic() {
    let host = AuthHost::start().await;
    host.store
        .write(|tx| {
            tx.execute_batch("ALTER TABLE devices RENAME TO private_failure_detail")?;
            Ok(())
        })
        .await
        .unwrap();
    let answer = http(
        host.port,
        "POST",
        "/auth/ticket",
        &[("Authorization", "Bearer garbage")],
        "",
    )
    .await;
    assert_eq!(answer.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(answer.body["code"], "internal");
    assert_eq!(answer.body["message"], "device storage failed");
    assert_eq!(answer.headers["cache-control"], "no-store");
    host.finish().await;
}

#[tokio::test]
async fn audit_lines_carry_no_secret() {
    use crate::support::daemon::{Daemon, DaemonOptions};
    let mut daemon = Daemon::start(DaemonOptions {
        env: vec![("MINICODE_LOG".into(), "trace".into())],
    });
    let created = daemon_code(&daemon).await;
    let answer = http(
        daemon.endpoint().port,
        "POST",
        "/auth/pair",
        &[("Content-Type", "application/json")],
        &json!({"code":created.code,"device":{"name":"audit-phone","kind":"mobile","app":"minicode"}}).to_string(),
    )
    .await;
    let paired: minicode_protocol::auth::PairResponse =
        serde_json::from_value(answer.body).unwrap();
    let ticket = token_ticket(daemon.endpoint().port, &paired.device_token).await;
    let mut raw = device_raw(daemon.endpoint().port, &ticket.ticket, None).await;
    raw.hello("audit-client").await;
    daemon
        .connect()
        .await
        .call::<minicode_protocol::auth::AuthDevicesRevoke>(
            minicode_protocol::auth::DeviceRevokeParams {
                device_id: paired.device_id.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(raw.bye().await.0, minicode_protocol::ByeReason::Revoked);
    daemon.stop();
    let records = crate::support::logs::read_folder(&daemon.data("logs"));
    for event in ["auth.device.paired", "auth.device.revoked"] {
        let lines = crate::support::logs::of(&records, event);
        assert_eq!(lines.len(), 1, "{event}: {records:?}");
        assert_eq!(lines[0]["device_id"], paired.device_id.as_str());
        assert_eq!(lines[0]["kind"], "mobile");
    }
    let attached: Vec<_> = crate::support::logs::of(&records, "connection.opened")
        .into_iter()
        .filter(|record| record["device_id"] == paired.device_id.as_str())
        .collect();
    assert_eq!(attached.len(), 1, "{records:?}");
    assert_eq!(attached[0]["client_id"], "audit-client");
    assert_eq!(attached[0]["client_kind"], "mobile");
    let log = daemon.output();
    assert!(!log.contains("audit-phone"), "{log}");
    for secret in [&created.code, &paired.device_token, &ticket.ticket] {
        assert!(!log.contains(secret), "secret appeared in log");
    }
}

#[tokio::test]
async fn boot_sweeps_idle_devices_and_cli_lists_active_devices() {
    use crate::support::daemon::{Daemon, DaemonOptions};
    let mut daemon = Daemon::start(DaemonOptions::default());
    let expired = daemon_pair(&daemon).await;
    let active = daemon_pair(&daemon).await;
    daemon.stop();
    let db = rusqlite::Connection::open(daemon.data("db/host.db").canonicalize().unwrap()).unwrap();
    db.execute(
        "UPDATE devices SET last_seen_at = 1 WHERE id = ?1",
        [&expired.device_id],
    )
    .unwrap();
    drop(db);
    daemon.restart();
    let output = daemon.cli(&["devices", "list"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("last seen  expires"));
    assert!(!text.contains(&expired.device_id));
    assert!(text.contains(&active.device_id));
    daemon.stop();
    let log = daemon.output();
    let records = crate::support::logs::read_folder(&daemon.data("logs"));
    let expiry = &crate::support::logs::of(&records, "auth.device.expired")[0];
    assert_eq!(expiry["device_id"], expired.device_id.as_str());
    assert!(!log.contains(&expired.device_token));
}
