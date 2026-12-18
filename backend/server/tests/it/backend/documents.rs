use minicode_client::{CallError, Step};
use minicode_kernel::error::ErrorCode;
use minicode_kernel::error::LimitInfo;
use minicode_protocol::EndReason;
use minicode_protocol::backend::{
    ClientDocument, ClientDocumentGet, ClientDocumentKey, ClientDocumentSet,
    ClientDocumentSetParams, ClientDocumentTopic, ClientDocumentUpdate, ClientDocumentUpdateParams,
};
use serde_json::{Value, json};

use super::{event, snapshot};
use crate::support::daemon::{Daemon, DaemonOptions, TestClient};
use crate::support::server_error;

async fn update(client: &TestClient, key: &str, entry: &str, value: Value) -> ClientDocument {
    client
        .call::<ClientDocumentUpdate>(ClientDocumentUpdateParams {
            app: None,
            key: key.to_owned(),
            entry: entry.to_owned(),
            value,
        })
        .await
        .unwrap()
}

async fn set(client: &TestClient, key: &str, value: Value) -> Result<ClientDocument, CallError> {
    client
        .call::<ClientDocumentSet>(ClientDocumentSetParams {
            app: None,
            key: key.to_owned(),
            value,
            if_absent: false,
        })
        .await
}

async fn get(client: &TestClient, key: &str) -> Result<ClientDocument, CallError> {
    client
        .call::<ClientDocumentGet>(ClientDocumentKey {
            app: None,
            key: key.to_owned(),
        })
        .await
}

async fn set_if_absent(
    client: &TestClient,
    key: &str,
    value: Value,
) -> Result<ClientDocument, CallError> {
    client
        .call::<ClientDocumentSet>(ClientDocumentSetParams {
            app: None,
            key: key.to_owned(),
            value,
            if_absent: true,
        })
        .await
}

