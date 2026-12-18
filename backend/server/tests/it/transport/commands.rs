use std::sync::{Arc, Mutex};
use std::time::Duration;

use minicode_kernel::CommandId;
use minicode_kernel::error::ErrorCode;
use minicode_kernel::error::LimitInfo;
use minicode_protocol::ClientFrame;
use serde_json::json;
use tokio::time::Instant;

use super::{Server, Setup, StubGateway, code, req};
use crate::client::SchemaCheck;
use crate::support::test_module::{Effect, Record, TestEffect, TestModule, TestRecord};

#[tokio::test]
async fn commands_in_one_write_are_admitted_in_order() {
    let server = Server::start().await;
    let mut raw = server.raw().await;
    raw.hello("lane").await;
    raw.feed(&req(1, "test.gate", json!({ "label": "a" }), Some("cmd-a")))
        .await;
    raw.feed(&req(
        2,
        "test.record",
        json!({ "label": "b" }),
        Some("cmd-b"),
    ))
    .await;
    raw.feed(&req(3, "test.echo", json!({ "word": "beside" }), None))
        .await;
    futures::SinkExt::flush(&mut raw.ws).await.unwrap();

    let (echoed, _) = raw.res(3).await;
    assert_eq!(echoed.unwrap(), json!({ "word": "beside" }));
    server.module.logged("gate:a:held").await;
    assert_eq!(server.module.log(), ["gate:a:held"]);

    server.module.release("a");
    let (first, _) = raw.res(1).await;
    assert_eq!(first.unwrap(), json!({ "label": "a" }));
    let (second, _) = raw.res(2).await;
    assert_eq!(second.unwrap(), json!({ "label": "b" }));
    assert_eq!(
        server.module.log(),
        ["gate:a:held", "gate:a:admitted", "record:b"]
    );
}

#[tokio::test]
async fn a_300s_effect_does_not_hold_the_lane() {
    let server = Server::start().await;
    let check = SchemaCheck::default();
    let client = server.client("approvals", &check).await;
    tokio::time::pause();
    let start = Instant::now();
    let update = client.command::<TestEffect>(
        CommandId("update".to_owned()),
        Effect {
            label: "update".to_owned(),
            sleep_secs: Some(300),
        },
    );
    let approve = client.command::<TestRecord>(
        CommandId("approve".to_owned()),
        Record {
            label: "approve".to_owned(),
            fail: false,
        },
    );
    tokio::pin!(update);
    let approved = tokio::select! {
        biased;
        _ = &mut update => panic!("the 300 s effect answered before the approval"),
        approved = approve => approved.unwrap(),
    };
    assert_eq!(approved.label, "approve");

    let updated = update.await.unwrap();
    assert_eq!(updated.label, "update");
    assert!(
        start.elapsed() >= Duration::from_secs(300),
        "{:?}",
        start.elapsed()
    );
    check.assert_clean();
}

#[tokio::test]
async fn a_command_needs_an_id_and_a_failed_admission_frees_the_lane() {
    let server = Server::start().await;
    let mut raw = server.raw().await;
    raw.hello("refusals").await;
    raw.send(&req(1, "test.record", json!({ "label": "a" }), None))
        .await;
    let (answer, _) = raw.res(1).await;
    assert_eq!(
        code(&answer),
        (ErrorCode::BadRequest, Some("command_id_required"))
    );

    raw.send(&req(
        2,
        "test.record",
        json!({ "label": "b", "fail": true }),
        Some("cmd-b"),
    ))
    .await;
    let (answer, _) = raw.res(2).await;
    assert_eq!(code(&answer), (ErrorCode::Conflict, None));
    raw.send(&req(
        3,
        "test.record",
        json!({ "label": "c" }),
        Some("cmd-c"),
    ))
    .await;
    let (answer, _) = raw.res(3).await;
    assert_eq!(answer.unwrap(), json!({ "label": "c" }));
    assert_eq!(server.module.log(), ["record:b:refused", "record:c"]);
}

#[tokio::test]
async fn a_command_id_is_not_blank_has_no_nul_and_fits_128_characters() {
    let server = Server::start().await;
    let mut raw = server.raw().await;
    raw.hello("ids").await;
    for (id, bad) in [(1, " \t"), (2, "a\0b")] {
        raw.send(&req(
            id,
            "test.record",
            json!({ "label": "bad" }),
            Some(bad),
        ))
        .await;
        let (answer, _) = raw.res(id).await;
        assert_eq!(
            code(&answer),
            (ErrorCode::BadRequest, Some("command_id_invalid"))
        );
    }

    let long = "é".repeat(129);
    raw.send(&req(
        3,
        "test.record",
        json!({ "label": "long" }),
        Some(&long),
    ))
    .await;
    let error = raw.res(3).await.0.unwrap_err();
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert_eq!(
        error.limit.map(|limit| *limit),
        Some(LimitInfo {
            name: "command_id_chars".to_owned(),
            max: 128,
            actual: 129,
        })
    );
    assert!(
        error
            .message
            .ends_with("command_id_chars=128, asked for 129"),
        "{}",
        error.message
    );

    let fits = "é".repeat(128);
    raw.send(&req(
        4,
        "test.record",
        json!({ "label": "fits" }),
        Some(&fits),
    ))
    .await;
    assert_eq!(raw.res(4).await.0.unwrap(), json!({ "label": "fits" }));
    assert_eq!(server.module.log(), ["record:fits"]);
}

