use super::*;

#[tokio::test]
async fn device_existence_read_failure_closes_without_revoking_pairing() {
    use crate::support::sandbox::Sandbox;
    use futures::StreamExt;
    use minicode_host::internals::auth::{AUTH_SCHEMA, DeviceStore};
    use minicode_host::transport::{Transport, TransportConfig, bind_loopback, bind_socket};
    use minicode_kernel::Clock;
    use minicode_platform::store::Store;
    use minicode_protocol::Namespace;
    use minicode_protocol::auth::{AuthPairingCreate, PairingCreateParams};
    use minicode_runtime::{Clients, Registry};
    use std::sync::Arc;
    let sandbox = Sandbox::new();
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
    let clients = Clients::new();
    let transport = Transport::new(TransportConfig {
        tcp_connections: 128,
        devices: Some(DeviceStore::new(store.clone(), Clock::system())),
        registry: Arc::new(Registry::new()),
        clients: clients.clone(),
        namespace: Namespace::Dev,
        environment_id: "read-error-env".into(),
        boot_id: "read-error-boot".into(),
        build: "read-error-test".into(),
        version: None,
        stamp: None,
        clock: Clock::system(),
        gateway: None,
        grants: None,
    });
    let shutdown = tokio_util::sync::CancellationToken::new();
    let stop = shutdown.clone();
    let serving = tokio::spawn(async move { transport.serve(unix, tcp, stop).await });
    let check = SchemaCheck::default();
    let client = minicode_client::Client::connect(
        minicode_client::Endpoint::Socket(socket),
        super::super::options("read-error-admin", vec![], &check),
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
    let answer = http(
        port,
        "POST",
        "/auth/pair",
        &[("Content-Type", "application/json")],
        &json!({"code":created.code,"device":{"name":"valid","kind":"mobile","app":"minicode"}})
            .to_string(),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    let paired: minicode_protocol::auth::PairResponse =
        serde_json::from_value(answer.body).unwrap();
    let ticket = token_ticket(port, &paired.device_token).await;
    let mut raw = device_raw(port, &ticket.ticket, None).await;
    store
        .write(|tx| {
            tx.execute_batch("ALTER TABLE devices RENAME TO devices_unavailable")?;
            Ok(())
        })
        .await
        .unwrap();
    raw.send(&super::super::hello("read-error-device")).await;
    let next = raw.ws.next().await;
    assert!(
        matches!(
            next,
            None | Some(Err(_)) | Some(Ok(tokio_tungstenite::tungstenite::Message::Close(_)))
        ),
        "storage failure must close without a permanent bye: {next:?}"
    );
    store
        .write(|tx| {
            tx.execute_batch("ALTER TABLE devices_unavailable RENAME TO devices")?;
            Ok(())
        })
        .await
        .unwrap();
    let ticket = token_ticket(port, &paired.device_token).await;
    let mut redial = device_raw(port, &ticket.ticket, None).await;
    redial.hello("read-error-device").await;
    drop(redial);
    drop(client);
    shutdown.cancel();
    serving.await.unwrap().unwrap();
    store.close().await.unwrap();
    check.assert_clean();
}

#[tokio::test]
async fn revoke_answers_before_closing_all_device_connections() {
    use crate::support::daemon::{Daemon, DaemonOptions};
    use minicode_protocol::ByeReason;
    use minicode_protocol::auth::{AuthDevicesList, AuthDevicesRevoke, DeviceRevokeParams};
    let mut daemon = Daemon::start(DaemonOptions::default());
    let paired = daemon_pair(&daemon).await;
    daemon.stop();
    daemon.restart();
    let port = daemon.endpoint().port;
    let admin = daemon.connect().await;
    let listed = admin
        .call::<AuthDevicesList>(minicode_protocol::backend::NoParams {})
        .await
        .unwrap();
    assert_eq!(listed.devices.len(), 1);
    assert_eq!(listed.devices[0].device_id, paired.device_id);
    assert_eq!(listed.devices[0].name, "phone");
    assert_eq!(
        listed.devices[0].kind,
        minicode_protocol::auth::DeviceKind::Mobile
    );
    let mut connections = Vec::new();
    for id in ["device-one", "device-two"] {
        let ticket = token_ticket(port, &paired.device_token).await;
        let mut raw = device_raw(port, &ticket.ticket, None).await;
        raw.hello(id).await;
        connections.push(raw);
    }
    let saved = token_ticket(port, &paired.device_token).await;
    let other = daemon_pair(&daemon).await;
    let ticket = token_ticket(port, &other.device_token).await;
    let mut survivor = device_raw(port, &ticket.ticket, None).await;
    survivor.hello("other-device").await;
    let ticket = token_ticket(port, &paired.device_token).await;
    let mut awaiting_hello = device_raw(port, &ticket.ticket, None).await;

    connections[0]
        .send(&super::super::req(
            1,
            "auth.devices.revoke",
            json!({"deviceId": paired.device_id}),
            None,
        ))
        .await;
    let (result, before) = connections[0].res(1).await;
    assert_eq!(result.unwrap(), json!({}));
    assert!(
        before.is_empty(),
        "revoke must answer before bye: {before:?}"
    );
    awaiting_hello
        .send(&super::super::hello("revoked-during-hello"))
        .await;
    for raw in &mut connections {
        let (reason, _, code) = raw.bye().await;
        assert_eq!((reason, code), (ByeReason::Revoked, Some(4401)));
    }
    let (reason, _, code) = awaiting_hello.bye().await;
    assert_eq!((reason, code), (ByeReason::Revoked, Some(4401)));
    assert_eq!(
        upgrade(port, "/ws", Some(ORIGIN), &offer(&saved.ticket)).await,
        StatusCode::UNAUTHORIZED
    );
    let invalid = http(
        port,
        "POST",
        "/auth/ticket",
        &[
            ("Authorization", &format!("Bearer {}", paired.device_token)),
            ("Origin", ORIGIN),
        ],
        "",
    )
    .await;
    assert_eq!(invalid.status, StatusCode::UNAUTHORIZED);
    assert_eq!(invalid.body["reason"], "invalid_device_token");
    assert_eq!(invalid.headers["access-control-allow-origin"], ORIGIN);
    let listed = admin
        .call::<AuthDevicesList>(minicode_protocol::backend::NoParams {})
        .await
        .unwrap();
    assert_eq!(listed.devices.len(), 1);
    assert_eq!(listed.devices[0].device_id, other.device_id);
    let error = admin
        .call::<AuthDevicesRevoke>(DeviceRevokeParams {
            device_id: paired.device_id,
        })
        .await
        .unwrap_err();
    let CallError::Server(error) = error else {
        panic!("expected server error");
    };
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::NotFound, Some("unknown_device"))
    );
    survivor
        .send(&super::super::req(1, "backend.describe", json!({}), None))
        .await;
    assert_eq!(
        survivor.res(1).await.0.unwrap()["environmentId"],
        other.environment_id
    );
}

