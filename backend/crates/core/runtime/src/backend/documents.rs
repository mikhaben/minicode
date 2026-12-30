use std::collections::HashMap;

use rusqlite::OptionalExtension;
use serde_json::{Map, Value};
use tokio::sync::{Mutex, watch};

use crate::TopicItem;
use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::AppId;
use minicode_protocol::backend::ClientDocument;

const WORKSPACE_SNAPSHOT: &str = "workspace.snapshot.v";

const CLIENT_DOCUMENT_BYTES: u64 = 2_000_000;

pub(super) struct Documents {
    channels: Mutex<HashMap<(AppId, String), Channel>>,
}

struct Channel {
    tx: watch::Sender<TopicItem>,
    version: u64,
}

impl Documents {
    pub(super) fn new() -> Documents {
        Documents {
            channels: Mutex::new(HashMap::new()),
        }
    }

    pub(super) async fn get(
        store: &Store,
        app: AppId,
        key: String,
    ) -> Result<ClientDocument, BackendError> {
        check_key(&key)?;
        store
            .read(move |conn| read(conn, app, key))
            .await
            .map_err(store_error)
    }

    pub(super) async fn set(
        &self,
        store: &Store,
        app: AppId,
        now: i64,
        key: String,
        value: Value,
        if_absent: bool,
    ) -> Result<ClientDocument, BackendError> {
        check_key(&key)?;
        let json = encode(&key, &value)?;
        let mut channels = self.channels.lock().await;
        let (document, written) = store
            .write(move |tx| {
                if if_absent {
                    let current = read(tx, app, key.clone())?;
                    if current.updated_at.is_some() {
                        return Ok((current, false));
                    }
                }
                upsert(tx, app, &key, &json, now)?;
                Ok((
                    ClientDocument {
                        key,
                        value,
                        updated_at: Some(now),
                    },
                    true,
                ))
            })
            .await
            .map_err(store_error)?;
        if written {
            publish(&mut channels, app, &document);
        }
        Ok(document)
    }

    pub(super) async fn update(
        &self,
        store: &Store,
        app: AppId,
        now: i64,
        key: String,
        entry: String,
        value: Value,
    ) -> Result<ClientDocument, BackendError> {
        check_key(&key)?;
        let mut channels = self.channels.lock().await;
        let document = store
            .write(move |tx| {
                let current = read(tx, app, key)?;
                let mut entries = match current.value {
                    Value::Object(entries) => entries,
                    Value::Null if current.updated_at.is_none() => Map::new(),
                    _ => return Ok(Err(not_an_object(&current.key))),
                };
                if value.is_null() {
                    entries.shift_remove(&entry);
                } else {
                    entries.insert(entry, value);
                }
                let value = Value::Object(entries);
                let json = match encode(&current.key, &value) {
                    Ok(json) => json,
                    Err(refused) => return Ok(Err(refused)),
                };
                upsert(tx, app, &current.key, &json, now)?;
                Ok(Ok(ClientDocument {
                    key: current.key,
                    value,
                    updated_at: Some(now),
                }))
            })
            .await
            .map_err(store_error)??;
        publish(&mut channels, app, &document);
        Ok(document)
    }

    pub(super) async fn watch(
        &self,
        store: &Store,
        app: AppId,
        key: String,
    ) -> Result<watch::Receiver<TopicItem>, BackendError> {
        let mut channels = self.channels.lock().await;
        channels.retain(|_, channel| channel.tx.receiver_count() > 0);
        let at = (app, key);
        if let Some(channel) = channels.get(&at) {
            return Ok(channel.tx.subscribe());
        }
        let document = Documents::get(store, app, at.1.clone()).await?;
        let (tx, rx) = watch::channel(item(&document, 0));
        channels.insert(at, Channel { tx, version: 0 });
        Ok(rx)
    }
}

fn publish(
    channels: &mut HashMap<(AppId, String), Channel>,
    app: AppId,
    document: &ClientDocument,
) {
    channels.retain(|_, channel| channel.tx.receiver_count() > 0);
    let Some(channel) = channels.get_mut(&(app, document.key.clone())) else {
        return;
    };
    let next = item(document, channel.version + 1);
    if channel.tx.send_if_modified(|current| {
        let changed = current.data != next.data;
        if changed {
            *current = next;
        }
        changed
    }) {
        channel.version += 1;
    }
}

