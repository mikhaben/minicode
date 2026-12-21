use std::sync::{Arc, Mutex, PoisonError};

use futures::FutureExt;
use futures::future::BoxFuture;
use rusqlite::{Connection, OptionalExtension};
use serde_json::json;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use minicode_kernel::error::BackendError;
use minicode_platform::store::StoreError;
use minicode_protocol::AppId;
use minicode_protocol::files::{FilesList, FilesListed, FilesRevisionTopic, SessionFile};
use minicode_protocol::sessions::{Attachment, Block, ImageRef};
use minicode_runtime::{Module, ModuleContext, ModuleId, Registrar, TopicItem};
use minicode_sessions::api::{SessionsApi, tx};
use minicode_transcript::turns::starts_turn;

mod follow;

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

type Carried = (Option<ImageRef>, Option<Attachment>);

const FILE_BLOCKS: &str = "SELECT ord, body FROM session_blocks WHERE session_id = ?1 \
     AND json_extract(body, '$.role') IN ('user', 'image') ORDER BY ord";

fn decode(session_id: &str, body: &str) -> Result<Block, StoreError> {
    serde_json::from_str(body).map_err(|error| StoreError::Decode {
        what: format!("a block of session {session_id}: {error}"),
    })
}

fn carried(block: Block) -> Option<(String, Vec<Carried>)> {
    let (id, files) = match block {
        Block::User(user) if !user.draft => {
            let files: Vec<Carried> = user
                .attachments
                .into_iter()
                .map(|attachment| (None, Some(attachment)))
                .collect();
            (user.id, files)
        }
        Block::Image(image) => (image.id, vec![(Some(image.image), None)]),
        _ => return None,
    };
    (!files.is_empty()).then_some((id, files))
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
        let mut stmt = conn.prepare_cached(FILE_BLOCKS)?;
        let mut rows = stmt.query([id])?;
        let mut turn: Option<(i64, i64)> = None;
        while let Some(row) = rows.next()? {
            let ord: i64 = row.get(0)?;
            let block = decode(id, &row.get::<_, String>(1)?)?;
            if let Block::User(user) = &block
                && starts_turn(user)
                && let Some(started_at) = user.started_at
            {
                turn = Some((ord, started_at));
            }
            let Some((block_id, files)) = carried(block) else {
                continue;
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
            let task = tokio::spawn(follow::follow(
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
