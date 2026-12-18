use minicode_client::{Client, Step, Subscription};
use minicode_kernel::{CommandId, error::ErrorCode};
use minicode_protocol::Method;
use minicode_protocol::sessions::{
    HostSession, SessionSync, SessionTopic, SessionTopicParams, SessionView, SessionsAddObjective,
    SessionsCreate, SessionsListParams, SessionsListTopic, SessionsRemoveObjective,
    SessionsUpdateObjective,
};
use minicode_testkit::ScriptedHarness;
use serde_json::{Value, json};

use super::{Engine, Host, next_upsert};
use crate::client::SchemaCheck;
use crate::support::test_module::WAIT;

async fn command<T: Method>(client: &Client, id: &str, params: Value) -> T::Result {
    client
        .command::<T>(
            CommandId(id.to_owned()),
            serde_json::from_value(params).unwrap(),
        )
        .await
        .unwrap()
}

async fn create(host: &Host, client: &Client, objectives: Option<Vec<String>>) -> String {
    command::<SessionsCreate>(
        client,
        "create",
        json!({
            "projectId": host.fixture.project.id,
            "harness": "claude",
            "model": "claude:sonnet-5",
            "runtimeMode": "supervised",
            "objectives": objectives,
        }),
    )
    .await
    .session_id
}

async fn session_value(sub: &mut Subscription<SessionTopic>) -> HostSession {
    let step = tokio::time::timeout(WAIT, sub.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let sync = match step {
        Step::Snapshot { data, .. } | Step::Event { data, .. } => data,
        _ => panic!("expected session sync"),
    };
    match sync {
        SessionSync::Snapshot { value, .. } | SessionSync::Delta { value, .. } => value,
        _ => panic!("expected session value"),
    }
}

#[tokio::test]
async fn round_trip_publishes_and_keeps_update_position() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("objectives", &check).await;
    let session = create(&host, &client, None).await;
    let mut sub = client
        .subscribe::<SessionTopic>(
            SessionTopicParams {
                app: None,
                session_id: session.clone(),
                view: SessionView::Full,
                window: None,
            },
            None,
        )
        .await
        .unwrap();
    let initial = session_value(&mut sub).await;
    assert!(initial.objectives.is_empty());
    let mut list = client
        .subscribe::<SessionsListTopic>(
            SessionsListParams {
                app: None,
                project_id: host.fixture.project.id.clone(),
                accept_unchanged: None,
                filter: None,
                known: None,
            },
            None,
        )
        .await
        .unwrap();
    assert!(matches!(
        list.next().await.unwrap().unwrap(),
        Step::Snapshot { .. }
    ));

    let first = command::<SessionsAddObjective>(
        &client,
        "first",
        json!({"sessionId": session, "text": "\u{2003}First\r\nline\rnext\u{00a0}"}),
    )
    .await;
    let added = session_value(&mut sub).await;
    assert_eq!(added.objectives.len(), 1);
    let first_objective = added.objectives[0].clone();
    assert_eq!(first_objective.id, "obj-first");
    assert_eq!(first_objective.text, "First\nline\nnext");
    assert_eq!(added.revision, initial.revision + 1);
    assert_eq!(first.revision, added.revision);
    assert_eq!(first_objective.created_at, added.updated_at);
    assert_eq!(first_objective.updated_at, added.updated_at);
    let summary = next_upsert(&mut list).await;
    assert_eq!(summary.revision, added.revision);
    assert!(
        serde_json::to_value(summary)
            .unwrap()
            .get("objectives")
            .is_none()
    );

    let second = command::<SessionsAddObjective>(
        &client,
        "second",
        json!({"sessionId": session, "text": "Second"}),
    )
    .await;
    let second_added = session_value(&mut sub).await;
    assert_eq!(second.revision, second_added.revision);
    assert_eq!(second_added.objectives.len(), 2);
    let second_objective = second_added.objectives[1].clone();
    assert_eq!(second_objective.id, "obj-second");
    assert_eq!(second_objective.text, "Second");
    next_upsert(&mut list).await;
    let updated = command::<SessionsUpdateObjective>(
        &client,
        "update",
        json!({"sessionId": session, "objectiveId": first_objective.id, "text": "Edited"}),
    )
    .await;
    let changed = session_value(&mut sub).await;
    assert_eq!(updated.revision, changed.revision);
    assert_eq!(changed.objectives.len(), 2);
    assert_eq!(changed.objectives[0].id, first_objective.id);
    assert_eq!(changed.objectives[0].text, "Edited");
    assert_eq!(changed.objectives[1], second_objective);
    assert_eq!(changed.objectives[0].created_at, first_objective.created_at);
    assert_eq!(changed.objectives[0].updated_at, changed.updated_at);
    next_upsert(&mut list).await;
    command::<SessionsRemoveObjective>(
        &client,
        "remove",
        json!({"sessionId": session, "objectiveId": first_objective.id}),
    )
    .await;
    let removed = session_value(&mut sub).await;
    assert_eq!(removed.objectives, vec![second_objective.clone()]);
    next_upsert(&mut list).await;
    command::<SessionsRemoveObjective>(
        &client,
        "remove-last",
        json!({"sessionId": session, "objectiveId": second_objective.id}),
    )
    .await;
    let empty = session_value(&mut sub).await;
    assert!(empty.objectives.is_empty());
    assert!(
        serde_json::to_value(&empty)
            .unwrap()
            .get("objectives")
            .is_none()
    );
    next_upsert(&mut list).await;
    assert_eq!(
        host.fixture.find(&session).await.unwrap().objectives,
        empty.objectives
    );
    check.assert_clean();
}

