use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;
use tokio::sync::watch;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{Clock, LimitExceeded};
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::AppId;
use minicode_protocol::artifacts::{
    Artifact, ArtifactKind, ArtifactSummary, ArtifactsGet, ArtifactsList, ArtifactsListed,
    ArtifactsRevisionTopic,
};
use minicode_runtime::{Module, ModuleId, Registrar, TopicItem};
use minicode_sessions::api::tx;
use minicode_sessions::ports::AgentLedger;

pub const BODY_CHARS: usize = 240_000;

pub const TITLE_CHARS: usize = 200;

pub const ID_CHARS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactSave {
    pub id: String,
    pub session_id: String,
    pub kind: ArtifactKind,
    pub title: String,
    pub body: String,
    pub source_cwd: Option<String>,
}

#[derive(Clone)]
pub struct ArtifactsService {
    store: Store,
    clock: Clock,
    lineage: Arc<dyn AgentLedger>,
    revision: Arc<watch::Sender<TopicItem>>,
}

impl ArtifactsService {
    pub fn new(store: Store, clock: Clock, lineage: Arc<dyn AgentLedger>) -> ArtifactsService {
        ArtifactsService {
            store,
            clock,
            lineage,
            revision: Arc::new(watch::channel(revision_item(0)).0),
        }
    }

    pub async fn get(&self, id: &str) -> Result<Option<Artifact>, BackendError> {
        let id = id.to_owned();
        self.store
            .read(move |conn| Ok(find(conn, &id)?))
            .await
            .map_err(store_failed)
    }

    pub async fn get_owned(
        &self,
        owner: AppId,
        id: &str,
    ) -> Result<Option<Artifact>, BackendError> {
        let id = id.to_owned();
        self.store
            .read(move |conn| {
                let Some(artifact) = find(conn, &id)? else {
                    return Ok(Ok(None));
                };
                let app = tx::app(conn, &artifact.summary.session_id);
                Ok(app.map(|app| (app == Some(owner)).then_some(artifact)))
            })
            .await
            .map_err(store_failed)?
    }

    pub async fn list(
        &self,
        owner: AppId,
        session_id: &str,
    ) -> Result<Vec<ArtifactSummary>, BackendError> {
        let (lineage, id) = (Arc::clone(&self.lineage), session_id.to_owned());
        self.store
            .read(move |conn| {
                match tx::app(conn, &id) {
                    Ok(app) if app == Some(owner) => {}
                    Ok(_) => return Ok(Ok(Vec::new())),
                    Err(error) => return Ok(Err(error)),
                }
                let mut ids = vec![id.clone()];
                ids.extend(descendants(lineage.as_ref(), conn, &id)?);
                Ok(Ok(list(conn, &ids)?))
            })
            .await
            .map_err(store_failed)?
    }

    pub async fn save(&self, save: ArtifactSave) -> Result<(Artifact, bool), BackendError> {
        check(&save)?;
        let now = self.clock.now_ms();
        let saved = self
            .store
            .write_job(move |tx| -> Result<(Artifact, bool), BackendError> {
                let current = find(tx, &save.id).map_err(sqlite_failed)?;
                if let Some(current) = &current {
                    if current.summary.session_id != save.session_id {
                        return Err(BackendError::new(
                            ErrorCode::Forbidden,
                            format!(
                                "artifact {} belongs to session {}",
                                save.id, current.summary.session_id
                            ),
                        )
                        .with_reason("artifact_owner"));
                    }
                    if current.summary.kind != save.kind {
                        return Err(BackendError::new(
                            ErrorCode::BadRequest,
                            format!(
                                "artifact {} is a {}; its kind never changes",
                                save.id,
                                current.summary.kind.as_str()
                            ),
                        )
                        .with_reason("artifact_kind"));
                    }
                }
                tx.execute(
                    "INSERT INTO artifacts (id, session_id, kind, title, body, source_cwd, \
                     created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7) \
                     ON CONFLICT (id) DO UPDATE SET title = excluded.title, \
                     body = excluded.body, updated_at = excluded.updated_at",
                    params![
                        save.id,
                        save.session_id,
                        save.kind.as_str(),
                        save.title,
                        save.body,
                        save.source_cwd,
                        now
                    ],
                )
                .map_err(sqlite_failed)?;
                let stored = find(tx, &save.id).map_err(sqlite_failed)?.ok_or_else(|| {
                    BackendError::new(
                        ErrorCode::Internal,
                        format!("artifact {} is missing right after its write", save.id),
                    )
                })?;
                Ok((stored, current.is_none()))
            })
            .await
            .map_err(store_failed)??;
        self.revision.send_modify(|item| {
            let next = item.cursor.parse::<u64>().unwrap_or(0) + 1;
            *item = revision_item(next);
        });
        Ok(saved)
    }

