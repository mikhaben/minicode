use minicode_kernel::CommandId;
use minicode_kernel::ManualClock;
use minicode_kernel::error::BackendError;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::sessions::CommandReceipt;
use minicode_runtime::receipts::{RETENTION_MS, lookup, prune, record};
use minicode_sessions::command::command_signature;
use minicode_sessions::command::parse_command;
use serde_json::{Value, json};

use super::Fixture;

const START_MS: i64 = 1_760_000_000_000;

fn signature(params: Value) -> String {
    command_signature(&parse_command("sessions.send", params).unwrap())
}

fn receipt(command_id: &str) -> CommandReceipt {
    CommandReceipt {
        command_id: command_id.to_owned(),
        session_id: "s1".to_owned(),
        revision: 4,
    }
}

async fn record_at(f: &Fixture, id: &str, signature: String, now: i64) {
    let id = CommandId(id.to_owned());
    f.store
        .write(move |tx| Ok(record(tx, &id, &signature, &receipt(&id.0), now)))
        .await
        .unwrap()
        .unwrap();
}

async fn look_up(
    f: &Fixture,
    id: &str,
    signature: String,
) -> Result<Option<CommandReceipt>, BackendError> {
    let id = CommandId(id.to_owned());
    f.store
        .write(move |tx| Ok(lookup::<CommandReceipt>(tx, &id, &signature)))
        .await
        .unwrap()
}

async fn prune_at(f: &Fixture, now: i64) -> u64 {
    f.store
        .write(move |tx| Ok(prune(tx, now - RETENTION_MS)))
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn replays_same_payload() {
    let f = Fixture::new().await;
    let clock = ManualClock::new(START_MS);
    let sent = signature(json!({ "sessionId": "s1", "text": "hi", "followUp": "queue" }));
    record_at(&f, "c1", sent, clock.clock().now_ms()).await;

    let retried = signature(
        json!({ "followUp": "queue", "attachments": [], "text": "hi",
        "sessionId": "s1" }),
    );
    assert_eq!(look_up(&f, "c1", retried).await, Ok(Some(receipt("c1"))));
    assert_eq!(
        look_up(
            &f,
            "c2",
            signature(json!({ "sessionId": "s1", "text": "hi" }))
        )
        .await,
        Ok(None)
    );
}

#[tokio::test]
async fn conflicts_on_changed_payload() {
    let f = Fixture::new().await;
    let clock = ManualClock::new(START_MS);
    let sent = signature(json!({ "sessionId": "s1", "text": "hi" }));
    record_at(&f, "c1", sent, clock.clock().now_ms()).await;

    let error = look_up(
        &f,
        "c1",
        signature(json!({ "sessionId": "s1", "text": "hello" })),
    )
    .await
    .unwrap_err();
    assert_eq!(error.code, ErrorCode::Conflict);
    assert_eq!(error.reason.as_deref(), Some("command_signature_mismatch"));
}

#[tokio::test]
async fn prunes_after_30_days() {
    const THIRTY_DAYS_MS: i64 = 30 * 24 * 60 * 60 * 1000;
    let f = Fixture::new().await;
    let clock = ManualClock::new(START_MS);
    let sent = signature(json!({ "sessionId": "s1", "text": "hi" }));
    record_at(&f, "old", sent.clone(), clock.clock().now_ms()).await;
    clock.set_ms(START_MS + 1);
    record_at(&f, "newer", sent.clone(), clock.clock().now_ms()).await;

    clock.set_ms(START_MS + THIRTY_DAYS_MS);
    assert_eq!(prune_at(&f, clock.clock().now_ms()).await, 0);
    assert!(look_up(&f, "old", sent.clone()).await.unwrap().is_some());

    clock.set_ms(START_MS + THIRTY_DAYS_MS + 1);
    assert_eq!(prune_at(&f, clock.clock().now_ms()).await, 1);
    assert_eq!(look_up(&f, "old", sent.clone()).await, Ok(None));
    assert!(look_up(&f, "newer", sent).await.unwrap().is_some());
}