#[tokio::test]
async fn a_queued_command_cancelled_before_its_turn_is_never_admitted() {
    let server = Server::start().await;
    let mut raw = server.raw().await;
    raw.hello("cancel-queued").await;
    raw.send(&req(1, "test.gate", json!({ "label": "a" }), Some("cmd-a")))
        .await;
    raw.send(&req(
        2,
        "test.record",
        json!({ "label": "b" }),
        Some("cmd-b"),
    ))
    .await;
    server.module.logged("gate:a:held").await;
    raw.send(&ClientFrame::Cancel { id: 2 }).await;
    let (answer, _) = raw.res(2).await;
    assert_eq!(code(&answer), (ErrorCode::Cancelled, None));
    assert!(!answer.unwrap_err().uncertain);

    server.module.release("a");
    raw.send(&req(
        3,
        "test.record",
        json!({ "label": "c" }),
        Some("cmd-c"),
    ))
    .await;
    let (answer, _) = raw.res(3).await;
    assert_eq!(answer.unwrap(), json!({ "label": "c" }));
    assert_eq!(
        server.module.log(),
        ["gate:a:held", "gate:a:admitted", "record:c"]
    );
}

#[tokio::test]
async fn a_command_cancelled_once_its_admission_started_answers_uncertain() {
    let server = Server::start().await;
    let mut raw = server.raw().await;
    raw.hello("cancel-admitting").await;
    raw.send(&req(1, "test.gate", json!({ "label": "a" }), Some("cmd-a")))
        .await;
    server.module.logged("gate:a:held").await;
    raw.send(&ClientFrame::Cancel { id: 1 }).await;
    let (answer, _) = raw.res(1).await;
    let error = answer.unwrap_err();
    assert_eq!(error.code, ErrorCode::Cancelled);
    assert!(error.uncertain);
    server.module.release("a");
    raw.send(&req(2, "test.echo", json!({ "word": "plain" }), None))
        .await;
    raw.send(&ClientFrame::Cancel { id: 2 }).await;
    let (answer, _) = raw.res(2).await;
    if let Err(error) = answer {
        assert!(!error.uncertain);
    }
}

#[tokio::test]
async fn a_closed_connection_leaves_its_effect_running() {
    let server = Server::start().await;
    let mut detached = server.clients.on_detach();
    let mut raw = server.raw().await;
    raw.hello("leaver").await;
    raw.send(&req(
        1,
        "test.effect",
        json!({ "label": "e" }),
        Some("cmd-e"),
    ))
    .await;
    server.module.logged("effect:e:admitted").await;
    drop(raw);
    tokio::time::timeout(super::WAIT, detached.recv())
        .await
        .unwrap()
        .unwrap();
    server.module.release("effect:e");
    server.module.logged("effect:e:done").await;
}

#[tokio::test]
async fn a_forwarded_command_holds_the_lane_until_its_req_is_written() {
    let module = TestModule::new();
    let gateway = Arc::new(StubGateway {
        module: module.clone(),
        cursors: Mutex::new(Vec::new()),
    });
    let server = Server::with(Setup {
        module,
        gateway: Some(gateway),
        ..Setup::default()
    })
    .await;
    let mut raw = server.raw().await;
    raw.hello("forwarder").await;
    raw.send(&ClientFrame::Req {
        id: 1,
        method: "test.record".to_owned(),
        params: json!({ "label": "far" }),
        command_id: Some("cmd-far".to_owned()),
        env: Some("env-remote".to_owned()),
        have: None,
    })
    .await;
    raw.send(&req(
        2,
        "test.record",
        json!({ "label": "near" }),
        Some("cmd-near"),
    ))
    .await;
    raw.send(&req(3, "test.echo", json!({ "word": "beside" }), None))
        .await;
    raw.res(3).await.0.unwrap();
    server.module.logged("gateway:far:writing").await;
    assert_eq!(server.module.log(), ["gateway:far:writing"]);

    server.module.release("written:far");
    let (near, before) = raw.res(2).await;
    assert_eq!(near.unwrap(), json!({ "label": "near" }));
    assert!(before.is_empty(), "{before:?}");
    assert_eq!(
        server.module.log(),
        ["gateway:far:writing", "gateway:far:written", "record:near"]
    );

    server.module.release("remote:far");
    let (far, _) = raw.res(1).await;
    assert_eq!(far.unwrap(), json!({ "label": "far" }));
}
