use super::*;

#[tokio::test]
async fn the_devices_topic_pushes_changes() {
    use crate::support::daemon::{Daemon, DaemonOptions};
    use minicode_client::Step;
    use minicode_protocol::auth::{AuthDevicesRevoke, AuthDevicesTopic, DeviceRevokeParams};
    use minicode_protocol::backend::NoParams;
    let daemon = Daemon::start(DaemonOptions::default());
    let admin = daemon.connect().await;
    let mut devices = admin
        .subscribe::<AuthDevicesTopic>(NoParams {})
        .await
        .unwrap();
    let Step::Snapshot { data, .. } = devices.next().await else {
        panic!("the devices topic opened with something else than a snapshot");
    };
    assert!(data.devices.is_empty());
    let paired = daemon_pair(&daemon).await;
    let Step::Event { data, .. } = devices.next().await else {
        panic!("expected the pairing");
    };
    assert_eq!(
        data.devices
            .iter()
            .map(|device| (device.device_id.as_str(), history(device)))
            .collect::<Vec<_>>(),
        [(paired.device_id.as_str(), vec![("paired", None)])]
    );
    admin
        .call::<AuthDevicesRevoke>(DeviceRevokeParams {
            device_id: paired.device_id,
        })
        .await
        .unwrap();
    let Step::Event { data, .. } = devices.next().await else {
        panic!("expected the disconnect");
    };
    assert!(data.devices.is_empty());

    let ticket = admin
        .call::<AuthTicket>(AuthTicketParams::default())
        .await
        .unwrap();
    let mut webview = device_raw(daemon.endpoint().port, &ticket.ticket, Some(ORIGIN)).await;
    webview.hello("devices-webview").await;
    webview
        .send(&super::super::req(1, "auth.devices.list", json!({}), None))
        .await;
    let error = webview.res(1).await.0.unwrap_err();
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::Forbidden, Some("socket_only"))
    );
}

#[tokio::test]
async fn pairing_codes_carry_their_qr() {
    let host = AuthHost::start().await;
    let created = host.code().await;
    let qr = created.qr.expect("the pairing code carries its QR");
    let expected = qrcode::QrCode::new(created.link.as_bytes()).unwrap();
    let size = expected.width();
    assert_eq!(usize::from(qr.size), size);
    let modules: Vec<char> = qr.modules.chars().collect();
    assert_eq!(modules.len(), size * size);
    for y in 0..size {
        for x in 0..size {
            let dark = expected[(x, y)] == qrcode::Color::Dark;
            assert_eq!(
                modules[y * size + x],
                if dark { '1' } else { '0' },
                "module ({x}, {y})"
            );
        }
    }
    assert_eq!((modules[0], modules[7]), ('1', '0'));
    host.finish().await;
}

fn topic_devices(item: &minicode_runtime::TopicItem) -> Vec<minicode_protocol::auth::DeviceView> {
    serde_json::from_value::<minicode_protocol::auth::DevicesListed>(item.data.to_value())
        .unwrap()
        .devices
}

#[tokio::test]
async fn device_activity_reaches_the_devices_topic() {
    let host = AuthHost::start().await;
    let paired = host.pair().await;
    let mut devices = host.devices.subscribe().await.unwrap();
    let first = topic_devices(&devices.borrow_and_update());
    assert_eq!(first[0].last_seen_at, 1000);
    host.clock.set_ms(1000 + 61_000);
    token_ticket(host.port, &paired.device_token).await;
    tokio::time::timeout(crate::support::test_module::WAIT, devices.changed())
        .await
        .expect("the device's activity never reached the topic")
        .unwrap();
    let seen = topic_devices(&devices.borrow_and_update());
    assert_eq!(
        (seen[0].last_seen_at, seen[0].expires_at),
        (62_000, Some(62_000 + 90 * 24 * 60 * 60 * 1000))
    );
    host.finish().await;
}