#[tokio::test]
async fn delayed_replay_preserves_receipt_and_later_edit() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("replay", &check).await;
    let session = create(&host, &client, None).await;
    let params = json!({"sessionId": session, "text": "Keep this"});
    let first = command::<SessionsAddObjective>(&client, "add", params.clone()).await;
    let replay = command::<SessionsAddObjective>(&client, "add", params).await;
    assert_eq!(first, replay);
    let update = json!({"sessionId": session, "objectiveId": "obj-add", "text": "Changed"});
    let first_update = command::<SessionsUpdateObjective>(&client, "edit", update.clone()).await;
    let replay_update = command::<SessionsUpdateObjective>(&client, "edit", update).await;
    assert_eq!(first_update, replay_update);
    let delayed_replay = command::<SessionsAddObjective>(
        &client,
        "add",
        json!({"sessionId": session, "text": "Keep this"}),
    )
    .await;
    assert_eq!(first, delayed_replay);
    let stored = host.fixture.find(&session).await.unwrap();
    assert_eq!(stored.objectives.len(), 1);
    assert_eq!(stored.objectives[0].id, "obj-add");
    assert_eq!(stored.objectives[0].text, "Changed");
    assert_eq!(stored.revision, first_update.revision);
    check.assert_clean();
}

#[tokio::test]
async fn scalar_total_and_exact_limit_survive_create_and_update() {
    let engine = Engine::start(ScriptedHarness::new(Vec::new())).await;
    let params = json!({
        "projectId": engine.fixture.project.id, "harness": "claude",
        "model": "claude:test", "runtimeMode": "supervised",
        "objectives": ["😀".repeat(8000)],
    });
    let session = engine
        .command(SessionsCreate::NAME, "create", params)
        .await
        .unwrap()
        .session_id;
    let initial = engine.fixture.find(&session).await.unwrap();
    assert_eq!(initial.objectives[0].text.chars().count(), 8000);
    for (method, id, params) in [
        (
            SessionsAddObjective::NAME,
            "add",
            json!({"sessionId": session, "text": "x"}),
        ),
        (
            SessionsUpdateObjective::NAME,
            "update",
            json!({
                "sessionId": session, "objectiveId": initial.objectives[0].id, "text": "😀".repeat(8001),
            }),
        ),
        (
            SessionsCreate::NAME,
            "too-long",
            json!({
                "projectId": engine.fixture.project.id, "harness": "claude",
                "model": "claude:test", "runtimeMode": "supervised", "objectives": ["x".repeat(8001)],
            }),
        ),
    ] {
        let error = engine.command(method, id, params).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::LimitExceeded);
        assert_eq!(error.message, "objectives_chars=8000, asked for 8001");
    }
    assert_eq!(engine.fixture.find(&session).await.unwrap(), initial);
    engine.stop().await;
}

