use std::collections::BTreeMap;

use minicode_client::{CallError, Client, RawRequest, Step};
use minicode_kernel::error::ErrorCode;
use minicode_kernel::{CommandId, SessionId};
use minicode_protocol::history::SessionsList;
use minicode_protocol::sessions::{
    AttrValue, AttributeFilter, Attributes, HostSessionSummary, SessionStatus, SessionsCreate,
    SessionsDelete, SessionsListEvent, SessionsListParams, SessionsListSnapshot, SessionsListTopic,
    SessionsUpdate,
};
use minicode_protocol::{AppId, Method};
use minicode_sessions::decide::CommandContext;
use minicode_testkit::ScriptedHarness;
use serde_json::{Value, json};

use super::child_agents::{child, engine, submit};
use super::{Host, completed, submits};
use crate::client::SchemaCheck;
use crate::support::server_error;

const MINIBOT: AppId = AppId::new("minibot");

fn text(value: &str) -> AttrValue {
    AttrValue::Text(value.to_owned())
}

async fn raw(
    client: &Client,
    method: &str,
    command_id: &str,
    params: Value,
) -> Result<Value, CallError> {
    client
        .request(RawRequest {
            method: method.to_owned(),
            params,
            command_id: Some(CommandId(command_id.to_owned())),
            env: None,
        })
        .await
}

async fn create(host: &Host, client: &Client, command_id: &str, extra: Value) -> String {
    let mut params = json!({ "projectId": host.fixture.project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised" });
    params
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let receipt = raw(client, SessionsCreate::NAME, command_id, params)
        .await
        .unwrap();
    receipt["sessionId"].as_str().unwrap().to_owned()
}

async fn update(
    host: &Host,
    client: &Client,
    command_id: &str,
    session: &str,
    patch: Value,
) -> Result<HostSessionSummary, CallError> {
    let mut params = json!({ "projectId": host.fixture.project.id, "sessionId": session });
    params
        .as_object_mut()
        .unwrap()
        .extend(patch.as_object().unwrap().clone());
    raw(client, SessionsUpdate::NAME, command_id, params)
        .await
        .map(|value| serde_json::from_value(value).unwrap())
}

fn list_params(host: &Host, filter: Option<AttributeFilter>) -> SessionsListParams {
    SessionsListParams {
        project_id: host.fixture.project.id.clone(),
        accept_unchanged: None,
        filter,
        app: None,
        known: None,
    }
}

fn filter(namespace: &str, key: &str, value: AttrValue) -> AttributeFilter {
    AttributeFilter {
        namespace: namespace.to_owned(),
        key: key.to_owned(),
        value,
    }
}

async fn listed(host: &Host, client: &Client, filter: Option<AttributeFilter>) -> Vec<String> {
    client
        .call::<SessionsList>(list_params(host, filter))
        .await
        .unwrap()
        .into_iter()
        .map(|summary| summary.id)
        .collect()
}

async fn summary(host: &Host, client: &Client, session: &str) -> Option<HostSessionSummary> {
    let mut topic = client
        .subscribe::<SessionsListTopic>(list_params(host, None), None)
        .await
        .unwrap();
    let Some(Ok(Step::Snapshot {
        data: SessionsListSnapshot::List(rows),
        ..
    })) = topic.next().await
    else {
        panic!("a new list subscription needs the list");
    };
    rows.into_iter().find(|row| row.id == session)
}

async fn rows(host: &Host, id: &str) -> Vec<String> {
    host.fixture
        .rows(&format!(
            "SELECT namespace || ' ' || key || ' ' || kind || ' ' || CAST(value AS TEXT) \
             FROM session_attributes WHERE session_id = '{id}' ORDER BY namespace, key"
        ))
        .await
        .into_iter()
        .map(|row| row[0].clone().unwrap())
        .collect()
}

fn as_rows(attributes: &Attributes) -> Vec<String> {
    attributes
        .iter()
        .flat_map(|(namespace, keys)| {
            keys.iter().map(move |(key, value)| {
                let (kind, value) = match value {
                    AttrValue::Text(text) => ("string", text.clone()),
                    AttrValue::Int(number) => ("int", number.to_string()),
                    AttrValue::Bool(flag) => ("bool", u8::from(*flag).to_string()),
                };
                format!("{namespace} {key} {kind} {value}")
            })
        })
        .collect()
}

#[tokio::test]
async fn a_marked_blank_session_is_found_after_reconnect() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let session = {
        let bot = host.client_of("bot", &check, MINIBOT).await;
        create(
            &host,
            &bot,
            "create-1",
            json!({ "attributes": { "main": true } }),
        )
        .await
    };
    let bot = host.client_of("bot-again", &check, MINIBOT).await;
    assert!(listed(&host, &bot, None).await.is_empty());
    let main = filter("app:minibot", "main", AttrValue::Bool(true));
    assert_eq!(listed(&host, &bot, Some(main)).await, [session.as_str()]);
    let one = filter("app:minibot", "main", AttrValue::Int(1));
    assert!(listed(&host, &bot, Some(one)).await.is_empty());
    let patched = update(
        &host,
        &bot,
        "seen",
        &session,
        json!({ "attributes": { "seen": 1 } }),
    )
    .await
    .unwrap();
    assert_eq!(patched.attributes["app:minibot"]["seen"], AttrValue::Int(1));
}

#[tokio::test]
async fn app_and_module_namespaces_with_the_same_id_are_distinct() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let agents = AppId::new("agents");
    let client = host.client_of("agents-app", &check, agents).await;
    let session = create(
        &host,
        &client,
        "create-1",
        json!({ "attributes": { "k": "client" } }),
    )
    .await;
    host.module
        .api()
        .attributes_for("agents")
        .patch(
            agents,
            &SessionId(session.clone()),
            CommandId("module-1".to_owned()),
            BTreeMap::from([("k".to_owned(), Some(text("module")))]),
        )
        .await
        .unwrap();
    let value = host.fixture.find(&session).await.unwrap();
    assert_eq!(
        value.attributes,
        Attributes::from([
            (
                "app:agents".to_owned(),
                BTreeMap::from([("k".to_owned(), text("client"))])
            ),
            (
                "module:agents".to_owned(),
                BTreeMap::from([("k".to_owned(), text("module"))])
            ),
        ])
    );
}