#[tokio::test]
async fn a_device_is_online_while_a_connection_it_authenticated_is_open() {
    use crate::support::test_module::WAIT;
    let host = AuthHost::start().await;
    let paired = host.pair().await;
    let mut devices = host.devices.subscribe().await.unwrap();
    assert!(!topic_devices(&devices.borrow_and_update())[0].online);
    let mut detached = host.clients.on_detach();

    let ticket = token_ticket(host.port, &paired.device_token).await;
    let mut first = device_raw(host.port, &ticket.ticket, None).await;
    first.hello("presence-one").await;
    tokio::time::timeout(WAIT, devices.changed())
        .await
        .expect("the first connection never reached the topic")
        .unwrap();
    assert!(topic_devices(&devices.borrow_and_update())[0].online);

    let ticket = token_ticket(host.port, &paired.device_token).await;
    let mut second = device_raw(host.port, &ticket.ticket, None).await;
    second.hello("presence-two").await;
    drop(first);
    let gone = tokio::time::timeout(WAIT, detached.recv())
        .await
        .expect("the first connection never detached")
        .unwrap();
    assert_eq!(gone.0, "presence-one");
    assert!(!devices.has_changed().unwrap());
    assert!(topic_devices(&devices.borrow())[0].online);

    drop(second);
    tokio::time::timeout(WAIT, devices.changed())
        .await
        .expect("the last connection's close never reached the topic")
        .unwrap();
    let listed = topic_devices(&devices.borrow_and_update());
    assert!(!listed[0].online);
    host.finish().await;
}

#[tokio::test]
async fn a_device_records_its_release_and_generation_even_when_refused() {
    use crate::support::test_module::WAIT;
    use minicode_protocol::frames::BuildStamp;
    use minicode_protocol::{ByeReason, PROTOCOL_GENERATION};
    let host = AuthHost::start().await;
    let paired = host.pair().await;
    let mut devices = host.devices.subscribe().await.unwrap();
    assert_eq!(
        topic_devices(&devices.borrow_and_update())[0].app_protocol,
        None
    );

    let ticket = token_ticket(host.port, &paired.device_token).await;
    let mut refused = device_raw(host.port, &ticket.ticket, None).await;
    refused
        .send_text(
            r#"{"t":"hello","protocol":1,"who":"renamed","client":{"version":"0.0.9","stamp":{"committedAt":5,"commit":"1111111","dirty":true}}}"#,
        )
        .await;
    let (reason, _, code) = refused.bye().await;
    assert_eq!((reason, code), (ByeReason::ProtocolMismatch, Some(4426)));
    tokio::time::timeout(WAIT, devices.changed())
        .await
        .expect("the refused hello never reached the topic")
        .unwrap();
    let listed = topic_devices(&devices.borrow_and_update());
    assert_eq!(
        (
            listed[0].app_protocol,
            listed[0].app_version.as_deref(),
            listed[0].app_stamp.clone()
        ),
        (
            Some(1),
            Some("0.0.9"),
            Some(BuildStamp {
                committed_at: 5,
                commit: "1111111".to_owned(),
                dirty: true
            })
        )
    );

    let ticket = token_ticket(host.port, &paired.device_token).await;
    let mut unreadable = device_raw(host.port, &ticket.ticket, None).await;
    let long = "x".repeat(65);
    unreadable
        .send_text(&format!(
            r#"{{"t":"hello","protocol":1,"client":{{"version":"{long}","stamp":"not a stamp"}}}}"#
        ))
        .await;
    unreadable.bye().await;
    tokio::time::timeout(WAIT, devices.changed())
        .await
        .expect("the second refused hello never reached the topic")
        .unwrap();
    let listed = topic_devices(&devices.borrow_and_update());
    assert_eq!(
        (
            listed[0].app_protocol,
            listed[0].app_version.as_deref(),
            listed[0].app_stamp.clone()
        ),
        (Some(1), None, None)
    );

    let ticket = token_ticket(host.port, &paired.device_token).await;
    let mut updated = device_raw(host.port, &ticket.ticket, None).await;
    updated
        .send_text(&format!(
            r#"{{"t":"hello","protocol":{PROTOCOL_GENERATION},"client":{{"id":"updated-app","kind":"desktop","name":"raw","app":"minicode","version":"0.2.0"}}}}"#
        ))
        .await;
    assert!(matches!(
        updated.frame().await,
        minicode_protocol::ServerFrame::Welcome(_)
    ));
    let current = tokio::time::timeout(WAIT, async {
        loop {
            let listed = topic_devices(&devices.borrow_and_update());
            if listed[0].online {
                return listed;
            }
            devices.changed().await.unwrap();
        }
    })
    .await
    .expect("the accepted hello never reached the topic");
    assert_eq!(
        (
            current[0].app_protocol,
            current[0].app_version.as_deref(),
            current[0].app_stamp.clone()
        ),
        (Some(PROTOCOL_GENERATION), Some("0.2.0"), None)
    );
    drop(updated);
    host.finish().await;
}

