use std::sync::{Arc, Mutex, PoisonError};

use futures::FutureExt;
use futures::future::BoxFuture;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use minicode_kernel::LogCause;
use minicode_kernel::error::BackendError;
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::AppId;
use minicode_protocol::files::{FilesList, FilesListed, FilesRevisionTopic, SessionFile};
use minicode_protocol::sessions::{Block, ImageRef};
use minicode_runtime::{Module, ModuleContext, ModuleId, Registrar, TopicItem};
use minicode_sessions::api::{SessionEvent, SessionsApi, tx};
use minicode_transcript::turns::starts_turn;

#[derive(Clone)]
pub struct SessionFiles {
    sessions: SessionsApi,
    revision: Arc<watch::Sender<TopicItem>>,
}

impl SessionFiles {
    pub fn new(sessions: SessionsApi) -> SessionFiles {
        SessionFiles {
            sessions,
            revision: Arc::new(watch::channel(revision_item(0)).0),
        }
    }

    pub async fn list(
        &self,
        owner: AppId,
        session_id: &str,
    ) -> Result<Vec<SessionFile>, BackendError> {
        let ids = self.sessions.subtree(session_id).await?;
        self.sessions
            .store()
            .read(move |conn| {
                let Some(root) = ids.first() else {
                    return Ok(Ok(Vec::new()));
                };
                match tx::app(conn, root) {
                    Ok(app) if app == Some(owner) => {}
                    Ok(_) => return Ok(Ok(Vec::new())),
                    Err(error) => return Ok(Err(error)),
                }
                Ok(Ok(list(conn, &ids)?))
            })
            .await
            .map_err(store_failed)?
    }

    pub fn revisions(&self) -> watch::Receiver<TopicItem> {
        self.revision.subscribe()
    }
}

struct Found {
    turn: Option<i64>,
    ord: i64,
    file: SessionFile,
}

fn list(conn: &Connection, ids: &[String]) -> Result<Vec<SessionFile>, StoreError> {
    let mut found = Vec::new();
    for id in ids {
        let created_at: Option<i64> = conn
            .prepare_cached("SELECT created_at FROM sessions WHERE id = ?1")?
            .query_row([id], |row| row.get(0))
            .optional()?;
        let Some(created_at) = created_at else {
            continue;
        };
        let mut stmt = conn.prepare_cached(
            "SELECT ord, body FROM session_blocks WHERE session_id = ?1 \
             AND json_extract(body, '$.role') IN ('user', 'image') ORDER BY ord",
        )?;
        let mut rows = stmt.query([id])?;
        let mut turn: Option<(i64, i64)> = None;
        while let Some(row) = rows.next()? {
            let ord: i64 = row.get(0)?;
            let body: String = row.get(1)?;
            let block: Block = serde_json::from_str(&body).map_err(|error| StoreError::Decode {
                what: format!("block {ord} of session {id}: {error}"),
            })?;
            let (block_id, files) = match block {
                Block::User(user) => {
                    if starts_turn(&user)
                        && let Some(started_at) = user.started_at
                    {
                        turn = Some((ord, started_at));
                    }
                    if user.draft {
                        continue;
                    }
                    let files: Vec<_> = user
                        .attachments
                        .into_iter()
                        .map(|attachment| (None::<ImageRef>, Some(attachment)))
                        .collect();
                    (user.id, files)
                }
                Block::Image(image) => (image.id, vec![(Some(image.image), None)]),
                _ => continue,
            };
            for (index, (image, attachment)) in files.into_iter().enumerate() {
                found.push(Found {
                    turn: turn.map(|(ord, _)| ord),
                    ord,
                    file: SessionFile {
                        session_id: id.clone(),
                        block_id: block_id.clone(),
                        index: index as u32,
                        at: turn.map_or(created_at, |(_, at)| at),
                        image,
                        attachment,
                    },
                });
            }
        }
    }
    found.sort_by(|a, b| {
        b.file
            .at
            .cmp(&a.file.at)
            .then_with(|| a.file.session_id.cmp(&b.file.session_id))
            .then_with(|| b.turn.cmp(&a.turn))
            .then_with(|| a.ord.cmp(&b.ord))
            .then_with(|| a.file.index.cmp(&b.file.index))
    });
    Ok(found.into_iter().map(|found| found.file).collect())
}