#[tokio::test]
async fn create_if_absent_preserves_another_clients_document_and_topic() {
    let daemon = Daemon::start(DaemonOptions::default());
    let writer = daemon.connect().await;
    let promoter = daemon.connect().await;
    let key = "workspace.snapshot.v2";
    let stored = set(&writer, key, json!({"tabs": ["current"]}))
        .await
        .unwrap();
    let mut topic = promoter
        .subscribe::<ClientDocumentTopic>(ClientDocumentKey {
            app: None,
            key: key.to_owned(),
        })
        .await
        .unwrap();
    let (initial, cursor) = snapshot(&mut topic).await;
    assert_eq!(initial, stored);
    let (boot, version) = cursor.rsplit_once('.').unwrap();
    assert_eq!(version, "0");
    let refused = set_if_absent(&promoter, key, json!({"tabs": ["upgraded"]}))
        .await
        .unwrap();
    assert_eq!(
        refused, stored,
        "value and updatedAt must both remain unchanged"
    );
    assert_eq!(get(&writer, key).await.unwrap(), stored);
    assert_eq!(
        server_error(set_if_absent(&promoter, key, json!([])).await)
            .reason
            .as_deref(),
        Some("not_an_object")
    );
    let too_large = json!({"text": "x".repeat(2_000_000)});
    let error = server_error(set_if_absent(&promoter, key, too_large).await);
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert_eq!(
        error.limit.map(|limit| (limit.max, limit.actual)),
        Some((2_000_000, 2_000_011))
    );

    let changed = set(&writer, key, json!({"tabs": ["later"]})).await.unwrap();
    let (sent, next_cursor) = event(&mut topic).await;
    assert_eq!(sent, changed);
    assert_eq!(next_cursor, format!("{boot}.1"));

    let missing = "workspace.snapshot.v3";
    let mut created_topic = writer
        .subscribe::<ClientDocumentTopic>(ClientDocumentKey {
            app: None,
            key: missing.to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(snapshot(&mut created_topic).await.0.updated_at, None);
    let created = set_if_absent(&promoter, missing, json!({"tabs": ["upgraded"]}))
        .await
        .unwrap();
    assert_eq!(created.value, json!({"tabs": ["upgraded"]}));
    assert!(created.updated_at.is_some());
    assert_eq!(get(&writer, missing).await.unwrap(), created);
    assert_eq!(event(&mut created_topic).await.0, created);

    let null = set(&writer, "nullable", Value::Null).await.unwrap();
    assert_eq!(
        set_if_absent(&promoter, "nullable", json!({"replacement": true}))
            .await
            .unwrap(),
        null,
        "a stored null is an existing document"
    );
}

#[tokio::test]
async fn clients_share_documents_and_the_topic_sends_each_change() {
    let daemon = Daemon::start(DaemonOptions::default());
    let socket = daemon.connect().await;
    let webview = daemon.connect_webview("tauri://localhost").await.unwrap();
    let mut tabs = webview
        .subscribe::<ClientDocumentTopic>(ClientDocumentKey {
            app: None,
            key: "remote.tabs".to_owned(),
        })
        .await
        .unwrap();
    let (empty, _) = snapshot(&mut tabs).await;
    assert_eq!((empty.value, empty.updated_at), (Value::Null, None));

    let first = update(&socket, "remote.tabs", "a", json!({"title": "A"})).await;
    assert_eq!(event(&mut tabs).await.0, first);
    set(&socket, "remote.projects", json!({"p": 1}))
        .await
        .unwrap();
    let both = update(&webview, "remote.tabs", "b", json!({"title": "B"})).await;
    assert_eq!(
        both.value,
        json!({"a": {"title": "A"}, "b": {"title": "B"}})
    );
    assert_eq!(event(&mut tabs).await.0, both);
    let deleted = update(&socket, "remote.tabs", "a", Value::Null).await;
    assert_eq!(deleted.value, json!({"b": {"title": "B"}}));
    assert_eq!(event(&mut tabs).await.0, deleted);
    assert_eq!(get(&webview, "remote.tabs").await.unwrap(), deleted);

    assert_eq!(
        server_error(get(&socket, "").await).code,
        ErrorCode::BadRequest
    );
    let mut nameless = socket
        .subscribe::<ClientDocumentTopic>(ClientDocumentKey {
            key: String::new(),
            app: None,
        })
        .await
        .unwrap();
    match nameless.next().await {
        Step::End { reason, .. } => assert_eq!(reason, EndReason::NotFound),
        _ => panic!("a document without a key opened"),
    }
}

#[tokio::test]
async fn a_refused_workspace_snapshot_reaches_the_client_and_keeps_the_stored_one() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let stored = set(&client, "workspace.snapshot.v1", json!({"tabs": ["a"]}))
        .await
        .unwrap();

    let error = server_error(set(&client, "workspace.snapshot.v1", json!([])).await);
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::BadRequest, Some("not_an_object"))
    );
    let large = json!({"text": "é".repeat(1_000_000)});
    let error = server_error(set(&client, "workspace.snapshot.v1", large).await);
    assert_eq!(
        (error.code, error.limit.map(|limit| *limit)),
        (
            ErrorCode::LimitExceeded,
            Some(LimitInfo {
                name: "client_document_bytes".to_owned(),
                max: 2_000_000,
                actual: 2_000_011,
            })
        )
    );
    assert_eq!(get(&client, "workspace.snapshot.v1").await.unwrap(), stored);
    assert_eq!(
        set(&client, "workspace.snapshot.other", json!([]))
            .await
            .unwrap()
            .value,
        json!([])
    );
}

#[tokio::test]
async fn an_oversized_document_of_any_key_is_refused() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let stored = set(&client, "remote.machines", json!({"a": 1}))
        .await
        .unwrap();
    let large = json!({"text": "x".repeat(2_000_000)});
    let error = server_error(set(&client, "remote.machines", large).await);
    assert_eq!(error.code, ErrorCode::LimitExceeded, "{error:?}");
    assert_eq!(
        error.limit.map(|limit| (limit.max, limit.actual)),
        Some((2_000_000, 2_000_011))
    );
    assert_eq!(get(&client, "remote.machines").await.unwrap(), stored);
}

#[tokio::test]
async fn each_app_has_its_own_document_under_one_key() {
    let daemon = Daemon::start(DaemonOptions::default());
    let minicode = daemon.connect().await;
    let minibot = daemon
        .connect_app(minicode_protocol::AppId::new("minibot"))
        .await;
    let mut watched = minibot
        .subscribe::<ClientDocumentTopic>(ClientDocumentKey {
            app: None,
            key: "shared".to_owned(),
        })
        .await
        .unwrap();
    let (empty, _) = snapshot(&mut watched).await;
    set(&minicode, "shared", json!({ "theme": "dark" }))
        .await
        .unwrap();
    set(&minibot, "shared", json!({ "theme": "light" }))
        .await
        .unwrap();
    assert_eq!(
        get(&minicode, "shared").await.unwrap().value,
        json!({ "theme": "dark" })
    );
    assert_eq!(
        get(&minibot, "shared").await.unwrap().value,
        json!({ "theme": "light" })
    );
    let (next, _) = event(&mut watched).await;
    assert_eq!(
        (empty.value, next.value),
        (Value::Null, json!({ "theme": "light" }))
    );
}
