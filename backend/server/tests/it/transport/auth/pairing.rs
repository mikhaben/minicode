use super::*;

#[tokio::test]
async fn pairing_requires_exactly_one_active_selector_and_caps_codes_at_the_method() {
    use minicode_protocol::auth::{AuthPairingCreate, PairingCreateParams};
    let server = Server::start().await;
    let check = SchemaCheck::default();
    let client = server.client("selectors", &check).await;
    for params in [
        PairingCreateParams {
            base: Some("https://example.test".into()),
            tailscale: Some(true),
        },
        PairingCreateParams {
            base: None,
            tailscale: Some(false),
        },
    ] {
        let error = client.call::<AuthPairingCreate>(params).await.unwrap_err();
        let CallError::Server(error) = error else {
            panic!("server rejection expected")
        };
        assert_eq!(
            (error.code, error.reason.as_deref()),
            (ErrorCode::BadRequest, Some("pairing_base_required"))
        );
    }
    for _ in 0..8 {
        client
            .call::<AuthPairingCreate>(PairingCreateParams {
                base: Some("https://example.test".into()),
                tailscale: None,
            })
            .await
            .unwrap();
    }
    let error = client
        .call::<AuthPairingCreate>(PairingCreateParams {
            base: Some("https://example.test".into()),
            tailscale: None,
        })
        .await
        .unwrap_err();
    let CallError::Server(error) = error else {
        panic!("server rejection expected")
    };
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert!(error.message.ends_with("pairing_codes=8, asked for 9"));
    assert_eq!(
        serde_json::to_value(&error).unwrap()["limit"],
        json!({"name":"pairing_codes", "max":8, "actual":9})
    );
    check.assert_clean();
}

#[test]
fn minting_sweeps_expired_tickets() {
    use minicode_host::internals::auth::{TICKET_TTL_MS, Tickets};

    let clock = ManualClock::new(0);
    let tickets = Tickets::new(clock.clock());
    let stale = tickets.mint().unwrap();
    assert_eq!(stale.expires_at, TICKET_TTL_MS);
    clock.set_ms(TICKET_TTL_MS);
    tickets.mint().unwrap();
    assert_eq!(tickets.lock().len(), 1);
    assert!(tickets.redeem(&stale.ticket).is_none());
}

#[test]
fn pairing_codes_are_single_use_expire_and_bound_outstanding() {
    use minicode_host::internals::auth::PairingCodes;
    let clock = ManualClock::new(1000);
    let codes = PairingCodes::new(clock.clock());
    let (first, expires) = codes.mint().unwrap();
    assert_eq!(expires, 301_000);
    assert!(codes.redeem(&first));
    assert!(!codes.redeem(&first));
    let (stale, _) = codes.mint().unwrap();
    for _ in 1..8 {
        codes.mint().unwrap();
    }
    let error = codes.mint().unwrap_err();
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert!(error.message.ends_with("pairing_codes=8, asked for 9"));
    clock.set_ms(expires);
    assert!(!codes.redeem(&stale));
    let (fresh, _) = codes.mint().unwrap();
    assert!(codes.redeem(&fresh));
}

#[tokio::test]
async fn pairing_create_validates_base() {
    use minicode_protocol::auth::{AuthPairingCreate, PairingCreateParams};
    let server = Server::start().await;
    let check = SchemaCheck::default();
    let client = server.client("pairing-admin", &check).await;
    for base in [
        None,
        Some("http://remote.example"),
        Some("https://example.com/path"),
        Some("https://example.com/.."),
        Some("https://user@example.com"),
        Some("https://example.com?query"),
        Some("https://example.com#fragment"),
    ] {
        let error = client
            .call::<AuthPairingCreate>(PairingCreateParams {
                base: base.map(str::to_owned),
                tailscale: None,
            })
            .await
            .unwrap_err();
        let CallError::Server(error) = error else {
            panic!("expected server rejection");
        };
        assert_eq!(error.code, ErrorCode::BadRequest);
        assert_eq!(
            error.reason.as_deref(),
            Some(if base.is_none() {
                "pairing_base_required"
            } else {
                "pairing_base_insecure"
            })
        );
    }
    let created = client
        .call::<AuthPairingCreate>(PairingCreateParams {
            base: Some("https://example.com".into()),
            tailscale: None,
        })
        .await
        .unwrap();
    assert_eq!(
        created.link,
        format!("https://example.com/pair#code={}", created.code)
    );
    check.assert_clean();
}

