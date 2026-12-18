use super::*;

#[tokio::test]
async fn daemon_pair_ticket_and_admission_keep_secrets_private() {
    use crate::support::daemon::{Daemon, DaemonOptions};
    let daemon = Daemon::start(DaemonOptions {
        env: vec![("MINICODE_LOG".into(), "trace".into())],
    });
    let port = daemon.endpoint().port;
    let created = daemon_code(&daemon).await;
    assert_eq!(
        created.link,
        format!("http://127.0.0.1:{port}/pair#code={}", created.code)
    );
    let body =
        json!({"code": created.code, "device": {"name": "phone", "kind": "mobile", "app": "minicode"}}).to_string();
    let answer = http(
        port,
        "POST",
        "/auth/pair",
        &[("Content-Type", "application/json")],
        &body,
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    let paired: minicode_protocol::auth::PairResponse =
        serde_json::from_value(answer.body).unwrap();
    assert_eq!(
        paired.environment_id,
        daemon.connect().await.welcome().environment_id
    );
    let reused = http(
        port,
        "POST",
        "/auth/pair",
        &[("Content-Type", "application/json")],
        &body,
    )
    .await;
    assert_eq!(reused.status, StatusCode::UNAUTHORIZED);
    assert_eq!(reused.body["reason"], "invalid_pairing_code");
    for (id, origin) in [
        ("native-device", None),
        ("foreign-device", Some("https://evil.example")),
    ] {
        let ticket = token_ticket(port, &paired.device_token).await;
        let mut raw = device_raw(port, &ticket.ticket, origin).await;
        raw.hello(id).await;
        raw.send(&super::super::req(1, "backend.describe", json!({}), None))
            .await;
        assert_eq!(
            raw.res(1).await.0.unwrap()["environmentId"],
            paired.environment_id
        );
        assert_eq!(
            upgrade(port, "/ws", Some(ORIGIN), &offer(&ticket.ticket)).await,
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        upgrade(port, "/ws", Some("https://evil.example"), &offer("unknown")).await,
        StatusCode::FORBIDDEN
    );
    let log = daemon.output();
    assert!(!log.contains(&created.code), "pairing code logged");
    assert!(!log.contains(&paired.device_token), "device token logged");
}

#[tokio::test]
async fn daemon_auth_rejections_and_preflight_have_cors() {
    use crate::support::daemon::{Daemon, DaemonOptions};
    let daemon = Daemon::start(DaemonOptions::default());
    let port = daemon.endpoint().port;
    for origin in [ORIGIN, "https://evil.example"] {
        let answer = http(
            port,
            "OPTIONS",
            "/auth/pair",
            &[
                ("Origin", origin),
                ("Access-Control-Request-Method", "POST"),
                (
                    "Access-Control-Request-Headers",
                    "content-type, authorization",
                ),
            ],
            "",
        )
        .await;
        assert!(answer.status.is_success());
        if origin == ORIGIN {
            assert_eq!(answer.headers["access-control-allow-origin"], ORIGIN);
            assert_eq!(answer.headers["access-control-allow-methods"], "POST");
            assert_eq!(
                answer.headers["access-control-allow-headers"],
                "authorization,content-type"
            );
            assert!(
                answer.headers["vary"]
                    .to_str()
                    .unwrap()
                    .to_ascii_lowercase()
                    .contains("origin")
            );
        } else {
            assert!(!answer.headers.contains_key("access-control-allow-origin"));
        }
    }
    let wrong = http(
        port,
        "POST",
        "/auth/ticket",
        &[("Origin", ORIGIN), ("Authorization", "Bearer invalid")],
        "",
    )
    .await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);
    assert_eq!(wrong.body["reason"], "invalid_device_token");
    assert_eq!(wrong.headers["access-control-allow-origin"], ORIGIN);
    let oversized = "x".repeat(4097);
    let rejected = http(
        port,
        "POST",
        "/auth/pair",
        &[("Origin", ORIGIN), ("Content-Type", "application/json")],
        &oversized,
    )
    .await;
    assert_eq!(rejected.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(
        rejected.body["limit"],
        json!({"name":"http_body_bytes", "max":4096, "actual":4097})
    );
    assert!(
        rejected.body["message"]
            .as_str()
            .unwrap()
            .ends_with("http_body_bytes=4096, asked for 4097")
    );
    assert_eq!(rejected.headers["access-control-allow-origin"], ORIGIN);
    let chunked = http(
        port,
        "POST",
        "/auth/pair",
        &[
            ("Origin", ORIGIN),
            ("Content-Type", "application/json"),
            ("Transfer-Encoding", "chunked"),
        ],
        &oversized,
    )
    .await;
    assert_eq!(chunked.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(
        chunked.body["message"]
            .as_str()
            .unwrap()
            .ends_with("http_body_bytes=4096, asked for >4096")
    );
    assert!(chunked.body.get("limit").is_none());
    assert_eq!(chunked.headers["access-control-allow-origin"], ORIGIN);
    let created = daemon_code(&daemon).await;
    let bad_name =
        json!({"code":created.code,"device":{"name":"n".repeat(65),"kind":"mobile","app":"minicode"}}).to_string();
    let rejected = http(
        port,
        "POST",
        "/auth/pair",
        &[("Content-Type", "application/json")],
        &bad_name,
    )
    .await;
    assert_eq!(rejected.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        rejected.body["limit"],
        json!({"name":"device_name_chars", "max":64, "actual":65})
    );
    assert!(
        rejected.body["message"]
            .as_str()
            .unwrap()
            .ends_with("device_name_chars=64, asked for 65")
    );
    for (method, body, status) in [
        ("POST", "{", StatusCode::BAD_REQUEST),
        ("GET", "", StatusCode::METHOD_NOT_ALLOWED),
    ] {
        let answer = http(
            port,
            method,
            "/auth/pair",
            &[("Origin", ORIGIN), ("Content-Type", "application/json")],
            body,
        )
        .await;
        assert_eq!(answer.status, status);
        assert_eq!(answer.headers["access-control-allow-origin"], ORIGIN);
    }
    assert_eq!(
        upgrade(port, "/ws/extra", Some(ORIGIN), &offer("unknown")).await,
        StatusCode::NOT_FOUND
    );
    let _paired = daemon_pair(&daemon).await;
}

#[tokio::test]
async fn invalid_device_names_report_structured_limits_without_spending_code() {
    use crate::support::daemon::{Daemon, DaemonOptions};
    let daemon = Daemon::start(DaemonOptions::default());
    let created = daemon_code(&daemon).await;
    for (name, limit) in [
        (String::new(), serde_json::Value::Null),
        (
            "é".repeat(65),
            json!({"name":"device_name_chars", "max":64, "actual":65}),
        ),
    ] {
        let answer = http(
            daemon.endpoint().port,
            "POST",
            "/auth/pair",
            &[("Content-Type", "application/json")],
            &json!({"code":created.code,"device":{"name":name,"kind":"web","app":"minicode"}})
                .to_string(),
        )
        .await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST);
        assert_eq!(answer.body["reason"], "invalid_device_name");
        assert_eq!(answer.body["limit"], limit);
    }
    let answer = http(
        daemon.endpoint().port,
        "POST",
        "/auth/pair",
        &[
            ("Content-Type", "application/json"),
            (
                "Origin",
                &format!("http://127.0.0.1:{}", daemon.endpoint().port),
            ),
        ],
        &json!({"code":created.code,"device":{"name":"é".repeat(64),"kind":"web","app":"minicode"}}).to_string(),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
}