#[tokio::test]
async fn count_cap_applies_to_add_and_create() {
    let engine = Engine::start(ScriptedHarness::new(Vec::new())).await;
    let session = engine.create("create").await;
    for index in 0..20 {
        engine
            .command(
                SessionsAddObjective::NAME,
                &format!("add-{index}"),
                json!({"sessionId": session, "text": "x"}),
            )
            .await
            .unwrap();
    }
    for (method, id, params) in [
        (
            SessionsAddObjective::NAME,
            "overflow",
            json!({"sessionId": session, "text": "x"}),
        ),
        (
            SessionsCreate::NAME,
            "overflow-create",
            json!({
                "projectId": engine.fixture.project.id, "harness": "claude",
                "model": "claude:test", "runtimeMode": "supervised", "objectives": vec!["x"; 21],
            }),
        ),
    ] {
        let error = engine.command(method, id, params).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::LimitExceeded);
        assert_eq!(error.message, "objectives_count=20, asked for 21");
    }
    assert_eq!(
        engine
            .fixture
            .find(&session)
            .await
            .unwrap()
            .objectives
            .len(),
        20
    );
    engine.stop().await;
}

#[tokio::test]
async fn empty_unknown_and_ask_are_refused() {
    let engine = Engine::start(ScriptedHarness::new(Vec::new())).await;
    let session = engine.create("create").await;
    let empty = engine
        .command(
            SessionsAddObjective::NAME,
            "empty",
            json!({"sessionId": session, "text": "\u{2003}\r\n\u{0085}"}),
        )
        .await
        .unwrap_err();
    assert_eq!(empty.code, ErrorCode::BadRequest);
    assert_eq!(empty.reason.as_deref(), Some("invalid_params"));
    let empty_update = engine
        .command(
            SessionsUpdateObjective::NAME,
            "empty-update",
            json!({"sessionId": session, "objectiveId": "missing", "text": "\u{00a0}"}),
        )
        .await
        .unwrap_err();
    assert_eq!(empty_update.code, ErrorCode::BadRequest);
    assert_eq!(empty_update.reason.as_deref(), Some("invalid_params"));
    let empty_create = engine
        .command(
            SessionsCreate::NAME,
            "empty-create",
            json!({
                "projectId": engine.fixture.project.id, "harness": "claude",
                "model": "claude:test", "runtimeMode": "supervised", "objectives": ["\r\n\u{2003}"],
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(empty_create.code, ErrorCode::BadRequest);
    assert_eq!(empty_create.reason.as_deref(), Some("invalid_params"));
    for method in [SessionsUpdateObjective::NAME, SessionsRemoveObjective::NAME] {
        let error = engine
            .command(
                method,
                method,
                json!({"sessionId": session, "objectiveId": "missing", "text": "x"}),
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::NotFound);
        assert_eq!(error.reason.as_deref(), Some("objective_not_found"));
    }
    let ask = engine.command(SessionsCreate::NAME, "ask", json!({
        "projectId": engine.fixture.project.id, "harness": "claude",
        "model": "claude:test", "runtimeMode": "supervised",
        "presentation": {"inboxAsk": {"key": "item", "title": "Item", "url": "https://example.test/item", "provider": "github"}},
    })).await.unwrap().session_id;
    for method in [
        SessionsAddObjective::NAME,
        SessionsUpdateObjective::NAME,
        SessionsRemoveObjective::NAME,
    ] {
        let error = engine
            .command(
                method,
                &format!("ask-{method}"),
                json!({"sessionId": ask, "objectiveId": "missing", "text": "x"}),
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::BadRequest);
        assert_eq!(error.reason.as_deref(), Some("ask_session"));
    }
    let ask_create = engine.command(SessionsCreate::NAME, "ask-with-objectives", json!({
        "projectId": engine.fixture.project.id, "harness": "claude",
        "model": "claude:test", "runtimeMode": "supervised", "objectives": ["x"],
        "presentation": {"inboxAsk": {"key": "item2", "title": "Item", "url": "https://example.test/item2", "provider": "github"}},
    })).await.unwrap_err();
    assert_eq!(ask_create.code, ErrorCode::BadRequest);
    assert_eq!(ask_create.reason.as_deref(), Some("ask_session"));
    engine.stop().await;
}

#[tokio::test]
async fn create_normalizes_each_item_and_keeps_delivery_off_wire() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("create-objectives", &check).await;
    let session = create(
        &host,
        &client,
        Some(vec!["\u{00a0}one\r\ntwo\u{2003}".into(), "😀".into()]),
    )
    .await;
    let stored = host.fixture.find(&session).await.unwrap();
    assert_eq!(
        stored
            .objectives
            .iter()
            .map(|item| item.text.as_str())
            .collect::<Vec<_>>(),
        vec!["one\ntwo", "😀"]
    );
    assert_ne!(stored.objectives[0].id, stored.objectives[1].id);
    assert!(
        stored.objectives.iter().all(
            |item| item.created_at == stored.created_at && item.updated_at == stored.created_at
        )
    );
    host.fixture.sql(&format!(
        "UPDATE sessions SET body = json_set(body, '$.objectivesDelivered', 'delivered-hash') WHERE id = '{session}'"
    )).await;
    host.fixture
        .save(
            &stored,
            Some(&stored),
            super::fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
    assert_eq!(host.fixture.rows(&format!(
        "SELECT json_extract(body, '$.objectivesDelivered') FROM sessions WHERE id = '{session}'"
    )).await[0][0].as_deref(), Some("delivered-hash"));
    assert!(
        serde_json::to_value(host.fixture.find(&session).await.unwrap())
            .unwrap()
            .get("objectivesDelivered")
            .is_none()
    );
    check.assert_clean();
}

#[tokio::test]
async fn objectives_do_not_reopen_the_harness_or_change_instructions() {
    use minicode_harness::api::Admission;
    use minicode_protocol::sessions::SessionStatus;
    use minicode_testkit::ScriptStep;

    let engine = Engine::start(ScriptedHarness::new(vec![
        ScriptStep::Submit(Admission::Accepted),
        super::completed(),
        ScriptStep::Submit(Admission::Accepted),
        super::completed(),
        ScriptStep::Submit(Admission::Accepted),
        super::completed(),
    ]))
    .await;
    let session = engine.create("create").await;
    engine.send(&session, "before", "Before").await.unwrap();
    engine
        .until(&session, "first turn settled", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    let before = engine.harness.calls();
    assert_eq!(super::opens(&before).len(), 1);
    assert_eq!(super::submits(&before)[0].objectives, None);
    engine
        .command(
            SessionsAddObjective::NAME,
            "add",
            json!({"sessionId": session, "text": "One objective"}),
        )
        .await
        .unwrap();
    engine.send(&session, "after", "After").await.unwrap();
    engine
        .until(&session, "objective turn settled", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    let calls = engine.harness.calls();
    let inputs = super::submits(&calls);
    assert_eq!(super::opens(&calls).len(), 1);
    assert_eq!(inputs[1].instructions, inputs[0].instructions);
    assert_eq!(
        inputs[1].objectives.as_deref(),
        Some(
            "<minicode kind=\"objectives\">\nThe owner set these objectives for this session in Minicode. They hold for every turn until the owner changes them, and this list replaces any earlier one.\n\n1. One objective\n</minicode>"
        )
    );
    engine
        .command(
            SessionsRemoveObjective::NAME,
            "remove",
            json!({"sessionId": session, "objectiveId": "obj-add"}),
        )
        .await
        .unwrap();
    engine.send(&session, "removed", "Removed").await.unwrap();
    let value = engine
        .until(&session, "removal turn settled", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    let calls = engine.harness.calls();
    assert_eq!(super::opens(&calls).len(), 1);
    assert_eq!(super::submits(&calls)[2].objectives, None);
    assert_eq!(super::user_ids(&value), vec!["before", "after", "removed"]);
    let texts: Vec<_> = value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            minicode_protocol::sessions::Block::User(user) => Some(user.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, vec!["Before", "After", "Removed"]);
    engine.stop().await;
}

#[tokio::test]
async fn escaped_objectives_fail_the_rendered_cap_before_storage() {
    let engine = Engine::start(ScriptedHarness::new(Vec::new())).await;
    let session = engine.create("create").await;
    let error = engine
        .command(
            SessionsAddObjective::NAME,
            "escaped",
            json!({"sessionId": session, "text": "</minicode>".repeat(727)}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert_eq!(
        error.message,
        "objectives_block_chars=10000, asked for 10379"
    );
    assert!(
        engine
            .fixture
            .find(&session)
            .await
            .unwrap()
            .objectives
            .is_empty()
    );
    engine.stop().await;
}

#[tokio::test]
async fn private_delivery_state_survives_reopen_and_is_unknown_after_a_rebind() {
    use minicode_harness::api::{Admission, HarnessEvent, HarnessSignal, ResumeRef};
    use minicode_kernel::Clock;
    use minicode_protocol::sessions::SessionStatus;
    use minicode_testkit::ScriptStep;

    let bound = |id: &str| {
        ScriptStep::Emit(HarnessSignal::Bound {
            resume: ResumeRef(id.to_owned()),
            model: None,
            transcript: None,
        })
    };
    let engine = Engine::start(ScriptedHarness::new(vec![
        ScriptStep::Submit(Admission::Accepted),
        bound("provider-one"),
        ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::ObjectivesDelivered {
            hash: Some("delivered-hash".to_owned()),
        })),
        super::completed(),
    ]))
    .await;
    let session = engine.create("create").await;
    engine.send(&session, "first", "First").await.unwrap();
    engine
        .until(&session, "delivery saved", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    let fixture = engine.stop().await;
    let engine = Engine::boot(
        fixture,
        ScriptedHarness::new(vec![
            ScriptStep::Submit(Admission::Accepted),
            bound("provider-two"),
            super::completed(),
        ]),
        Clock::system(),
    )
    .await;
    engine.send(&session, "second", "Second").await.unwrap();
    engine
        .until(&session, "rebound settled", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    let calls = engine.harness.calls();
    assert_eq!(
        super::opens(&calls)[0].objectives_delivered.as_deref(),
        Some("delivered-hash")
    );
    assert_eq!(engine.fixture.rows(&format!(
        "SELECT json_extract(body, '$.objectivesDelivered') FROM sessions WHERE id = '{session}'"
    )).await[0][0], Some(minicode_harness::shared::objectives::UNKNOWN.to_owned()));
    engine.stop().await;
}

#[tokio::test]
async fn a_rewind_leaves_the_delivery_unknown() {
    use minicode_harness::api::{Admission, ControlOutcome, HarnessEvent, HarnessSignal};
    use minicode_protocol::sessions::{SessionStatus, SessionsEditLastTurn};
    use minicode_testkit::ScriptStep;

    let engine = Engine::start(ScriptedHarness::new(vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::ObjectivesDelivered {
            hash: Some("delivered-hash".to_owned()),
        })),
        super::completed(),
        ScriptStep::Control(Ok(ControlOutcome::Rewound { resume: None })),
        ScriptStep::Submit(Admission::Accepted),
        super::completed(),
    ]))
    .await;
    let session = engine.create("create").await;
    engine.send(&session, "first", "First").await.unwrap();
    engine
        .until(&session, "first settled", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    let receipt =
        super::run::<SessionsEditLastTurn>(&engine, "edit", &session, json!({ "text": "Edited" }))
            .await
            .unwrap();
    engine
        .until(&session, "edited settled", |value| {
            value.status == SessionStatus::Idle && value.revision > receipt.revision
        })
        .await;
    assert_eq!(engine.fixture.rows(&format!(
        "SELECT json_extract(body, '$.objectivesDelivered') FROM sessions WHERE id = '{session}'"
    )).await[0][0], Some(minicode_harness::shared::objectives::UNKNOWN.to_owned()));
    engine.stop().await;
}