#[tokio::test]
async fn expired_pairing_code_is_401_over_http() {
    use crate::support::sandbox::Sandbox;
    use minicode_host::internals::auth::{AUTH_SCHEMA, DeviceStore};
    use minicode_host::transport::{Transport, TransportConfig, bind_loopback, bind_socket};
    use minicode_platform::store::Store;
    use minicode_protocol::Namespace;
    use minicode_protocol::auth::{AuthPairingCreate, PairingCreateParams};
    use minicode_runtime::{Clients, Registry};
    use std::sync::Arc;
    let sandbox = Sandbox::new();
    let clock = ManualClock::new(1000);
    let store = Store::open(
        &sandbox.root().join("auth.sqlite"),
        &[
            minicode_platform::store::ModuleSchema {
                id: "auth",
                schema: AUTH_SCHEMA,
                migrations: &[],
            },
            minicode_platform::store::ModuleSchema {
                id: "backend",
                schema: minicode_runtime::backend::SCHEMA,
                migrations: &[],
            },
        ],
    )
    .unwrap();
    let socket = sandbox.root().join("auth.sock");
    let unix = bind_socket(&socket).unwrap();
    let tcp = bind_loopback(0).await.unwrap();
    let port = tcp.local_addr().unwrap().port();
    let transport = Transport::new(TransportConfig {
        tcp_connections: 128,
        devices: Some(DeviceStore::new(store.clone(), clock.clock())),
        registry: Arc::new(Registry::new()),
        clients: Clients::new(),
        namespace: Namespace::Dev,
        environment_id: "expiry-env".into(),
        boot_id: "expiry-boot".into(),
        build: "expiry-test".into(),
        version: None,
        stamp: None,
        clock: clock.clock(),
        gateway: None,
        grants: None,
    });
    let shutdown = tokio_util::sync::CancellationToken::new();
    let stop = shutdown.clone();
    let serving = tokio::spawn(async move { transport.serve(unix, tcp, stop).await });
    let check = SchemaCheck::default();
    let client = minicode_client::Client::connect(
        minicode_client::Endpoint::Socket(socket),
        super::super::options("expiry-admin", vec![], &check),
    )
    .await
    .unwrap();
    let created = client
        .call::<AuthPairingCreate>(PairingCreateParams {
            base: Some(format!("http://127.0.0.1:{port}")),
            tailscale: None,
        })
        .await
        .unwrap();
    clock.set_ms(created.expires_at);
    let body =
        json!({"code":created.code,"device":{"name":"expired","kind":"mobile","app":"minicode"}})
            .to_string();
    let answer = http(
        port,
        "POST",
        "/auth/pair",
        &[("Content-Type", "application/json")],
        &body,
    )
    .await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.body["reason"], "invalid_pairing_code");
    let rows: i64 = store
        .read(|conn| Ok(conn.query_row("SELECT count(*) FROM devices", [], |row| row.get(0))?))
        .await
        .unwrap();
    assert_eq!(rows, 0);
    drop(client);
    shutdown.cancel();
    serving.await.unwrap().unwrap();
    store.close().await.unwrap();
    check.assert_clean();
}

