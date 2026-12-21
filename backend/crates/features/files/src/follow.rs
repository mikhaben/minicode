use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use rusqlite::{Connection, params};
use serde_json::json;
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use minicode_kernel::LogCause;
use minicode_platform::store::{Store, StoreError};
use minicode_runtime::TopicItem;
use minicode_sessions::api::SessionEvent;

use super::{Carried, FILE_BLOCKS, carried, decode, revision_item};

pub(crate) const FOLLOWED_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Files(pub(crate) HashMap<String, u64>);

impl Files {
    fn bytes(&self) -> usize {
        self.0
            .keys()
            .map(|block_id| block_id.len() + size_of::<u64>())
            .sum()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Observed {
    Gone,
    Seen { files: Files, changed: bool },
}

pub(crate) struct Followed {
    budget: usize,
    bytes: usize,
    tick: u64,
    sessions: HashMap<String, (u64, Files)>,
}

impl Followed {
    pub(crate) fn new(budget: usize) -> Followed {
        Followed {
            budget,
            bytes: 0,
            tick: 0,
            sessions: HashMap::new(),
        }
    }

    pub(crate) fn get(&self, session_id: &str) -> Option<Files> {
        self.sessions
            .get(session_id)
            .map(|(_, files)| files.clone())
    }

    pub(crate) fn put(&mut self, session_id: String, files: Files) {
        self.forget(&session_id);
        self.tick += 1;
        self.bytes += session_id.len() + files.bytes();
        self.sessions.insert(session_id, (self.tick, files));
        while self.bytes > self.budget {
            let oldest = self
                .sessions
                .iter()
                .min_by_key(|(_, (tick, _))| *tick)
                .map(|(session_id, _)| session_id.clone());
            let Some(oldest) = oldest else {
                break;
            };
            self.forget(&oldest);
        }
    }

    pub(crate) fn forget(&mut self, session_id: &str) {
        if let Some((_, files)) = self.sessions.remove(session_id) {
            self.bytes -= session_id.len() + files.bytes();
        }
    }

    fn clear(&mut self) {
        self.sessions.clear();
        self.bytes = 0;
    }
}

fn fingerprint(files: &[Carried]) -> u64 {
    let mut hasher = DefaultHasher::new();
    for (image, attachment) in files {
        if let Some(image) = image {
            (
                0u8,
                &image.blob_id,
                &image.name,
                &image.mime_type,
                image.size,
                &image.alt,
            )
                .hash(&mut hasher);
        }
        if let Some(attachment) = attachment {
            (
                1u8,
                &attachment.blob_id,
                &attachment.path,
                &attachment.name,
                &attachment.mime_type,
                attachment.kind,
                attachment.size,
            )
                .hash(&mut hasher);
        }
    }
    hasher.finish()
}

fn written(conn: &Connection, session_id: &str, revision: u64) -> Result<Files, StoreError> {
    let mut stmt = conn.prepare_cached(
        "SELECT body FROM session_blocks WHERE session_id = ?1 AND revision = ?2 \
         AND CASE json_extract(body, '$.role') WHEN 'image' THEN 1 \
         WHEN 'user' THEN json_array_length(body, '$.attachments') > 0 ELSE 0 END",
    )?;
    let mut rows = stmt.query(params![session_id, revision as i64])?;
    let mut files = Files::default();
    while let Some(row) = rows.next()? {
        if let Some((block_id, held)) = carried(decode(session_id, &row.get::<_, String>(0)?)?) {
            files.0.insert(block_id, fingerprint(&held));
        }
    }
    Ok(files)
}

fn every(conn: &Connection, session_id: &str) -> Result<Files, StoreError> {
    let mut stmt = conn.prepare_cached(FILE_BLOCKS)?;
    let mut rows = stmt.query([session_id])?;
    let mut files = Files::default();
    while let Some(row) = rows.next()? {
        if let Some((block_id, held)) = carried(decode(session_id, &row.get::<_, String>(1)?)?) {
            files.0.insert(block_id, fingerprint(&held));
        }
    }
    Ok(files)
}

pub(crate) fn observe(
    conn: &Connection,
    session_id: &str,
    revision: u64,
    known: Option<Files>,
) -> Result<Observed, StoreError> {
    let exists = conn
        .prepare_cached("SELECT 1 FROM sessions WHERE id = ?1")?
        .exists([session_id])?;
    if !exists {
        return Ok(Observed::Gone);
    }
    let written = written(conn, session_id, revision)?;
    let Some(mut files) = known else {
        return Ok(Observed::Seen {
            changed: !written.0.is_empty(),
            files: every(conn, session_id)?,
        });
    };
    let mut changed = false;
    if !files.0.is_empty() {
        let ids: Vec<&String> = files.0.keys().collect();
        let present: HashMap<String, i64> = conn
            .prepare_cached(
                "SELECT block_id, revision FROM session_blocks WHERE session_id = ?1 \
                 AND block_id IN (SELECT value FROM json_each(?2))",
            )?
            .query_map(params![session_id, json!(ids).to_string()], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<Result<_, _>>()?;
        files.0.retain(|block_id, _| {
            let kept = written.0.contains_key(block_id)
                || present
                    .get(block_id)
                    .is_some_and(|stored| *stored != revision as i64);
            changed |= !kept;
            kept
        });
    }
    for (block_id, hash) in written.0 {
        changed |= files.0.insert(block_id, hash) != Some(hash);
    }
    Ok(Observed::Seen { files, changed })
}

pub(crate) async fn follow(
    store: Store,
    mut events: Receiver<SessionEvent>,
    revision: Arc<watch::Sender<TopicItem>>,
    stop: CancellationToken,
) {
    let mut followed = Followed::new(FOLLOWED_BYTES);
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
            }) => {
                let session_id = session_id.0;
                let known = followed.get(&session_id);
                let had_files = known.as_ref().is_none_or(|files| !files.0.is_empty());
                let id = session_id.clone();
                let read = store
                    .read(move |conn| observe(conn, &id, saved, known))
                    .await;
                match read {
                    Ok(Observed::Gone) => {
                        followed.forget(&session_id);
                        had_files
                    }
                    Ok(Observed::Seen { files, changed }) => {
                        followed.put(session_id, files);
                        changed
                    }
                    Err(error) => {
                        tracing::warn!(
                            event = "files.revision",
                            subsystem = "files",
                            outcome = "error",
                            error_kind = %error.cause(),
                            "cannot tell whether a save changed a session's files, so open views list again: {error}"
                        );
                        followed.forget(&session_id);
                        true
                    }
                }
            }
            Ok(_) => false,
            Err(RecvError::Lagged(_)) => {
                followed.clear();
                true
            }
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

#[cfg(test)]
mod tests;
