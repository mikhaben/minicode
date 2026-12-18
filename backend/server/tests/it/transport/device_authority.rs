use minicode_protocol::auth::{
    AuthDevicesList, AuthDevicesUpdate, DeviceIdentity, DeviceUpdateParams, PairResponse,
};
use serde_json::json;

use super::auth::{AuthHost, device_raw, hello_as, token_ticket, welcome_device};

const TEN_YEARS_MS: i64 = 10 * 365 * 24 * 60 * 60 * 1000;

#[tokio::test]
async fn every_paired_device_may_revoke_another_device() {
    let host = AuthHost::start().await;
    let phone = host.pair().await;
    let tablet = host.pair().await;
    let ticket = token_ticket(host.port, &phone.device_token).await;
    let mut raw = device_raw(host.port, &ticket.ticket, None).await;
    raw.hello("phone").await;
    raw.send(&super::req(
        1,
        "auth.devices.revoke",
        json!({"deviceId": tablet.device_id}),
        None,
    ))
    .await;
    assert_eq!(raw.res(1).await.0.unwrap(), json!({}));
    let listed = host
        .admin
        .call::<AuthDevicesList>(minicode_protocol::backend::NoParams {})
        .await
        .unwrap();
    assert_eq!(
        listed
            .devices
            .iter()
            .map(|device| device.device_id.as_str())
            .collect::<Vec<_>>(),
        [phone.device_id.as_str()]
    );
    drop(raw);
    host.finish().await;
}

#[tokio::test]
async fn an_inbound_frame_never_waits_for_the_last_seen_refresh() {
    let host = AuthHost::start().await;
    let paired = host.pair().await;
    let ticket = token_ticket(host.port, &paired.device_token).await;
    let mut raw = device_raw(host.port, &ticket.ticket, None).await;
    raw.hello("busy-writer").await;
    host.clock.set_ms(1000 + 61_000);
    let (entered, waiting) = tokio::sync::oneshot::channel();
    let (release, blocked) = std::sync::mpsc::channel::<()>();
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
    raw.send(&super::req(1, "not.a.method", json!({}), None))
        .await;
    let answered = raw.res(1).await.0;
    release.send(()).unwrap();
    writer.await.unwrap();
    assert!(answered.is_err());
    drop(raw);
    host.finish().await;
}

#[tokio::test]
async fn a_machine_rename_wins_over_a_device_stamp_from_a_clock_ahead() {
    let host = AuthHost::start().await;
    let ahead = 1000 + TEN_YEARS_MS;
    let code = host.code().await;
    let answer = super::auth::http(
        host.port,
        "POST",
        "/auth/pair",
        &[("Content-Type", "application/json")],
        &json!({"code": code.code, "device": {"name": "phone", "kind": "mobile",
            "app": "minicode", "updatedAt": ahead}})
        .to_string(),
    )
    .await;
    let phone: PairResponse = serde_json::from_value(answer.body).unwrap();
    host.clock.set_ms(2000);
    let renamed = host
        .admin
        .call::<AuthDevicesUpdate>(DeviceUpdateParams {
            device_id: phone.device_id.clone(),
            name: Some("Kitchen phone".into()),
            icon: None,
        })
        .await
        .unwrap();
    assert_eq!(renamed.updated_at, ahead);
    let mut raw = hello_as(
        host.port,
        &phone.device_token,
        "phone-ahead",
        json!({"name": "phone", "updatedAt": ahead}),
    )
    .await;
    assert_eq!(
        welcome_device(&mut raw).await.map(|device| device.name),
        Some("Kitchen phone".to_owned())
    );
    drop(raw);
    let mut raw = hello_as(
        host.port,
        &phone.device_token,
        "phone-later",
        json!({"name": "Robin's phone", "updatedAt": renamed.updated_at + 1}),
    )
    .await;
    assert_eq!(
        welcome_device(&mut raw).await,
        Some(DeviceIdentity {
            name: "Robin's phone".into(),
            icon: None,
            updated_at: renamed.updated_at + 1,
        })
    );
    drop(raw);
    host.finish().await;
}
