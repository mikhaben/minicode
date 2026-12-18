use minicode_client::{CallError, Client};
use minicode_kernel::CommandId;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::sessions::{
    QueueStatus, SessionQueueMoveParams, SessionTopic, SessionTopicParams, SessionView,
    SessionsQueueMove,
};
use minicode_sessions::store::SaveEvent;
use minicode_testkit::ScriptedHarness;
use serde_json::json;

use super::{Fixture, Host, Wiring, fields};
use crate::client::SchemaCheck;

async fn move_message(
    client: &Client,
    command: &str,
    queue: &str,
    before: Option<&str>,
) -> Result<(), BackendError> {
    match client
        .command::<SessionsQueueMove>(
            CommandId(command.into()),
            SessionQueueMoveParams {
                session_id: "move".into(),
                queue_id: queue.into(),
                before_queue_id: before.map(str::to_owned),
                app: None,
            },
        )
        .await
    {
        Ok(_) => Ok(()),
        Err(CallError::Server(error)) => Err(error),
        Err(error) => panic!("queue move transport failure: {error}"),
    }
}

#[tokio::test]
async fn moves_persist_publish_and_refuse_missing_or_in_flight_messages() {
    let fixture = Fixture::new().await;
    let mut value = fixture.session("move", Vec::new());
    value.session.queue_status = Some(QueueStatus::Paused);
    value.session.queued_messages = serde_json::from_value(json!([
        {"id":"a","text":"A"}, {"id":"b","text":"B"}, {"id":"c","text":"C"}
    ]))
    .unwrap();
    fixture
        .save(&value, None, fields(), SaveEvent::Changed)
        .await;
    let host = Host::on(fixture, ScriptedHarness::new(Vec::new()), Wiring::default()).await;
    let check = SchemaCheck::default();
    let client = host.client("move", &check).await;
    let mut feed = client
        .subscribe::<SessionTopic>(
            SessionTopicParams {
                session_id: "move".into(),
                view: SessionView::Full,
                app: None,
                window: None,
            },
            None,
        )
        .await
        .unwrap();
    super::topics::sync_step(&mut feed).await;
    for (command, queue, before, expected) in [
        ("last-first", "c", Some("a"), ["c", "a", "b"]),
        ("first-end", "c", None, ["a", "b", "c"]),
    ] {
        move_message(&client, command, queue, before).await.unwrap();
        let (sync, _) = super::topics::sync_step(&mut feed).await;
        value = super::topics::apply(Some(&value), sync);
        assert_eq!(
            value
                .session
                .queued_messages
                .iter()
                .map(|q| q.id.as_str())
                .collect::<Vec<_>>(),
            expected
        );
        let saved = host.fixture.find("move").await.unwrap();
        assert_eq!(saved.session.queued_messages, value.session.queued_messages);
    }
    move_message(&client, "self", "b", Some("b")).await.unwrap();
    assert_eq!(
        host.fixture
            .find("move")
            .await
            .unwrap()
            .session
            .queued_messages,
        value.session.queued_messages
    );
    for (command, queue, before) in [
        ("missing", "missing", None),
        ("missing-before", "a", Some("missing")),
    ] {
        assert_eq!(
            move_message(&client, command, queue, before)
                .await
                .unwrap_err()
                .code,
            ErrorCode::NotFound
        );
    }
    let missing_session = client
        .command::<SessionsQueueMove>(
            CommandId("missing-session".into()),
            SessionQueueMoveParams {
                session_id: "missing".into(),
                queue_id: "a".into(),
                before_queue_id: None,
                app: None,
            },
        )
        .await
        .unwrap_err();
    assert!(
        matches!(missing_session, CallError::Server(error) if error.code == ErrorCode::NotFound)
    );
    host.fixture.sql("UPDATE sessions SET body = json_set(body, '$.queuedDeliveries', json('[{\"queueId\":\"a\",\"id\":\"delivery\",\"blockId\":\"block\",\"process\":null,\"runId\":\"run\",\"explicit\":true,\"phase\":\"queued\"}]')) WHERE id = 'move'").await;
    let error = move_message(&client, "steering", "a", None)
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::Conflict);
    assert_eq!(error.message, "queued message a is steering");
    check.assert_clean();
}