#[tokio::test]
async fn a_device_key_continues_its_history() {
    use minicode_protocol::auth::AuthDevicesList;
    let host = AuthHost::start().await;
    let list = || {
        host.admin
            .call::<AuthDevicesList>(minicode_protocol::backend::NoParams {})
    };

    let code = host.code().await.code;
    for key in ["too-short", "phone key with spaces 0123", &"k".repeat(65)] {
        let refused = pair_keyed(host.port, &code, "phone", Some(key)).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{key}");
        assert_eq!(refused.body["reason"], "invalid_device_key", "{key}");
    }
    let first = pair_keyed(host.port, &code, "phone", Some(PHONE_KEY)).await;
    assert_eq!(first.status, StatusCode::OK, "the refusals spent the code");
    host.clock.set_ms(2000);
    let second = pair_keyed(
        host.port,
        &host.code().await.code,
        "phone 2",
        Some(PHONE_KEY),
    )
    .await;
    assert_eq!(second.status, StatusCode::OK);
    for name in ["keyless one", "keyless two"] {
        let answer = pair_keyed(host.port, &host.code().await.code, name, None).await;
        assert_eq!(answer.status, StatusCode::OK);
    }
    let devices = list().await.unwrap().devices;
    assert_eq!(devices.len(), 3);
    let phone = devices
        .iter()
        .find(|device| device.name == "phone 2")
        .unwrap();
    assert_eq!(phone.device_id, second.body["deviceId"].as_str().unwrap());
    assert_eq!(history(phone), [("paired", None), ("paired", None)]);
    assert_eq!(
        phone
            .history
            .iter()
            .map(|event| event.at)
            .collect::<Vec<_>>(),
        [2000, 1000]
    );
    assert_eq!(
        phone.expires_at,
        Some(phone.last_seen_at + 90 * 24 * 60 * 60 * 1000)
    );
    for keyless in devices.iter().filter(|device| device.name != "phone 2") {
        assert_eq!(history(keyless), [("paired", None)]);
    }

    host.clock.set_ms(2000 + 91 * 24 * 60 * 60 * 1000);
    assert!(list().await.unwrap().devices.is_empty());
    let back = pair_keyed(host.port, &host.code().await.code, "phone", Some(PHONE_KEY)).await;
    assert_eq!(back.status, StatusCode::OK);
    let devices = list().await.unwrap().devices;
    assert_eq!(
        history(&devices[0]),
        [
            ("paired", None),
            ("expired", None),
            ("paired", None),
            ("paired", None)
        ]
    );
    host.finish().await;
}

#[tokio::test]
async fn re_pairing_revokes_the_displaced_socket_and_ticket() {
    use crate::support::daemon::{Daemon, DaemonOptions};
    use minicode_protocol::ByeReason;
    use minicode_protocol::auth::PairResponse;
    let daemon = Daemon::start(DaemonOptions::default());
    let port = daemon.endpoint().port;
    let pair = |code: String| async move {
        let answer = pair_keyed(port, &code, "phone", Some(PHONE_KEY)).await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
        serde_json::from_value::<PairResponse>(answer.body).unwrap()
    };
    let old = pair(daemon_code(&daemon).await.code).await;
    let ticket = token_ticket(port, &old.device_token).await;
    let mut socket = device_raw(port, &ticket.ticket, None).await;
    socket.hello("old-phone").await;
    let unspent = token_ticket(port, &old.device_token).await;

    let new = pair(daemon_code(&daemon).await.code).await;
    assert_ne!(new.device_id, old.device_id);
    let (reason, _, code) = socket.bye().await;
    assert_eq!((reason, code), (ByeReason::Revoked, Some(4401)));
    assert_eq!(
        upgrade(port, "/ws", Some(ORIGIN), &offer(&unspent.ticket)).await,
        StatusCode::UNAUTHORIZED
    );
    let refused = http(
        port,
        "POST",
        "/auth/ticket",
        &[("Authorization", &format!("Bearer {}", old.device_token))],
        "",
    )
    .await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED);
    assert_eq!(refused.body["reason"], "invalid_device_token");
    let ticket = token_ticket(port, &new.device_token).await;
    let mut fresh = device_raw(port, &ticket.ticket, None).await;
    fresh.hello("new-phone").await;
    fresh
        .send(&super::super::req(1, "backend.ping", json!({}), None))
        .await;
    assert_eq!(fresh.res(1).await.0.unwrap(), json!({}));
}

