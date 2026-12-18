use std::sync::{Arc, Mutex};

use minicode_protocol::{ClientFrame, EndReason, ServerFrame};
use serde_json::{Value, json};

use super::{BOOT, Server, Setup, StubGateway, sub, to_env, with_have};
use crate::support::test_module::TestModule;

async fn item(raw: &mut super::Raw, id: u64) -> (Value, String) {
    match raw.frame().await {
        ServerFrame::Snap {
            id: of,
            data,
            cursor,
            ..
        }
        | ServerFrame::Evt {
            id: of,
            data,
            cursor,
            ..
        } if of == id => (data, cursor),
        other => panic!("expected an item of {id}, got {other:?}"),
    }
}

async fn end(raw: &mut super::Raw, id: u64) -> (EndReason, Option<String>) {
    match raw.frame().await {
        ServerFrame::End {
            id: of,
            reason,
            resume_cursor,
            ..
        } if of == id => (reason, resume_cursor),
        other => panic!("expected the end of {id}, got {other:?}"),
    }
}

#[tokio::test]
async fn cursor_from_another_boot() {
    let server = Server::start().await;
    let mut raw = server.raw().await;
    let welcome = raw.hello("cursors").await;
    assert_eq!(welcome.boot_id, BOOT);

    raw.send(&sub(1, "test.value", json!({}), Some("boot-0.c4")))
        .await;
    let (data, cursor) = item(&mut raw, 1).await;
    assert_eq!(data["received"], Value::Null);
    assert_eq!(cursor, format!("{BOOT}.c0"));

    raw.send(&sub(
        2,
        "test.value",
        json!({}),
        Some(&format!("{BOOT}.c4")),
    ))
    .await;
    let (data, _) = item(&mut raw, 2).await;
    assert_eq!(data["received"], "c4");

    raw.send(&sub(
        3,
        "test.stream",
        json!({ "ignoreFeatures": true }),
        Some("boot-0.17"),
    ))
    .await;
    assert_eq!(end(&mut raw, 3).await, (EndReason::Gap, None));

    raw.send(&sub(4, "test.delta", json!({}), Some("boot-0.c4")))
        .await;
    let (data, cursor) = item(&mut raw, 4).await;
    assert_eq!(data["received"], "boot-0.c4");
    assert_eq!(cursor, "d1");

    server.module.publish(json!({ "n": 5 }), "c5");
    let mut events = Vec::new();
    for _ in 0..2 {
        let ServerFrame::Evt {
            id, data, cursor, ..
        } = raw.frame().await
        else {
            panic!("expected an event");
        };
        events.push((id, data, cursor));
    }
    events.sort_by_key(|(id, _, _)| *id);
    for (id, (of, data, cursor)) in [1, 2].into_iter().zip(events) {
        assert_eq!(
            (of, data, cursor),
            (id, json!({ "n": 5 }), format!("{BOOT}.c5"))
        );
    }
}

#[tokio::test]
async fn forwarded_cursors_pass_untouched() {
    let module = TestModule::new();
    let gateway = Arc::new(StubGateway {
        module: module.clone(),
        cursors: Mutex::new(Vec::new()),
    });
    let server = Server::with(Setup {
        module,
        gateway: Some(gateway.clone()),
        ..Setup::default()
    })
    .await;
    let mut raw = server.raw().await;
    raw.hello("forwarded").await;
    let remote = |id, cursor: Option<&str>| ClientFrame::Sub {
        id,
        topic: "test.value".to_owned(),
        params: json!({}),
        cursor: cursor.map(str::to_owned),
        env: Some("env-remote".to_owned()),
        have: None,
    };
    raw.send(&remote(1, None)).await;
    let (_, cursor) = item(&mut raw, 1).await;
    assert_eq!(cursor, "remote-boot.7");
    let (_, cursor) = item(&mut raw, 1).await;
    assert_eq!(cursor, "remote-boot.8");

    raw.send(&remote(2, Some("remote-boot.7"))).await;
    item(&mut raw, 2).await;
    assert_eq!(
        *gateway.cursors.lock().unwrap(),
        [None, Some("remote-boot.7".to_owned())]
    );
}

