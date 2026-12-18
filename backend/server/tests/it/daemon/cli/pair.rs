use crate::daemon::{assert_exit, json_line, stderr, stdout};
use crate::support::daemon::{Daemon, DaemonOptions};
use serde_json::json;

#[tokio::test]
async fn link_qr_expiry_and_device_list_revoke() {
    let daemon = Daemon::start(DaemonOptions::default());
    let output = daemon.cli(&["pair", "--url", "https://example.test"]);
    assert_exit(&output, 0);
    let text = stdout(&output);
    let mut lines = text.lines();
    let link = lines.next().unwrap();
    let code = link
        .strip_prefix("https://example.test/pair#code=")
        .unwrap();
    assert_eq!(code.len(), 43);
    assert!(
        code.bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    );
    let expiry = text
        .lines()
        .last()
        .unwrap()
        .strip_prefix("expires ")
        .unwrap();
    let expires = jiff::Zoned::strptime("%Y-%m-%d %H:%M:%S %:z", expiry).unwrap();
    assert_eq!(expires.offset(), jiff::tz::Offset::UTC);
    assert!(
        text.contains('▀') && text.contains('▄'),
        "half-block QR absent: {text}"
    );
    let request =
        json!({"code":code,"device":{"name":"CLI phone","kind":"mobile","app":"minicode"}})
            .to_string();
    let stream = tokio::net::TcpStream::connect(("127.0.0.1", daemon.endpoint().port))
        .await
        .unwrap();
    let (mut client, connection) =
        hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(stream))
            .await
            .unwrap();
    let serving = tokio::spawn(connection);
    let response = client
        .send_request(
            hyper::Request::post("/auth/pair")
                .header("content-type", "application/json")
                .body(http_body_util::Full::new(bytes::Bytes::from(request)))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), hyper::StatusCode::OK);
    use http_body_util::BodyExt;
    let paired: serde_json::Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    drop(client);
    serving.await.unwrap().unwrap();
    let id = paired["deviceId"].as_str().unwrap();
    let listed = daemon.cli(&["devices", "list"]);
    assert_exit(&listed, 0);
    let listed = stdout(&listed);
    let header = "id  name  kind  created  last seen  expires";
    assert_eq!(listed.lines().next(), Some(header));
    assert!(listed.contains(&format!("{id}  CLI phone  mobile  ")));
    assert!(!listed.contains(paired["deviceToken"].as_str().unwrap()));
    assert_exit(&daemon.cli(&["devices", "revoke", id]), 0);
    let listed = daemon.cli(&["devices", "list"]);
    assert_exit(&listed, 0);
    assert_eq!(stdout(&listed), format!("{header}\n"));
    let missing = daemon.cli(&["devices", "revoke", id]);
    assert_exit(&missing, 1);
    assert!(stderr(&missing).contains("unknown device"));
    let raw = daemon.cli(&["api", "call", "auth.devices.list"]);
    assert_exit(&raw, 0);
    assert_eq!(json_line(&raw), json!({"devices":[]}));
}

#[test]
fn selectors_and_devices_usage_exit_2() {
    let daemon = Daemon::new(DaemonOptions::default());
    for args in [
        vec!["pair"],
        vec!["pair", "--url", "https://example.test", "--tailscale"],
        vec!["pair", "--url"],
        vec!["devices"],
        vec!["devices", "revoke"],
    ] {
        assert_exit(&daemon.cli(&args), 2);
    }
}