const TABLET_KEY: &str = "tablet-key-0123456789A";

#[tokio::test]
async fn revoke_records_who_disconnected() {
    use crate::support::daemon::{Daemon, DaemonOptions};
    use minicode_protocol::auth::{AuthDevicesList, PairResponse};
    let daemon = Daemon::start(DaemonOptions::default());
    let port = daemon.endpoint().port;
    let admin = daemon.connect().await;
    let pair = |key: &'static str| {
        let daemon = &daemon;
        async move {
            let answer = pair_keyed(port, &daemon_code(daemon).await.code, key, Some(key)).await;
            assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
            serde_json::from_value::<PairResponse>(answer.body).unwrap()
        }
    };
    let phone = pair(PHONE_KEY).await;
    let ticket = token_ticket(port, &phone.device_token).await;
    let mut own = device_raw(port, &ticket.ticket, None).await;
    own.hello("phone-itself").await;
    own.send(&super::super::req(
        1,
        "auth.devices.revoke",
        json!({"deviceId": phone.device_id}),
        None,
    ))
    .await;
    assert_eq!(own.res(1).await.0.unwrap(), json!({}));
    let tablet = pair(TABLET_KEY).await;
    admin
        .call::<minicode_protocol::auth::AuthDevicesRevoke>(
            minicode_protocol::auth::DeviceRevokeParams {
                device_id: tablet.device_id,
            },
        )
        .await
        .unwrap();
    pair(PHONE_KEY).await;
    pair(TABLET_KEY).await;
    let devices = admin
        .call::<AuthDevicesList>(minicode_protocol::backend::NoParams {})
        .await
        .unwrap()
        .devices;
    let of = |name: &str| {
        devices
            .iter()
            .find(|device| device.name == name)
            .map(history)
            .unwrap()
    };
    assert_eq!(
        of(PHONE_KEY),
        [
            ("paired", None),
            ("disconnected", Some("device")),
            ("paired", None)
        ]
    );
    assert_eq!(
        of(TABLET_KEY),
        [
            ("paired", None),
            ("disconnected", Some("machine")),
            ("paired", None)
        ]
    );
}