#[tokio::test]
async fn a_subscriber_that_falls_behind_ends_overflow_and_others_keep_flowing() {
    let server = Server::start().await;
    let mut raw = server.raw().await;
    raw.hello("slow-reader").await;
    raw.send(&sub(1, "test.value", json!({}), None)).await;
    item(&mut raw, 1).await;
    raw.send(&sub(
        2,
        "test.flood",
        json!({ "refusalBytes": 17 * 1024 * 1024 }),
        None,
    ))
    .await;
    item(&mut raw, 2).await;
    server.module.logged("flood:next:1").await;
    force_flood_refusal(&mut raw, 2).await;
    server.module.logged("flood:dropped").await;

    let mut last = Some(format!("{BOOT}.f0"));
    let resume = loop {
        match raw.frame().await {
            ServerFrame::Snap { id: 2, cursor, .. } | ServerFrame::Evt { id: 2, cursor, .. } => {
                last = Some(cursor);
            }
            ServerFrame::End {
                id: 2,
                reason,
                resume_cursor,
                ..
            } => {
                assert_eq!(reason, EndReason::Overflow);
                break resume_cursor;
            }
            other => panic!("unexpected {other:?}"),
        }
    };
    assert!(last.is_some());
    assert_eq!(resume, last, "resume from the last cursor received");

    server.module.publish(json!({ "n": 1 }), "c1");
    let (data, _) = item(&mut raw, 1).await;
    assert_eq!(data, json!({ "n": 1 }));
}

#[tokio::test]
async fn overflow_end_names_limit() {
    let server = Server::start().await;
    let mut raw = server.raw().await;
    raw.hello("overflow-detail").await;
    raw.send(&sub(
        1,
        "test.flood",
        json!({ "refusalBytes": 17 * 1024 * 1024 }),
        None,
    ))
    .await;
    item(&mut raw, 1).await;
    server.module.logged("flood:next:1").await;
    force_flood_refusal(&mut raw, 1).await;
    server.module.logged("flood:dropped").await;
    loop {
        let frame = raw.frame().await;
        if let ServerFrame::End { .. } = frame {
            let value = serde_json::to_value(frame).unwrap();
            assert_eq!(value["reason"], "overflow");
            assert_eq!(value["error"]["limit"]["name"], "subscriber_bytes");
            assert_eq!(value["error"]["limit"]["max"], 16 * 1024 * 1024);
            assert!(value["error"]["limit"]["actual"].as_u64().unwrap() > 16 * 1024 * 1024);
            break;
        }
    }
}

async fn force_flood_refusal(raw: &mut super::Raw, sub: u64) {
    use futures::SinkExt;
    use minicode_protocol::binary::{self, BinaryFrame};
    use tokio_tungstenite::tungstenite::Message;
    raw.ws
        .send(Message::Binary(
            binary::encode(&BinaryFrame::TerminalInput {
                sub,
                seq: 1,
                bytes: b"!",
            })
            .into(),
        ))
        .await
        .unwrap();
}