#[tokio::test]
async fn a_module_annotation_is_readable_but_not_writable_by_a_client() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("desk", &check).await;
    let session = create(&host, &client, "create-1", json!({})).await;
    host.module
        .api()
        .attributes_for("agents")
        .patch(
            AppId::MINICODE,
            &SessionId(session.clone()),
            CommandId("module-1".to_owned()),
            BTreeMap::from([("mascot".to_owned(), Some(text("frog")))]),
        )
        .await
        .unwrap();
    let refused = server_error(
        update(
            &host,
            &client,
            "update-1",
            &session,
            json!({ "attributes": { "module:agents.mascot": "cat" } }),
        )
        .await,
    );
    assert_eq!(refused.code, ErrorCode::BadRequest, "{}", refused.message);
    let seen = summary(&host, &client, &session).await.unwrap();
    assert_eq!(seen.attributes["module:agents"]["mascot"], text("frog"));
}

#[tokio::test]
async fn another_app_cannot_read_write_or_filter_by_attributes() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let desk = host.client("desk", &check).await;
    let session = create(
        &host,
        &desk,
        "create-1",
        json!({ "attributes": { "main": true } }),
    )
    .await;
    let bot = host.client_of("bot", &check, MINIBOT).await;
    let refused = server_error(
        update(
            &host,
            &bot,
            "update-1",
            &session,
            json!({ "attributes": { "main": false } }),
        )
        .await,
    );
    assert_eq!(refused.code, ErrorCode::NotFound);
    assert!(summary(&host, &bot, &session).await.is_none());
    let theirs = filter("app:minicode", "main", AttrValue::Bool(true));
    assert!(listed(&host, &bot, Some(theirs.clone())).await.is_empty());
    assert_eq!(listed(&host, &desk, Some(theirs)).await, [session.as_str()]);
    assert_eq!(rows(&host, &session).await, ["app:minicode main bool 1"]);
}