fn item(document: &ClientDocument, version: u64) -> TopicItem {
    TopicItem {
        data: serde_json::to_value(document)
            .expect("a client document is plain JSON and always serializes")
            .into(),
        cursor: version.to_string(),
    }
}

fn read(
    conn: &rusqlite::Connection,
    app: AppId,
    key: String,
) -> Result<ClientDocument, StoreError> {
    let row: Option<(String, i64)> = conn
        .query_row(
            "SELECT value_json, updated_at FROM client_documents WHERE app = ?1 AND key = ?2",
            [app.as_str(), &key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((json, updated_at)) = row else {
        return Ok(ClientDocument {
            key,
            value: Value::Null,
            updated_at: None,
        });
    };
    let value = serde_json::from_str(&json).map_err(|error| StoreError::Decode {
        what: format!("client document {key}: {error}"),
    })?;
    Ok(ClientDocument {
        key,
        value,
        updated_at: Some(updated_at),
    })
}

fn upsert(
    tx: &rusqlite::Connection,
    app: AppId,
    key: &str,
    json: &str,
    now: i64,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO client_documents (app, key, value_json, updated_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (app, key) DO UPDATE SET value_json = excluded.value_json,
                                              updated_at = excluded.updated_at",
        rusqlite::params![app.as_str(), key, json, now],
    )?;
    Ok(())
}

fn encode(key: &str, value: &Value) -> Result<String, BackendError> {
    let json = serde_json::to_string(value).expect("a JSON value always serializes");
    if key.starts_with(WORKSPACE_SNAPSHOT) && !value.is_object() {
        return Err(not_an_object(key));
    }
    let bytes = u64::try_from(json.len()).unwrap_or(u64::MAX);
    if bytes > CLIENT_DOCUMENT_BYTES {
        return Err(BackendError::limit(
            LimitExceeded {
                name: "client_document_bytes",
                limit: CLIENT_DOCUMENT_BYTES,
                actual: bytes,
            },
            "the client document is too large to save;",
        ));
    }
    Ok(json)
}

fn check_key(key: &str) -> Result<(), BackendError> {
    if key.is_empty() {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            "a client document key is never empty",
        ));
    }
    Ok(())
}

fn not_an_object(key: &str) -> BackendError {
    BackendError::new(
        ErrorCode::BadRequest,
        format!("client document {key} must be a JSON object"),
    )
    .with_reason("not_an_object")
}