#[tokio::test]
async fn pairing_carries_both_identities() {
    let host = AuthHost::start().await;
    let code = host.code().await;
    let device = json!({"name": "Robin's iPhone", "kind": "mobile", "app": "minicode", "icon": "phone-2", "updatedAt": 500});
    let answer = http(
        host.port,
        "POST",
        "/auth/pair",
        &[("Content-Type", "application/json")],
        &json!({"code": code.code, "device": device}).to_string(),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let paired: minicode_protocol::auth::PairResponse =
        serde_json::from_value(answer.body).unwrap();
    assert_eq!(
        (paired.host_name.as_str(), paired.name, paired.icon),
        (minicode_platform::host_name().as_str(), None, None)
    );
    let mut raw = hello_as(host.port, &paired.device_token, "paired-phone", json!(null)).await;
    assert_eq!(
        welcome_device(&mut raw).await,
        Some(minicode_protocol::auth::DeviceIdentity {
            name: "Robin's iPhone".into(),
            icon: Some("phone-2".into()),
            updated_at: 500,
        })
    );
    drop(raw);

    host.store
        .write(|tx| {
            tx.execute(
                "INSERT INTO metadata (key, value) VALUES ('name', 'Studio'), ('icon', 'desktop')",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let named = host.pair().await;
    assert_eq!(
        (named.name.as_deref(), named.icon.as_deref()),
        (Some("Studio"), Some("desktop"))
    );
    host.finish().await;
}

#[tokio::test]
async fn hello_keeps_the_newer_device_identity_and_welcome_answers_it() {
    use minicode_protocol::auth::{
        AuthDevicesList, AuthDevicesUpdate, DeviceIdentity, DeviceUpdateParams,
    };
    let host = AuthHost::start().await;
    let phone = host.pair().await;
    let named = |name: &str, icon: Option<&str>, at: i64| DeviceIdentity {
        name: name.into(),
        icon: icon.map(str::to_owned),
        updated_at: at,
    };

    let mut raw = hello_as(
        host.port,
        &phone.device_token,
        "phone-1",
        json!({"name": "Old", "updatedAt": 400}),
    )
    .await;
    assert_eq!(
        welcome_device(&mut raw).await,
        Some(named("phone", None, 1000))
    );
    drop(raw);

    host.clock.set_ms(2000);
    host.admin
        .call::<AuthDevicesUpdate>(DeviceUpdateParams {
            device_id: phone.device_id.clone(),
            name: Some("Kitchen phone".into()),
            icon: Some("phone".into()),
        })
        .await
        .unwrap();
    let mut raw = hello_as(
        host.port,
        &phone.device_token,
        "phone-2",
        json!({"name": "phone", "updatedAt": 1500}),
    )
    .await;
    assert_eq!(
        welcome_device(&mut raw).await,
        Some(named("Kitchen phone", Some("phone"), 2000))
    );
    drop(raw);

    let mut raw = hello_as(
        host.port,
        &phone.device_token,
        "phone-3",
        json!({"name": " Robin's iPhone ", "icon": "phone-2", "updatedAt": 3000}),
    )
    .await;
    assert_eq!(
        welcome_device(&mut raw).await,
        Some(named("Robin's iPhone", Some("phone-2"), 3000))
    );
    let listed = host
        .admin
        .call::<AuthDevicesList>(minicode_protocol::backend::NoParams {})
        .await
        .unwrap();
    assert_eq!(
        listed
            .devices
            .iter()
            .map(|device| (device.name.as_str(), device.icon.as_deref()))
            .collect::<Vec<_>>(),
        [("Robin's iPhone", Some("phone-2"))]
    );
    drop(raw);
    host.finish().await;
}

#[tokio::test]
async fn a_hello_device_identity_follows_the_pairing_rules() {
    let host = AuthHost::start().await;
    let phone = host.pair().await;
    for device in [
        json!({"name": "   ", "updatedAt": 5000}),
        json!({"name": "Phone", "icon": "Not An Icon", "updatedAt": 5000}),
        json!({"name": "x".repeat(65), "updatedAt": 5000}),
    ] {
        let mut raw = hello_as(host.port, &phone.device_token, "phone-bad", device).await;
        let (reason, message, _) = raw.bye().await;
        assert_eq!(
            reason,
            minicode_protocol::ByeReason::HelloRequired,
            "{message}"
        );
        assert!(message.starts_with("client.device: "), "{message}");
    }
    host.finish().await;
}