#[tokio::test]
async fn a_replay_with_reordered_keys_answers_the_receipt() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("desk", &check).await;
    let session = create(&host, &client, "create-1", json!({})).await;
    let before = host.fixture.find(&session).await.unwrap().revision;
    let first = raw(
        &client,
        SessionsUpdate::NAME,
        "patch-1",
        serde_json::from_str(&format!(
            r#"{{"projectId":"{}","sessionId":"{session}","attributes":{{"b":1,"a":2}}}}"#,
            host.fixture.project.id
        ))
        .unwrap(),
    )
    .await
    .unwrap();
    let again = raw(
        &client,
        SessionsUpdate::NAME,
        "patch-1",
        serde_json::from_str(&format!(
            r#"{{"attributes":{{"a":2,"b":1}},"sessionId":"{session}","projectId":"{}"}}"#,
            host.fixture.project.id
        ))
        .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(first, again);
    assert_eq!(
        host.fixture.find(&session).await.unwrap().revision,
        before + 1
    );
}

#[tokio::test]
async fn unsupported_values_are_refused() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("desk", &check).await;
    let base = json!({ "projectId": host.fixture.project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised" });
    for (n, value) in ["1.5", "9223372036854775808", "[]", "{}", "null"]
        .into_iter()
        .enumerate()
    {
        let mut params = base.clone();
        params["attributes"] = serde_json::from_str(&format!(r#"{{"k":{value}}}"#)).unwrap();
        let refused =
            server_error(raw(&client, SessionsCreate::NAME, &format!("bad-{n}"), params).await);
        assert_eq!(
            refused.code,
            ErrorCode::BadRequest,
            "{value}: {}",
            refused.message
        );
    }
    let refused = server_error(
        client
            .request(RawRequest {
                method: SessionsList::NAME.to_owned(),
                params: json!({ "projectId": host.fixture.project.id,
                    "filter": { "namespace": "app:minicode", "key": "k", "value": null } }),
                command_id: None,
                env: None,
            })
            .await,
    );
    assert_eq!(refused.code, ErrorCode::BadRequest);
    let keys: serde_json::Map<String, Value> =
        (0..33).map(|n| (format!("k{n}"), json!(n))).collect();
    let mut params = base.clone();
    params["attributes"] = Value::Object(keys);
    let refused = server_error(raw(&client, SessionsCreate::NAME, "many", params).await);
    assert_eq!(refused.code, ErrorCode::LimitExceeded);
    assert!(
        refused
            .message
            .ends_with("session_attribute_keys=32, asked for 33"),
        "{}",
        refused.message
    );
}

#[tokio::test]
async fn an_expected_revision_mismatch_conflicts_and_a_retry_succeeds() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("desk", &check).await;
    let session = create(&host, &client, "create-1", json!({})).await;
    let current = host.fixture.find(&session).await.unwrap().revision;
    let stale = server_error(
        update(
            &host,
            &client,
            "patch-1",
            &session,
            json!({ "attributes": { "k": 1 }, "expectedRevision": current + 5 }),
        )
        .await,
    );
    assert_eq!(
        (stale.code, stale.reason.as_deref()),
        (ErrorCode::Conflict, Some("revision_mismatch"))
    );
    assert_eq!(stale.current.as_deref(), Some(&json!(current)));
    let retried = update(
        &host,
        &client,
        "patch-2",
        &session,
        json!({ "attributes": { "k": 1 }, "expectedRevision": current }),
    )
    .await
    .unwrap();
    assert_eq!(retried.revision, current + 1);
    assert_eq!(retried.attributes["app:minicode"]["k"], AttrValue::Int(1));
    let replayed = update(
        &host,
        &client,
        "patch-2",
        &session,
        json!({ "attributes": { "k": 1 }, "expectedRevision": current }),
    )
    .await
    .unwrap();
    assert_eq!(
        replayed, retried,
        "a replay answers its receipt, never its own conflict"
    );
}

#[tokio::test]
async fn two_concurrent_patches_both_apply_in_revision_order() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("desk", &check).await;
    let session = create(&host, &client, "create-1", json!({})).await;
    let before = host.fixture.find(&session).await.unwrap().revision;
    let (a, b) = tokio::join!(
        update(
            &host,
            &client,
            "patch-a",
            &session,
            json!({ "attributes": { "a": 1 } })
        ),
        update(
            &host,
            &client,
            "patch-b",
            &session,
            json!({ "attributes": { "b": 2 } })
        ),
    );
    let mut revisions = [a.unwrap().revision, b.unwrap().revision];
    revisions.sort_unstable();
    assert_eq!(revisions, [before + 1, before + 2]);
    let value = host.fixture.find(&session).await.unwrap();
    assert_eq!(value.revision, before + 2);
    assert_eq!(
        value.attributes["app:minicode"],
        BTreeMap::from([
            ("a".to_owned(), AttrValue::Int(1)),
            ("b".to_owned(), AttrValue::Int(2))
        ])
    );
}

#[tokio::test]
async fn revision_snapshot_and_list_agree_after_a_patch() {
    let host = Host::with(ScriptedHarness::new(vec![submit(), completed()])).await;
    let check = SchemaCheck::default();
    let client = host.client("desk", &check).await;
    let mut list = client
        .subscribe::<SessionsListTopic>(list_params(&host, None), None)
        .await
        .unwrap();
    list.next().await;
    let session = create(
        &host,
        &client,
        "create-1",
        json!({ "attributes": { "a": "x" } }),
    )
    .await;
    let agree = |stage: &'static str| {
        let (host, client, session) = (&host, &client, session.clone());
        async move {
            let value = host.fixture.find(&session).await.unwrap();
            let listed = summary(host, client, &session).await.unwrap();
            assert_eq!(listed.attributes, value.attributes, "{stage}");
            assert_eq!(listed.revision, value.revision, "{stage}");
            assert_eq!(
                rows(host, &session).await,
                as_rows(&value.attributes),
                "{stage}"
            );
            value
        }
    };
    agree("create").await;
    update(
        &host,
        &client,
        "patch-1",
        &session,
        json!({ "attributes": { "a": null, "n": 7 } }),
    )
    .await
    .unwrap();
    let patched = agree("patch").await;
    assert_eq!(as_rows(&patched.attributes), ["app:minicode n int 7"]);
    raw(
        &client,
        "sessions.send",
        "send-1",
        json!({ "sessionId": session, "text": "hello" }),
    )
    .await
    .unwrap();
    loop {
        match list.next().await {
            Some(Ok(Step::Event {
                data: SessionsListEvent::Upsert { session: row },
                ..
            })) if row.id == session
                && row.status == SessionStatus::Idle
                && row.latest_turn.is_some() =>
            {
                break;
            }
            Some(Ok(_)) => {}
            other => panic!("the list ended before the turn settled: {other:?}"),
        }
    }
    assert_eq!(agree("send").await.attributes, patched.attributes);
    raw(
        &client,
        SessionsDelete::NAME,
        "delete-1",
        json!({ "projectId": host.fixture.project.id, "sessionId": session }),
    )
    .await
    .unwrap();
    assert!(rows(&host, &session).await.is_empty());
}