#[tokio::test(start_paused = true)]
async fn a_device_expiry_reaches_the_devices_topic_on_time() {
    use minicode_host::internals::auth::{AUTH_SCHEMA, DeviceStore};
    let sandbox = crate::support::sandbox::Sandbox::new();
    let store = minicode_platform::store::Store::open(
        &sandbox.root().join("devices.sqlite"),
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
    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO devices (id, name, kind, token_hash, created_at, last_seen_at, \
                 identity_at, app) VALUES ('d1', 'phone', 'mobile', x'00', 1000, 1000, 1000, \
                 'minicode')",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let clock = ManualClock::new(1000);
    let devices = DeviceStore::new(store.clone(), clock.clock());
    let mut topic = devices.subscribe().await.unwrap();
    assert_eq!(topic_devices(&topic.borrow_and_update()).len(), 1);
    let stop = tokio_util::sync::CancellationToken::new();
    let job = tokio::spawn({
        let devices = devices.clone();
        let stop = stop.clone();
        async move { devices.expire_on_time(stop).await }
    });
    clock.set_ms(1000 + 90 * 24 * 60 * 60 * 1000);
    topic.changed().await.unwrap();
    assert!(topic_devices(&topic.borrow_and_update()).is_empty());
    stop.cancel();
    job.await.unwrap();
    store.close().await.unwrap();
}

async fn update_refused(
    host: &AuthHost,
    params: minicode_protocol::auth::DeviceUpdateParams,
) -> minicode_kernel::error::BackendError {
    let error = host
        .admin
        .call::<minicode_protocol::auth::AuthDevicesUpdate>(params)
        .await
        .unwrap_err();
    let CallError::Server(error) = error else {
        panic!("expected a server error, got {error:?}");
    };
    error
}

#[tokio::test]
async fn the_owner_renames_any_device_and_the_topic_carries_it() {
    use crate::support::test_module::WAIT;
    use minicode_protocol::auth::{
        AuthDevicesList, AuthDevicesUpdate, DeviceIdentity, DeviceUpdateParams,
    };
    let host = AuthHost::start().await;
    let phone = host.pair().await;
    let tablet = host.pair().await;
    let mut devices = host.devices.subscribe().await.unwrap();
    devices.borrow_and_update();

    let saved = host
        .admin
        .call::<AuthDevicesUpdate>(DeviceUpdateParams {
            device_id: phone.device_id.clone(),
            name: Some("  Robin's iPhone  ".into()),
            icon: Some("phone-2".into()),
        })
        .await
        .unwrap();
    assert_eq!(
        saved,
        DeviceIdentity {
            name: "Robin's iPhone".into(),
            icon: Some("phone-2".into()),
            updated_at: 1000,
        }
    );
    tokio::time::timeout(WAIT, devices.changed())
        .await
        .expect("the update never reached the devices topic")
        .unwrap();
    let pushed = topic_devices(&devices.borrow_and_update());
    let identities = |listed: &[minicode_protocol::auth::DeviceView]| {
        listed
            .iter()
            .map(|device| {
                (
                    device.device_id.clone(),
                    (device.name.clone(), device.icon.clone()),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    assert_eq!(
        identities(&pushed),
        [
            (
                phone.device_id.clone(),
                ("Robin's iPhone".to_owned(), Some("phone-2".to_owned()))
            ),
            (tablet.device_id.clone(), ("phone".to_owned(), None)),
        ]
        .into()
    );

    let saved = host
        .admin
        .call::<AuthDevicesUpdate>(DeviceUpdateParams {
            device_id: phone.device_id.clone(),
            name: None,
            icon: Some("laptop".into()),
        })
        .await
        .unwrap();
    assert_eq!(saved.name, "Robin's iPhone");
    assert_eq!(saved.icon.as_deref(), Some("laptop"));

    let ticket = host
        .admin
        .call::<AuthTicket>(AuthTicketParams::default())
        .await
        .unwrap();
    let mut webview = device_raw(host.port, &ticket.ticket, Some(ORIGIN)).await;
    webview.hello("update-webview").await;
    webview
        .send(&super::super::req(
            1,
            "auth.devices.update",
            json!({"deviceId": tablet.device_id, "name": "iPad"}),
            None,
        ))
        .await;
    assert_eq!(
        webview.res(1).await.0.unwrap(),
        json!({"name": "iPad", "updatedAt": 1000})
    );

    let listed = host
        .admin
        .call::<AuthDevicesList>(minicode_protocol::backend::NoParams {})
        .await
        .unwrap();
    assert_eq!(
        identities(&listed.devices),
        [
            (
                phone.device_id.clone(),
                ("Robin's iPhone".to_owned(), Some("laptop".to_owned()))
            ),
            (tablet.device_id.clone(), ("iPad".to_owned(), None)),
        ]
        .into()
    );

    let error = update_refused(
        &host,
        DeviceUpdateParams {
            device_id: "no-such-device".into(),
            name: Some("ghost".into()),
            icon: None,
        },
    )
    .await;
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::NotFound, Some("unknown_device"))
    );
    drop(webview);
    host.finish().await;
}

#[tokio::test]
async fn a_paired_device_renames_only_itself() {
    use minicode_protocol::auth::AuthDevicesList;
    let host = AuthHost::start().await;
    let phone = host.pair().await;
    let other = host.pair().await;
    let ticket = token_ticket(host.port, &phone.device_token).await;
    let mut raw = device_raw(host.port, &ticket.ticket, None).await;
    raw.hello("update-self").await;

    raw.send(&super::super::req(
        1,
        "auth.devices.update",
        json!({"deviceId": phone.device_id, "name": "Kitchen phone", "icon": "phone"}),
        None,
    ))
    .await;
    assert_eq!(
        raw.res(1).await.0.unwrap(),
        json!({"name": "Kitchen phone", "icon": "phone", "updatedAt": 1000})
    );

    raw.send(&super::super::req(
        2,
        "auth.devices.update",
        json!({"deviceId": other.device_id, "name": "Hijacked"}),
        None,
    ))
    .await;
    let error = raw.res(2).await.0.unwrap_err();
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::Forbidden, Some("other_device"))
    );

    let listed = host
        .admin
        .call::<AuthDevicesList>(minicode_protocol::backend::NoParams {})
        .await
        .unwrap();
    let names = listed
        .devices
        .iter()
        .map(|device| (device.device_id.as_str(), device.name.as_str()))
        .collect::<std::collections::BTreeMap<_, _>>();
    assert_eq!(
        names,
        [
            (phone.device_id.as_str(), "Kitchen phone"),
            (other.device_id.as_str(), "phone"),
        ]
        .into()
    );
    drop(raw);
    host.finish().await;
}

#[tokio::test]
async fn device_updates_are_validated() {
    use minicode_protocol::auth::{AuthDevicesList, AuthDevicesUpdate, DeviceUpdateParams};
    let host = AuthHost::start().await;
    let phone = host.pair().await;
    let update = |name: Option<&str>, icon: Option<&str>| DeviceUpdateParams {
        device_id: phone.device_id.clone(),
        name: name.map(str::to_owned),
        icon: icon.map(str::to_owned),
    };

    for (name, icon, code, reason) in [
        (
            Some("   "),
            None,
            ErrorCode::BadRequest,
            "invalid_device_name",
        ),
        (
            Some("a\u{7}b"),
            None,
            ErrorCode::BadRequest,
            "invalid_device_name",
        ),
        (None, Some("Phone"), ErrorCode::BadRequest, "invalid_icon"),
        (None, Some(""), ErrorCode::BadRequest, "invalid_icon"),
        (
            Some("valid"),
            Some(&"x".repeat(33)),
            ErrorCode::BadRequest,
            "invalid_icon",
        ),
        (None, None, ErrorCode::BadRequest, "nothing_to_update"),
    ] {
        let error = update_refused(&host, update(name, icon)).await;
        assert_eq!(
            (error.code, error.reason.as_deref()),
            (code, Some(reason)),
            "{name:?} {icon:?}"
        );
    }
    let long = "n".repeat(65);
    let error = update_refused(&host, update(Some(&long), None)).await;
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::LimitExceeded, Some("invalid_device_name"))
    );
    assert!(
        error
            .message
            .ends_with("device_name_chars=64, asked for 65"),
        "{}",
        error.message
    );

    let listed = host
        .admin
        .call::<AuthDevicesList>(minicode_protocol::backend::NoParams {})
        .await
        .unwrap();
    assert_eq!(
        (listed.devices[0].name.as_str(), &listed.devices[0].icon),
        ("phone", &None)
    );

    let longest = format!("  {}  ", "n".repeat(64));
    let saved = host
        .admin
        .call::<AuthDevicesUpdate>(update(Some(&longest), Some(&"x".repeat(32))))
        .await
        .unwrap();
    assert_eq!(saved.name, "n".repeat(64));
    assert_eq!(saved.icon, Some("x".repeat(32)));
    host.finish().await;
}