fn store_error(error: StoreError) -> BackendError {
    error.internal("client documents cannot use the store")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::backend::SCHEMA;

    fn store(dir: &tempfile::TempDir) -> Store {
        Store::open(
            &dir.path().join("host.db"),
            &[minicode_platform::store::ModuleSchema {
                id: "backend",
                schema: SCHEMA,
                migrations: &[],
            }],
        )
        .unwrap()
    }

    #[tokio::test]
    async fn a_document_one_client_writes_is_the_one_the_next_reads() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir);
        let documents = Documents::new();
        let key = "workspace.snapshot.v1".to_owned();

        let empty = Documents::get(&store, AppId::MINICODE, key.clone())
            .await
            .unwrap();
        assert_eq!((empty.value, empty.updated_at), (Value::Null, None));

        let first = json!({"tabs": ["a"], "title": "日本語"});
        let written = documents
            .set(
                &store,
                AppId::MINICODE,
                123,
                key.clone(),
                first.clone(),
                false,
            )
            .await
            .unwrap();
        assert_eq!(written.updated_at, Some(123));
        assert_eq!(
            Documents::get(&store, AppId::MINICODE, key.clone())
                .await
                .unwrap(),
            written
        );

        documents
            .set(
                &store,
                AppId::MINICODE,
                124,
                key.clone(),
                json!({"tabs": []}),
                false,
            )
            .await
            .unwrap();
        let read = Documents::get(&store, AppId::MINICODE, key).await.unwrap();
        assert_eq!(
            (read.value, read.updated_at),
            (json!({"tabs": []}), Some(124))
        );
    }

    #[tokio::test]
    async fn a_refused_workspace_snapshot_keeps_the_previous_one() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir);
        let documents = Documents::new();
        let key = "workspace.snapshot.v1".to_owned();
        documents
            .set(&store, AppId::MINICODE, 1, key.clone(), json!({}), false)
            .await
            .unwrap();

        let refused = documents
            .set(&store, AppId::MINICODE, 2, key.clone(), json!([]), false)
            .await
            .unwrap_err();
        assert_eq!(
            (refused.code, refused.reason.as_deref()),
            (ErrorCode::BadRequest, Some("not_an_object"))
        );

        for version in ["workspace.snapshot.v2", "workspace.snapshot.v123"] {
            let refused = documents
                .set(
                    &store,
                    AppId::MINICODE,
                    2,
                    version.to_owned(),
                    json!([]),
                    false,
                )
                .await
                .unwrap_err();
            assert_eq!(refused.reason.as_deref(), Some("not_an_object"));
            assert_eq!(
                Documents::get(&store, AppId::MINICODE, version.to_owned())
                    .await
                    .unwrap()
                    .updated_at,
                None
            );
        }
        for other in ["workspace.snapshot", "workspace.snapshot.other"] {
            documents
                .set(
                    &store,
                    AppId::MINICODE,
                    2,
                    other.to_owned(),
                    json!([]),
                    false,
                )
                .await
                .unwrap();
        }

        let large = json!({"text": "é".repeat(1_000_000)});
        let refused = documents
            .set(
                &store,
                AppId::MINICODE,
                3,
                key.clone(),
                large.clone(),
                false,
            )
            .await
            .unwrap_err();
        assert_eq!(refused.code, ErrorCode::LimitExceeded);
        assert!(
            refused
                .message
                .ends_with("client_document_bytes=2000000, asked for 2000011"),
            "{}",
            refused.message
        );
        let refused = documents
            .update(
                &store,
                AppId::MINICODE,
                4,
                key.clone(),
                "text".to_owned(),
                large["text"].clone(),
            )
            .await
            .unwrap_err();
        assert_eq!(
            refused.limit.map(|limit| (limit.max, limit.actual)),
            Some((2_000_000, 2_000_011))
        );

        let kept = Documents::get(&store, AppId::MINICODE, key).await.unwrap();
        assert_eq!((kept.value, kept.updated_at), (json!({}), Some(1)));

        let other_key = "remote.machines".to_owned();
        documents
            .set(
                &store,
                AppId::MINICODE,
                5,
                other_key.clone(),
                json!({"a": 1}),
                false,
            )
            .await
            .unwrap();
        let other_large = json!({"text": "x".repeat(2_000_000)});
        let refused = documents
            .set(
                &store,
                AppId::MINICODE,
                6,
                other_key.clone(),
                other_large,
                false,
            )
            .await
            .unwrap_err();
        assert_eq!(refused.code, ErrorCode::LimitExceeded);
        assert_eq!(
            refused.limit.map(|limit| (limit.max, limit.actual)),
            Some((2_000_000, 2_000_011))
        );
        let kept_other = Documents::get(&store, AppId::MINICODE, other_key)
            .await
            .unwrap();
        assert_eq!(
            (kept_other.value, kept_other.updated_at),
            (json!({"a": 1}), Some(5))
        );
    }

    #[tokio::test]
    async fn updates_to_different_entries_keep_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(&dir);
        let documents = Documents::new();
        let key = "remote.tabs".to_owned();

        documents
            .update(
                &store,
                AppId::MINICODE,
                1,
                key.clone(),
                "a".to_owned(),
                json!({"title": "A"}),
            )
            .await
            .unwrap();
        documents
            .update(
                &store,
                AppId::MINICODE,
                2,
                key.clone(),
                "b".to_owned(),
                json!({"title": "B"}),
            )
            .await
            .unwrap();
        let deleted = documents
            .update(
                &store,
                AppId::MINICODE,
                3,
                key.clone(),
                "a".to_owned(),
                Value::Null,
            )
            .await
            .unwrap();
        assert_eq!(deleted.value, json!({"b": {"title": "B"}}));
        assert_eq!(
            Documents::get(&store, AppId::MINICODE, key).await.unwrap(),
            deleted
        );

        documents
            .set(
                &store,
                AppId::MINICODE,
                4,
                "list".to_owned(),
                json!([1]),
                false,
            )
            .await
            .unwrap();
        let refused = documents
            .update(
                &store,
                AppId::MINICODE,
                5,
                "list".to_owned(),
                "a".to_owned(),
                json!(1),
            )
            .await
            .unwrap_err();
        assert_eq!(refused.reason.as_deref(), Some("not_an_object"));
        assert_eq!(
            Documents::get(&store, AppId::MINICODE, "list".to_owned())
                .await
                .unwrap()
                .value,
            json!([1])
        );
    }
}