fn carries_files(
    conn: &Connection,
    session_id: &str,
    revision: u64,
) -> Result<bool, rusqlite::Error> {
    conn.prepare_cached(
        "SELECT EXISTS (SELECT 1 FROM session_blocks WHERE session_id = ?1 AND revision = ?2 \
         AND CASE json_extract(body, '$.role') WHEN 'image' THEN 1 \
         WHEN 'user' THEN json_array_length(body, '$.attachments') > 0 ELSE 0 END)",
    )?
    .query_row(params![session_id, revision as i64], |row| row.get(0))
}

async fn follow(
    store: Store,
    mut events: Receiver<SessionEvent>,
    revision: Arc<watch::Sender<TopicItem>>,
    stop: CancellationToken,
) {
    loop {
        let event = tokio::select! {
            () = stop.cancelled() => return,
            event = events.recv() => event,
        };
        let advances = match event {
            Ok(SessionEvent::Changed {
                session_id,
                revision: saved,
                ..
            }) => store
                .read(move |conn| Ok(carries_files(conn, &session_id.0, saved)?))
                .await
                .unwrap_or_else(|error| {
                    tracing::warn!(
                        event = "files.revision",
                        subsystem = "files",
                        outcome = "error",
                        error_kind = %error.cause(),
                        "cannot tell whether a saved block carries a file, so open views list again: {error}"
                    );
                    true
                }),
            Ok(_) => false,
            Err(RecvError::Lagged(_)) => true,
            Err(RecvError::Closed) => return,
        };
        if advances {
            revision.send_modify(|item| {
                let next = item.cursor.parse::<u64>().unwrap_or(0) + 1;
                *item = revision_item(next);
            });
        }
    }
}

fn revision_item(revision: u64) -> TopicItem {
    TopicItem {
        data: json!({ "revision": revision }).into(),
        cursor: revision.to_string(),
    }
}

fn store_failed(error: StoreError) -> BackendError {
    error.internal("cannot list a session's files")
}

pub struct SessionFilesModule {
    service: SessionFiles,
    follower: Mutex<Option<(CancellationToken, JoinHandle<()>)>>,
}

impl SessionFilesModule {
    pub fn new(service: SessionFiles) -> Arc<SessionFilesModule> {
        Arc::new(SessionFilesModule {
            service,
            follower: Mutex::new(None),
        })
    }

    fn follower(&self) -> std::sync::MutexGuard<'_, Option<(CancellationToken, JoinHandle<()>)>> {
        self.follower.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Module for SessionFilesModule {
    const ID: ModuleId = "files";

    fn api(api: &mut Registrar<Self>) {
        api.method::<FilesList, _, _>(|m, ctx, params| async move {
            let owner = ctx.owner(params.app.as_ref())?;
            let files = m.service.list(owner, &params.session_id).await?;
            Ok(FilesListed { files })
        });
        api.watch_topic::<FilesRevisionTopic, _, _>(|m, _ctx, _params| async move {
            Ok(m.service.revisions())
        });
    }

    fn start(self: Arc<Self>, _ctx: ModuleContext) -> BoxFuture<'static, Result<(), BackendError>> {
        async move {
            let mut follower = self.follower();
            if follower.is_some() {
                return Ok(());
            }
            let stop = CancellationToken::new();
            let task = tokio::spawn(follow(
                self.service.sessions.store().clone(),
                self.service.sessions.events(),
                Arc::clone(&self.service.revision),
                stop.clone(),
            ));
            *follower = Some((stop, task));
            Ok(())
        }
        .boxed()
    }

    fn stop(&self) -> BoxFuture<'_, ()> {
        async move {
            let running = self.follower().take();
            if let Some((stop, task)) = running {
                stop.cancel();
                let _ = task.await;
            }
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests;