#[tokio::test]
async fn a_filtered_list_upserts_on_entry_and_removes_on_exit() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("desk", &check).await;
    let session = create(&host, &client, "create-1", json!({})).await;
    let main = filter("app:minicode", "main", AttrValue::Bool(true));
    let mut topic = client
        .subscribe::<SessionsListTopic>(list_params(&host, Some(main)), None)
        .await
        .unwrap();
    let Some(Ok(Step::Snapshot {
        data: SessionsListSnapshot::List(rows),
        ..
    })) = topic.next().await
    else {
        panic!("a new list subscription needs the list");
    };
    assert!(rows.is_empty());
    update(
        &host,
        &client,
        "mark",
        &session,
        json!({ "attributes": { "main": true } }),
    )
    .await
    .unwrap();
    let Some(Ok(Step::Event {
        data: SessionsListEvent::Upsert { session: entered },
        ..
    })) = topic.next().await
    else {
        panic!("the marked session never entered the list");
    };
    assert_eq!(entered.id, session);
    update(
        &host,
        &client,
        "unmark",
        &session,
        json!({ "attributes": { "main": null } }),
    )
    .await
    .unwrap();
    let Some(Ok(Step::Event {
        data: SessionsListEvent::Remove { session_id },
        ..
    })) = topic.next().await
    else {
        panic!("the unmarked session stayed in the list");
    };
    assert_eq!(session_id, session);
}

