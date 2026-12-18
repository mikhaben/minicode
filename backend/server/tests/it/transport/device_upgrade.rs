use minicode_client::{Admission, Client, ConnectError, Endpoint};
use minicode_protocol::auth::{AuthDevicesRevoke, DeviceRevokeParams};
use minicode_protocol::{ByeReason, DEVICE_UPGRADE};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio_tungstenite::tungstenite::Error;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderName, HeaderValue, StatusCode};

use super::auth::{AuthHost, daemon_pair, device_raw, token_ticket};
use super::{Raw, options};
use crate::client::SchemaCheck;
use crate::support::daemon::{Daemon, DaemonOptions};
use crate::support::logs::Captured;

const UNPAIRED_TOKEN: &str = "UNPAIREDTOKEN-9c41-synthetic";
const IDLE_PAST_EXPIRY_MS: i64 = 1000 + 91 * 24 * 60 * 60 * 1000;

fn bearer(token: &str) -> String {
    format!("Bearer {token}")
}

fn token_headers(authorization: &str) -> [(&str, &str); 2] {
    [
        ("Sec-WebSocket-Protocol", "minicode.1"),
        ("Authorization", authorization),
    ]
}

async fn token_upgrade(port: u16, headers: &[(&str, &str)]) -> Result<Raw, StatusCode> {
    let mut request = format!("ws://127.0.0.1:{port}/ws")
        .into_client_request()
        .unwrap();
    for (name, value) in headers {
        request.headers_mut().insert(
            HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    let stream: Box<dyn super::Io> = Box::new(
        tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap(),
    );
    match tokio_tungstenite::client_async(request, stream).await {
        Ok((ws, response)) => {
            assert_eq!(
                response.headers().get("Sec-WebSocket-Protocol").unwrap(),
                "minicode.1"
            );
            Ok(Raw {
                ws,
                parts: minicode_protocol::parts::Reassembler::new(),
            })
        }
        Err(Error::Http(response)) => {
            assert_eq!(
                response.headers().get("connection").unwrap(),
                "close",
                "{response:?}"
            );
            assert!(
                response.body().as_ref().is_none_or(Vec::is_empty),
                "{response:?}"
            );
            Err(response.status())
        }
        Err(other) => panic!("upgrade failed: {other}"),
    }
}

#[tokio::test]
async fn a_token_upgrade_binds_its_device_from_any_origin_and_each_refusal_names_its_reason() {
    let captured = Captured::install();
    let host = AuthHost::start().await;
    let paired = host.pair().await;
    let authorization = bearer(&paired.device_token);
    for (id, origin) in [
        ("token-native", None),
        ("token-foreign", Some("https://evil.example")),
    ] {
        let mut headers = token_headers(&authorization).to_vec();
        if let Some(origin) = origin {
            headers.push(("Origin", origin));
        }
        let mut raw = token_upgrade(host.port, &headers).await.unwrap();
        let connection_id = raw.hello(id).await.connection_id.unwrap();
        let opened = captured
            .wait_for("connection.opened", |record| {
                record["connection_id"] == connection_id.as_str()
            })
            .await;
        assert_eq!(opened["device_id"], paired.device_id.as_str());
    }

    let ticket = token_ticket(host.port, &paired.device_token).await;
    let both = format!("minicode.1, ticket.{}", ticket.ticket);
    let unpaired = bearer(UNPAIRED_TOKEN);
    let cookie = format!("minicode-device={}", paired.device_token);
    let same_origin = format!("http://127.0.0.1:{}", host.port);
    let refusals = [
        (token_headers(&unpaired).to_vec(), 401, "token_invalid"),
        (
            token_headers("Basic synthetic").to_vec(),
            401,
            "token_invalid",
        ),
        (
            vec![
                ("Sec-WebSocket-Protocol", both.as_str()),
                ("Authorization", authorization.as_str()),
            ],
            401,
            "ticket_with_token",
        ),
        (
            vec![
                ("Sec-WebSocket-Protocol", "other.1"),
                ("Authorization", authorization.as_str()),
            ],
            403,
            "subprotocol_missing",
        ),
        (
            vec![
                ("Sec-WebSocket-Protocol", "minicode.1"),
                ("Cookie", cookie.as_str()),
                ("Origin", same_origin.as_str()),
            ],
            401,
            "ticket_missing",
        ),
    ];
    for (headers, status, reason) in refusals {
        assert_eq!(
            token_upgrade(host.port, &headers).await.err(),
            Some(StatusCode::from_u16(status).unwrap()),
            "{reason}"
        );
        let record = captured
            .wait_for("connection.refused", |record| {
                record["reason"] == reason && record["status"] == status
            })
            .await;
        assert_eq!(record["via"], "webview");
    }

    let mut ticketed = device_raw(host.port, &ticket.ticket, None).await;
    ticketed.hello("ticket-after-refusals").await;
    drop(ticketed);

    let text = captured.text();
    for token in [paired.device_token.as_str(), UNPAIRED_TOKEN] {
        assert!(!text.contains(token), "a token reached a record");
    }
    host.finish().await;
}

#[tokio::test]
async fn a_token_upgrade_past_ninety_idle_days_is_refused_and_deletes_the_device() {
    let captured = Captured::install();
    let host = AuthHost::start().await;
    let paired = host.pair().await;
    host.clock.set_ms(IDLE_PAST_EXPIRY_MS);
    let authorization = bearer(&paired.device_token);
    assert_eq!(
        token_upgrade(host.port, &token_headers(&authorization))
            .await
            .err(),
        Some(StatusCode::UNAUTHORIZED)
    );
    captured
        .wait_for("connection.refused", |record| {
            record["reason"] == "device_expired"
        })
        .await;
    let count: i64 = host
        .store
        .read(|conn| Ok(conn.query_row("SELECT count(*) FROM devices", [], |row| row.get(0))?))
        .await
        .unwrap();
    assert_eq!(count, 0);
    assert_eq!(
        token_upgrade(host.port, &token_headers(&authorization))
            .await
            .err(),
        Some(StatusCode::UNAUTHORIZED)
    );
    captured
        .wait_for("connection.refused", |record| {
            record["reason"] == "token_invalid"
        })
        .await;
    host.finish().await;
}

#[tokio::test]
async fn a_token_reconnect_replaces_either_admission_and_revoking_the_device_closes_it() {
    let host = AuthHost::start().await;
    let paired = host.pair().await;
    let authorization = bearer(&paired.device_token);
    let ticket = token_ticket(host.port, &paired.device_token).await;
    let mut ticketed = device_raw(host.port, &ticket.ticket, None).await;
    ticketed.hello("one-device").await;
    let mut first = token_upgrade(host.port, &token_headers(&authorization))
        .await
        .unwrap();
    first.hello("one-device").await;
    let (reason, _, code) = ticketed.bye().await;
    assert_eq!((reason, code), (ByeReason::Replaced, Some(4410)));
    let mut second = token_upgrade(host.port, &token_headers(&authorization))
        .await
        .unwrap();
    second.hello("one-device").await;
    let (reason, _, code) = first.bye().await;
    assert_eq!((reason, code), (ByeReason::Replaced, Some(4410)));

    host.admin
        .call::<AuthDevicesRevoke>(DeviceRevokeParams {
            device_id: paired.device_id.clone(),
        })
        .await
        .unwrap();
    let (reason, _, code) = second.bye().await;
    assert_eq!((reason, code), (ByeReason::Revoked, Some(4401)));
    assert_eq!(
        token_upgrade(host.port, &token_headers(&authorization))
            .await
            .err(),
        Some(StatusCode::UNAUTHORIZED)
    );
    drop((ticketed, first, second));
    host.finish().await;
}

#[tokio::test]
async fn the_daemon_advertises_device_upgrade_and_no_token_form_reaches_its_log() {
    let daemon = Daemon::start(DaemonOptions {
        env: vec![("MINICODE_LOG".to_owned(), "trace".to_owned())],
    });
    let port = daemon.endpoint().port;
    let paired = daemon_pair(&daemon).await;
    let authorization = bearer(&paired.device_token);
    let mut raw = token_upgrade(port, &token_headers(&authorization))
        .await
        .unwrap();
    let welcome = raw.hello("token-privacy").await;
    assert!(
        welcome
            .capabilities
            .iter()
            .any(|capability| capability == DEVICE_UPGRADE),
        "{:?}",
        welcome.capabilities
    );
    raw.send(&super::req(1, "backend.describe", json!({}), None))
        .await;
    let described = raw.res(1).await.0.unwrap();
    assert!(
        described["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|capability| capability == DEVICE_UPGRADE),
        "{described}"
    );
    let unpaired = bearer(UNPAIRED_TOKEN);
    assert_eq!(
        token_upgrade(port, &token_headers(&unpaired)).await.err(),
        Some(StatusCode::UNAUTHORIZED)
    );
    drop(raw);
    let daemon = tokio::task::spawn_blocking(move || {
        let mut daemon = daemon;
        daemon.stop();
        daemon
    })
    .await
    .unwrap();

    let records = crate::support::logs::read_folder(&daemon.data("logs"));
    assert!(
        crate::support::logs::of(&records, "connection.opened")
            .iter()
            .any(|record| record["device_id"] == paired.device_id.as_str()),
        "no token connection was recorded"
    );
    assert!(
        crate::support::logs::of(&records, "connection.refused")
            .iter()
            .any(|record| record["reason"] == "token_invalid"),
        "the refused token upgrade was not recorded"
    );
    let mut log = String::new();
    for entry in std::fs::read_dir(daemon.data("logs")).unwrap() {
        log.push_str(&std::fs::read_to_string(entry.unwrap().path()).unwrap());
    }
    for token in [paired.device_token.as_str(), UNPAIRED_TOKEN] {
        for form in [
            token.to_owned(),
            hex::encode(Sha256::digest(token.as_bytes())),
            hex::encode(token.as_bytes()),
        ] {
            assert!(!log.contains(&form), "host.log holds {form}");
        }
    }
}

#[tokio::test]
async fn the_rust_client_is_admitted_by_its_device_token_without_asking_for_a_ticket() {
    let captured = Captured::install();
    let host = AuthHost::start().await;
    let paired = host.pair().await;
    let endpoint = |token: &str| Endpoint::Webview {
        port: host.port,
        admission: Admission::DeviceToken(token.to_owned()),
        origin: "tauri://localhost".to_owned(),
    };
    let check = SchemaCheck::default();
    let client = Client::connect(
        endpoint(&paired.device_token),
        options("token-client", Vec::new(), &check),
    )
    .await
    .unwrap();
    let connection_id = client.welcome().connection_id.clone().unwrap();
    let opened = captured
        .wait_for("connection.opened", |record| {
            record["connection_id"] == connection_id.as_str()
        })
        .await;
    assert_eq!(opened["device_id"], paired.device_id.as_str());
    assert!(
        captured.of("auth.ticket.completed").is_empty(),
        "the client asked for a ticket"
    );
    let refused = Client::connect(
        endpoint(UNPAIRED_TOKEN),
        options("unpaired-client", Vec::new(), &check),
    )
    .await;
    assert!(
        matches!(&refused, Err(ConnectError::Io(message)) if message.contains("401")),
        "an unknown token must be refused with 401"
    );
    client.close();
    drop(client);
    host.finish().await;
}
