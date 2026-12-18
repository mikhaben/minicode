use super::*;

#[tokio::test]
async fn web_pair_sets_cookie_without_body_token() {
    let host = AuthHost::start().await;
    let answer = host.pair_web("https://node.example").await;
    let cookie = answer.headers["set-cookie"].to_str().unwrap();
    assert!(cookie.starts_with("__Host-minicode-device="));
    assert!(cookie.ends_with("; Secure; HttpOnly; SameSite=Strict; Path=/; Max-Age=34560000"));
    assert_eq!(answer.body.as_object().unwrap().len(), 3);
    assert_eq!(answer.body["hostName"], minicode_platform::host_name());
    assert!(answer.body["deviceId"].is_string());
    assert_eq!(answer.body["environmentId"], "auth-test-env");
    assert!(answer.body.get("deviceToken").is_none());
    assert_eq!(answer.headers["cache-control"], "no-store");
    host.finish().await;
}

#[tokio::test]
async fn loopback_web_pair_uses_plain_cookie() {
    let host = AuthHost::start().await;
    let code = host.code().await;
    let body = json!({"code":code.code,"device":{"name":"browser","kind":"web","app":"minicode"}})
        .to_string();
    for origin in [
        None,
        Some("http://remote.example"),
        Some("http://127.0.0.1:1"),
        Some("https://user@node.example"),
        Some("https://node.example/path"),
    ] {
        let mut headers = vec![("Content-Type", "application/json")];
        if let Some(origin) = origin {
            headers.push(("Origin", origin));
        }
        let answer = http(host.port, "POST", "/auth/pair", &headers, &body).await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN);
        assert_eq!(answer.body["reason"], "origin_not_allowed");
        assert!(answer.body.get("deviceToken").is_none());
    }
    let origin = format!("http://127.0.0.1:{}", host.port);
    let answer = http(
        host.port,
        "POST",
        "/auth/pair",
        &[("Content-Type", "application/json"), ("Origin", &origin)],
        &body,
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    let cookie = answer.headers["set-cookie"].to_str().unwrap();
    assert!(cookie.starts_with("minicode-device="));
    assert!(cookie.ends_with("; HttpOnly; SameSite=Strict; Path=/; Max-Age=34560000"));
    assert!(!cookie.contains("Secure"));
    assert!(answer.body.get("deviceToken").is_none());
    let ticket = http(
        host.port,
        "POST",
        "/auth/ticket",
        &[
            ("Origin", &origin),
            ("Cookie", device_cookie(&answer)),
            ("Sec-Fetch-Site", "same-origin"),
        ],
        "",
    )
    .await;
    assert_eq!(ticket.status, StatusCode::OK);
    host.finish().await;
}

#[tokio::test]
async fn cookie_ticket_requires_same_origin() {
    let host = AuthHost::start().await;
    let answer = host.pair_web("https://node.example").await;
    for headers in [
        vec![
            ("Cookie", device_cookie(&answer)),
            ("Origin", "https://node.example"),
        ],
        vec![
            ("Cookie", device_cookie(&answer)),
            ("Host", "node.example"),
            ("Sec-Fetch-Site", "same-origin"),
        ],
    ] {
        let ticket = http(host.port, "POST", "/auth/ticket", &headers, "").await;
        assert_eq!(ticket.status, StatusCode::FORBIDDEN);
        assert_eq!(ticket.body["reason"], "origin_not_allowed");
    }
    let ticket = http(
        host.port,
        "POST",
        "/auth/ticket",
        &[
            ("Cookie", device_cookie(&answer)),
            ("Origin", "https://node.example"),
            ("Host", "node.example"),
        ],
        "",
    )
    .await;
    assert_eq!(ticket.status, StatusCode::OK);
    let ticket: WebviewTicket = serde_json::from_value(ticket.body).unwrap();
    let mut raw = device_raw(host.port, &ticket.ticket, None).await;
    raw.hello("cookie-client").await;
    drop(raw);
    host.finish().await;
}

#[tokio::test]
async fn cookie_ticket_accepts_forwarded_host() {
    let host = AuthHost::start().await;
    let answer = host.pair_web("https://node.example:444").await;
    let ticket = http(
        host.port,
        "POST",
        "/auth/ticket",
        &[
            ("Cookie", device_cookie(&answer)),
            ("Origin", "https://node.example:444"),
            ("Host", &format!("127.0.0.1:{}", host.port)),
            ("X-Forwarded-Host", "node.example:444"),
        ],
        "",
    )
    .await;
    assert_eq!(ticket.status, StatusCode::OK, "{}", ticket.body);
    host.finish().await;
}

#[tokio::test]
async fn cookie_ticket_refuses_cross_site() {
    let host = AuthHost::start().await;
    let answer = host.pair_web("https://node.example").await;
    for (origin, site) in [
        ("https://evil.example", "same-origin"),
        ("https://node.example", "cross-site"),
        ("https://node.example", "same-site"),
    ] {
        let ticket = http(
            host.port,
            "POST",
            "/auth/ticket",
            &[
                ("Cookie", device_cookie(&answer)),
                ("Origin", origin),
                ("Host", "node.example"),
                ("Sec-Fetch-Site", site),
            ],
            "",
        )
        .await;
        assert_eq!(ticket.status, StatusCode::FORBIDDEN);
        assert_eq!(ticket.body["reason"], "origin_not_allowed");
    }
    let paired = host.pair().await;
    let bearer = http(
        host.port,
        "POST",
        "/auth/ticket",
        &[
            ("Cookie", device_cookie(&answer)),
            ("Origin", "https://evil.example"),
            ("Sec-Fetch-Site", "cross-site"),
            ("Authorization", &format!("Bearer {}", paired.device_token)),
        ],
        "",
    )
    .await;
    assert_eq!(bearer.status, StatusCode::OK);
    host.finish().await;
}