#[tokio::test]
async fn create_with_an_initial_message_commits_attributes_first() {
    let host = Host::with(ScriptedHarness::new(vec![submit()])).await;
    let check = SchemaCheck::default();
    let client = host.client("desk", &check).await;
    let mut topic = client
        .subscribe::<SessionsListTopic>(list_params(&host, None), None)
        .await
        .unwrap();
    topic.next().await;
    let session = create(
        &host,
        &client,
        "create-1",
        json!({ "attributes": { "main": true }, "initialMessage": { "text": "Start" } }),
    )
    .await;
    let Some(Ok(Step::Event {
        data: SessionsListEvent::Upsert { session: first },
        ..
    })) = topic.next().await
    else {
        panic!("the created session never listed");
    };
    assert_eq!(first.id, session);
    assert!(first.latest_turn.is_some(), "{first:?}");
    assert_eq!(
        first.attributes["app:minicode"]["main"],
        AttrValue::Bool(true)
    );
}

#[tokio::test]
async fn a_child_inherits_no_attributes() {
    let engine = engine(ScriptedHarness::new(Vec::new())).await;
    let parent = engine
        .command(
            SessionsCreate::NAME,
            "create-parent",
            json!({ "projectId": engine.fixture.project.id, "harness": "claude",
                "model": "claude:sonnet-5", "runtimeMode": "supervised",
                "attributes": { "main": true } }),
        )
        .await
        .unwrap()
        .session_id;
    assert!(
        !engine
            .fixture
            .find(&parent)
            .await
            .unwrap()
            .attributes
            .is_empty()
    );
    let child = child(&engine, &parent, "create-child").await;
    assert!(
        engine
            .fixture
            .find(&child)
            .await
            .unwrap()
            .attributes
            .is_empty()
    );
}

#[tokio::test]
async fn a_module_created_session_shows_its_module_attributes_in_its_first_committed_view() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("desk", &check).await;
    let mut topic = client
        .subscribe::<SessionsListTopic>(list_params(&host, None), None)
        .await
        .unwrap();
    topic.next().await;
    let api = host.module.api();
    let create = |mascot: &str| {
        let creation = api
            .attributes_for("agents")
            .creation(BTreeMap::from([("mascot".to_owned(), text(mascot))]))
            .unwrap();
        api.command(
            SessionsCreate::NAME,
            json!({ "projectId": host.fixture.project.id, "harness": "claude",
                "model": "claude:sonnet-5", "runtimeMode": "supervised" }),
            CommandContext {
                module: Some(creation),
                ..CommandContext::system(CommandId("create-1".to_owned()), AppId::MINICODE)
            },
        )
    };
    create("frog").await.unwrap();
    let Some(Ok(Step::Event {
        data: SessionsListEvent::Upsert { session: first },
        ..
    })) = topic.next().await
    else {
        panic!("the created session never listed");
    };
    assert_eq!(first.attributes["module:agents"]["mascot"], text("frog"));
    let other = create("owl").await.unwrap_err();
    assert_eq!(
        (other.code, other.reason.as_deref()),
        (ErrorCode::Conflict, Some("command_signature_mismatch"))
    );
}

#[tokio::test]
async fn attributes_never_reach_the_prompt() {
    let engine = engine(ScriptedHarness::new(vec![submit(), completed()])).await;
    engine
        .command(
            SessionsCreate::NAME,
            "create-1",
            json!({ "projectId": engine.fixture.project.id, "harness": "claude",
                "model": "claude:sonnet-5", "runtimeMode": "supervised",
                "attributes": { "marker": "zebra-under-glass" },
                "initialMessage": { "text": "Start" } }),
        )
        .await
        .unwrap();
    let calls = engine
        .calls_until("the first turn's submit", |calls| {
            !submits(calls).is_empty()
        })
        .await;
    let sent = submits(&calls);
    assert!(
        sent.iter()
            .all(|input| !input.text.contains("zebra-under-glass")),
        "{sent:?}"
    );
}