    pub fn revisions(&self) -> watch::Receiver<TopicItem> {
        self.revision.subscribe()
    }
}

fn check(save: &ArtifactSave) -> Result<(), BackendError> {
    if save.kind == ArtifactKind::Unknown {
        return Err(
            BackendError::new(ErrorCode::BadRequest, "an artifact is a document or html")
                .with_reason("artifact_kind"),
        );
    }
    let id_ok = (1..=ID_CHARS).contains(&save.id.len())
        && save
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if !id_ok {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            "an artifact id is 1-256 of letters, digits, - and _",
        )
        .with_reason("artifact_id"));
    }
    for (name, max, text, what) in [
        ("artifact_title_chars", TITLE_CHARS, &save.title, "title"),
        ("artifact_body_chars", BODY_CHARS, &save.body, "body"),
    ] {
        let chars = text.chars().count();
        if chars > max {
            let exceeded = LimitExceeded {
                name,
                limit: max as u64,
                actual: chars as u64,
            };
            return Err(BackendError::limit(
                exceeded,
                &format!("the artifact's {what} is too long:"),
            ));
        }
    }
    Ok(())
}

fn descendants(
    lineage: &dyn AgentLedger,
    conn: &Connection,
    id: &str,
) -> Result<Vec<String>, rusqlite::Error> {
    let mut found: Vec<String> = Vec::new();
    let mut stack = lineage.children(conn, id)?;
    while let Some(child) = stack.pop() {
        if child == id || found.contains(&child) {
            continue;
        }
        stack.extend(lineage.children(conn, &child)?);
        found.push(child);
    }
    Ok(found)
}

fn list(conn: &Connection, ids: &[String]) -> Result<Vec<ArtifactSummary>, rusqlite::Error> {
    let ids = serde_json::to_string(ids).unwrap_or_else(|_| "[]".to_owned());
    let mut stmt = conn.prepare_cached(
        "SELECT id, kind, title, session_id, source_cwd, created_at, updated_at FROM artifacts \
         WHERE session_id IN (SELECT value FROM json_each(?1)) \
         ORDER BY updated_at DESC, id ASC",
    )?;
    let rows = stmt.query_map([ids], summary)?;
    rows.collect()
}

fn find(conn: &Connection, id: &str) -> Result<Option<Artifact>, rusqlite::Error> {
    conn.prepare_cached(
        "SELECT id, kind, title, session_id, source_cwd, created_at, updated_at, body \
         FROM artifacts WHERE id = ?1",
    )?
    .query_row([id], |row| {
        Ok(Artifact {
            summary: summary(row)?,
            body: row.get(7)?,
        })
    })
    .optional()
}