#[tokio::test]
async fn subscriptions_are_replaced_ended_and_refused() {
    let server = Server::start().await;
    let mut raw = server.raw().await;
    raw.hello("lifecycle").await;

    raw.send(&sub(1, "test.delta", json!({}), None)).await;
    item(&mut raw, 1).await;
    raw.send(&sub(1, "test.value", json!({}), None)).await;
    let (data, _) = item(&mut raw, 1).await;
    assert_eq!(data["n"], 0);
    server.module.publish(json!({ "n": 2 }), "c2");
    assert_eq!(item(&mut raw, 1).await.0, json!({ "n": 2 }));

    raw.send(&ClientFrame::Unsub { id: 1 }).await;
    assert_eq!(end(&mut raw, 1).await, (EndReason::Unsubscribed, None));

    raw.send(&sub(2, "test.missing", json!({}), None)).await;
    assert_eq!(end(&mut raw, 2).await, (EndReason::NotFound, None));
    raw.send(&sub(3, "test.delta", json!({ "fail": "yes" }), None))
        .await;
    assert_eq!(end(&mut raw, 3).await, (EndReason::NotFound, None));
    raw.send(&sub(4, "test.delta", json!({ "fail": true }), None))
        .await;
    assert_eq!(end(&mut raw, 4).await, (EndReason::Failed, None));

    server.module.publish(json!({ "n": 3 }), "c3");
    raw.send(&super::req(
        9,
        "test.echo",
        json!({ "word": "quiet" }),
        None,
    ))
    .await;
    let (answer, before) = raw.res(9).await;
    answer.unwrap();
    assert!(before.is_empty(), "frames after unsub: {before:?}");
}

#[tokio::test]
async fn value_have_gets_digests_and_a_matching_snapshot_unchanged_while_a_sub_without_have_sees_no_new_field()
 {
    let server = Server::start().await;
    server.module.publish(json!({ "n": 1 }), "c1");
    let mut raw = server.raw().await;
    raw.hello("have").await;
    let cursor = format!("{BOOT}.c1");
    raw.send(&with_have(sub(1, "test.value", json!({}), None), ""))
        .await;
    let ServerFrame::Snap {
        id: 1,
        data,
        digest: Some(digest),
        unchanged: None,
        ..
    } = raw.frame().await
    else {
        panic!("a sub with an empty have gets the data and its digest");
    };
    assert_eq!(data, json!({ "n": 1, "received": null }));
    raw.send(&sub(2, "test.value", json!({}), None)).await;
    assert_eq!(
        raw.frame().await,
        ServerFrame::snap(2, data.clone(), cursor.clone())
    );
    raw.send(&with_have(sub(3, "test.value", json!({}), None), &digest))
        .await;
    assert_eq!(
        raw.frame().await,
        ServerFrame::Snap {
            id: 3,
            data: Value::Null,
            cursor,
            digest: Some(digest.clone()),
            unchanged: Some(true),
        }
    );

    server.module.publish(json!({ "n": 2 }), "c2");
    let mut events = std::collections::HashMap::new();
    for _ in 0..3 {
        let ServerFrame::Evt {
            id, data, digest, ..
        } = raw.frame().await
        else {
            panic!("expected an event of each subscription");
        };
        assert_eq!(data, json!({ "n": 2 }));
        events.insert(id, digest);
    }
    let changed = events[&1].clone().expect("an event of a sub with have");
    assert_ne!(changed, digest);
    assert_eq!(events[&3], Some(changed));
    assert_eq!(events[&2], None);

    raw.send(&with_have(sub(4, "test.value", json!({}), None), &digest))
        .await;
    let ServerFrame::Snap {
        data,
        digest: Some(current),
        unchanged: None,
        ..
    } = raw.frame().await
    else {
        panic!("a held value that changed comes whole with its new digest");
    };
    assert_eq!(data, json!({ "n": 2, "received": null }));
    assert_ne!(current, digest);
}

#[tokio::test]
async fn delta_and_forwarded_subscriptions_ignore_have() {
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
    raw.hello("have-ignored").await;
    raw.send(&with_have(sub(1, "test.delta", json!({}), None), ""))
        .await;
    assert!(matches!(
        raw.frame().await,
        ServerFrame::Snap {
            id: 1,
            digest: None,
            unchanged: None,
            ..
        }
    ));
    let remote = to_env(sub(2, "test.value", json!({}), None), "env-remote");
    raw.send(&with_have(remote, "")).await;
    assert_eq!(
        raw.frame().await,
        ServerFrame::snap(2, json!({ "received": null }), "remote-boot.7".to_owned())
    );
}