fn summary(row: &rusqlite::Row<'_>) -> Result<ArtifactSummary, rusqlite::Error> {
    let kind: String = row.get(1)?;
    Ok(ArtifactSummary {
        id: row.get(0)?,
        kind: serde_json::from_value(json!(kind)).unwrap_or(ArtifactKind::Unknown),
        title: row.get(2)?,
        session_id: row.get(3)?,
        source_cwd: row.get(4)?,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

fn revision_item(revision: u64) -> TopicItem {
    TopicItem {
        data: json!({ "revision": revision }).into(),
        cursor: revision.to_string(),
    }
}

fn sqlite_failed(error: rusqlite::Error) -> BackendError {
    store_failed(StoreError::from(error))
}

fn store_failed(error: StoreError) -> BackendError {
    error.internal("cannot read or write artifacts")
}

pub struct ArtifactsModule {
    service: ArtifactsService,
}

impl ArtifactsModule {
    pub fn new(service: ArtifactsService) -> Arc<ArtifactsModule> {
        Arc::new(ArtifactsModule { service })
    }
}

impl Module for ArtifactsModule {
    const ID: ModuleId = "artifacts";
    const SCHEMA: &'static str = include_str!("schema.sql");

    fn api(api: &mut Registrar<Self>) {
        api.method::<ArtifactsList, _, _>(|m, ctx, params| async move {
            let owner = ctx.owner(params.app.as_ref())?;
            let artifacts = m.service.list(owner, &params.session_id).await?;
            Ok(ArtifactsListed { artifacts })
        });
        api.method::<ArtifactsGet, _, _>(|m, ctx, params| async move {
            let owner = ctx.owner(params.app.as_ref())?;
            m.service
                .get_owned(owner, &params.id)
                .await?
                .ok_or_else(|| {
                    BackendError::new(
                        ErrorCode::NotFound,
                        format!("artifact {} was not found", params.id),
                    )
                })
        });
        api.watch_topic::<ArtifactsRevisionTopic, _, _>(|m, _ctx, _params| async move {
            Ok(m.service.revisions())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE sessions (id TEXT PRIMARY KEY) STRICT;")
            .unwrap();
        conn.execute_batch(ArtifactsModule::SCHEMA).unwrap();
        for id in ["root", "child", "grandchild", "other"] {
            conn.execute("INSERT INTO sessions VALUES (?1)", [id])
                .unwrap();
        }
        conn
    }

    fn insert(conn: &Connection, id: &str, session: &str, at: i64) {
        conn.execute(
            "INSERT INTO artifacts VALUES (?1, ?2, 'document', ?1, 'body', NULL, ?3, ?3)",
            params![id, session, at],
        )
        .unwrap();
    }

    #[test]
    fn a_list_holds_the_named_sessions_newest_first_without_bodies() {
        let conn = conn();
        insert(&conn, "a", "root", 1);
        insert(&conn, "b", "grandchild", 3);
        insert(&conn, "c", "other", 4);
        insert(&conn, "d", "child", 2);
        let ids = ["root", "child", "grandchild"].map(str::to_owned);
        let listed = list(&conn, &ids).unwrap();
        let names: Vec<(&str, &str)> = listed
            .iter()
            .map(|item| (item.id.as_str(), item.session_id.as_str()))
            .collect();
        assert_eq!(names, [("b", "grandchild"), ("d", "child"), ("a", "root")]);
        let found = find(&conn, "a").unwrap().unwrap();
        assert_eq!(found.body, "body");
        assert_eq!(found.summary.kind, ArtifactKind::Document);
        conn.execute("DELETE FROM sessions WHERE id = 'root'", [])
            .unwrap();
        assert!(find(&conn, "a").unwrap().is_none(), "goes with its session");
    }

    #[test]
    fn a_save_names_the_limit_it_exceeds() {
        let save = |title: &str, body: String, id: &str| ArtifactSave {
            id: id.to_owned(),
            session_id: "root".to_owned(),
            kind: ArtifactKind::Html,
            title: title.to_owned(),
            body,
            source_cwd: None,
        };
        let long = "é".repeat(BODY_CHARS + 1);
        let refused = check(&save("T", long, "a")).unwrap_err();
        assert_eq!(refused.code, ErrorCode::LimitExceeded);
        assert!(
            refused
                .message
                .ends_with("artifact_body_chars=240000, asked for 240001"),
            "{}",
            refused.message
        );
        check(&save("T", "é".repeat(BODY_CHARS), "a")).unwrap();
        let refused = check(&save(&"t".repeat(201), String::new(), "a")).unwrap_err();
        assert!(
            refused
                .message
                .ends_with("artifact_title_chars=200, asked for 201")
        );
        let refused = check(&save("T", String::new(), "../x")).unwrap_err();
        assert_eq!(refused.reason.as_deref(), Some("artifact_id"));
    }
}
