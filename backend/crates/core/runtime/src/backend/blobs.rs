use minicode_kernel::LogCause;
use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use sha2::{Digest, Sha256};
use tokio::sync::OwnedMutexGuard;
use tokio_util::sync::CancellationToken;

use crate::blobs::{
    BlobChunk, BlobId, BlobLimit, BlobMeta, BlobOwner, BlobStore, NewBlob, decode_base64,
};
use crate::receipts::RETENTION_MS;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{Clock, LimitExceeded, testing};
use minicode_platform::fs::{
    check_private, create_private_file, ensure_private_dir, open_private_rw_no_follow,
    open_read_no_follow, sync_dir,
};
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::AppId;
use minicode_protocol::blobs::{
    BlobReadParams, BlobReadResult, BlobUploadParams, BlobUploadResult,
};

const FOLDER: &str = "blobs";

pub(crate) const UPLOAD_LIMIT: BlobLimit = BlobLimit {
    name: "blob_upload_bytes",
    max: 20 * 1024 * 1024,
};

const CHUNK_LIMIT: BlobLimit = BlobLimit {
    name: "blob_chunk_bytes",
    max: 512 * 1024,
};

pub(crate) const READ_BYTES: u64 = CHUNK_LIMIT.max / 3 * 3;

const NAME_CHARS: u64 = 255;
const MIME_CHARS: u64 = 128;

const SWEEP_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

const HASH_BUFFER: usize = 64 * 1024;

const CHUNK_AFTER_FSYNC: &str = "blobs.chunk.after_fsync";

pub(crate) fn folder(data_dir: &Path) -> PathBuf {
    data_dir.join(FOLDER)
}

pub struct Blobs {
    store: Store,
    dir: PathBuf,
    clock: Clock,
    locks: Locks,
    faulted: AtomicBool,
}

impl Blobs {
    pub fn new(store: Store, data_dir: &Path, clock: Clock) -> Arc<Blobs> {
        Arc::new(Blobs {
            store,
            dir: folder(data_dir),
            clock,
            locks: Locks::default(),
            faulted: AtomicBool::new(false),
        })
    }

    async fn row(&self, id: &BlobId) -> Result<Option<Row>, BackendError> {
        let id = id.clone();
        self.store
            .read(move |conn| Ok(row(conn, &id)?))
            .await
            .map_err(storage)
    }

    async fn insert(&self, new: &NewBlob) -> Result<Option<BlobMeta>, BackendError> {
        let meta = BlobMeta {
            id: new.id.clone(),
            name: new.name.clone(),
            mime_type: new.mime_type.clone(),
            size: new.size,
            received: 0,
            sha256: None,
            created_at: self.clock.now_ms(),
            app: new.app,
        };
        let app = new.app;
        self.store
            .write(move |tx| {
                if row(tx, &meta.id)?.is_some() {
                    return Ok(None);
                }
                tx.execute(
                    "INSERT INTO blobs (id, name, mime_type, size, received, created_at, app) \
                     VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6)",
                    params![
                        meta.id.as_str(),
                        meta.name,
                        meta.mime_type,
                        to_sql(meta.size),
                        meta.created_at,
                        app.as_ref().map(AppId::as_str)
                    ],
                )?;
                Ok(Some(meta))
            })
            .await
            .map_err(storage)
    }

    async fn record(
        &self,
        id: &BlobId,
        before: u64,
        received: u64,
        sha256: Option<String>,
    ) -> Result<(), BackendError> {
        let key = id.clone();
        let updated = self
            .store
            .write(move |tx| {
                Ok(tx.execute(
                    "UPDATE blobs SET received = ?1, sha256 = ?2 \
                     WHERE id = ?3 AND received = ?4 AND deleting = 0",
                    params![to_sql(received), sha256, key.as_str(), to_sql(before)],
                )?)
            })
            .await
            .map_err(storage)?;
        if updated == 1 {
            Ok(())
        } else {
            Err(BackendError::new(
                ErrorCode::Internal,
                format!("blob {id} changed while its chunk was written"),
            ))
        }
    }

    async fn append(
        &self,
        meta: BlobMeta,
        offset: u64,
        bytes: &[u8],
    ) -> Result<BlobMeta, BackendError> {
        let end = offset + bytes.len() as u64;
        let (dir, path, data) = (self.dir.clone(), self.path(&meta.id), bytes.to_vec());
        let (received, size) = (meta.received, meta.size);
        let sha256 = blocking(move || {
            ensure_folder(&dir)?;
            let (file, created) = open_private_rw_no_follow(&path)
                .map_err(|error| io_failed("open", &path, &error))?;
            let length = file
                .metadata()
                .map_err(|error| io_failed("inspect", &path, &error))?
                .len();
            if length < received {
                return Err(BackendError::new(
                    ErrorCode::Internal,
                    format!(
                        "{} holds {length} bytes, fewer than the {received} its row records",
                        path.display()
                    ),
                ));
            }
            file.set_len(received)
                .and_then(|()| file.write_all_at(&data, offset))
                .and_then(|()| file.sync_data())
                .map_err(|error| io_failed("write", &path, &error))?;
            if created {
                sync_folder(&dir)?;
            }
            if end == size {
                hash(&file, size)
                    .map(Some)
                    .map_err(|error| io_failed("read", &path, &error))
            } else {
                Ok(None)
            }
        })
        .await?;
        if testing::fault(CHUNK_AFTER_FSYNC) && !self.faulted.swap(true, Ordering::SeqCst) {
            return Err(BackendError::new(
                ErrorCode::Internal,
                format!("test fault {CHUNK_AFTER_FSYNC}"),
            ));
        }
        self.record(&meta.id, received, end, sha256.clone()).await?;
        Ok(BlobMeta {
            received: end,
            sha256,
            ..meta
        })
    }

    async fn holds(&self, id: &BlobId, offset: u64, bytes: &[u8]) -> Result<bool, BackendError> {
        let (path, data) = (self.path(id), bytes.to_vec());
        blocking(move || {
            let file =
                open_read_no_follow(&path).map_err(|error| io_failed("open", &path, &error))?;
            let mut existing = vec![0; data.len()];
            file.read_exact_at(&mut existing, offset)
                .map_err(|error| io_failed("read", &path, &error))?;
            Ok(existing == data)
        })
        .await
    }

    async fn put_locked(
        &self,
        new: &NewBlob,
        bytes: Bytes,
        owner: Option<BlobOwner>,
    ) -> Result<BlobMeta, BackendError> {
        let Some(meta) = self.insert(new).await? else {
            return Err(BackendError::new(
                ErrorCode::Conflict,
                format!("blob id {} is in use", new.id),
            ));
        };
        let (dir, path) = (self.dir.clone(), self.path(&new.id));
        let written = blocking(move || {
            ensure_folder(&dir)?;
            let file =
                create_private_file(&path).map_err(|error| io_failed("create", &path, &error))?;
            file.write_all_at(&bytes, 0)
                .and_then(|()| file.sync_data())
                .map_err(|error| io_failed("write", &path, &error))?;
            sync_folder(&dir)?;
            Ok(hex::encode(Sha256::digest(&bytes)))
        })
        .await;
        let sha256 = match written {
            Ok(sha256) => sha256,
            Err(error) => {
                if let Err(failure) = self.remove(&new.id).await {
                    removal_failed(&new.id, &failure);
                }
                return Err(error);
            }
        };
        let (id, size, hash) = (new.id.clone(), new.size, sha256.clone());
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE blobs SET received = ?1, sha256 = ?2 WHERE id = ?3",
                    params![to_sql(size), hash, id.as_str()],
                )?;
                if let Some(owner) = &owner {
                    add_ref(tx, &id, owner)?;
                }
                Ok(())
            })
            .await
            .map_err(storage)?;
        Ok(BlobMeta {
            received: new.size,
            sha256: Some(sha256),
            ..meta
        })
    }

    async fn collect_one(&self, id: &BlobId) -> Result<(), BackendError> {
        let _held = self.locks.hold(id).await;
        self.remove(id).await
    }

    async fn remove(&self, id: &BlobId) -> Result<(), BackendError> {
        let key = id.clone();
        let marked = self
            .store
            .write(move |tx| {
                Ok(tx.execute(
                    "UPDATE blobs SET deleting = 1 WHERE id = ?1 \
                     AND NOT EXISTS (SELECT 1 FROM blob_refs WHERE blob_id = ?1)",
                    [key.as_str()],
                )?)
            })
            .await
            .map_err(storage)?;
        if marked == 0 {
            return Ok(());
        }
        let path = self.path(id);
        blocking(move || match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io_failed("remove", &path, &error)),
        })
        .await?;
        let key = id.clone();
        self.store
            .write(move |tx| {
                tx.execute(
                    "DELETE FROM blobs WHERE id = ?1 AND deleting = 1",
                    [key.as_str()],
                )?;
                Ok(())
            })
            .await
            .map_err(storage)
    }
}

#[async_trait]
impl BlobStore for Blobs {
    async fn write_chunk(
        &self,
        new: &NewBlob,
        offset: u64,
        bytes: &[u8],
    ) -> Result<BlobMeta, BackendError> {
        within(new)?;
        let length = bytes.len() as u64;
        let end = offset
            .checked_add(length)
            .filter(|end| *end <= new.size)
            .ok_or_else(|| {
                BackendError::new(
                    ErrorCode::BadRequest,
                    format!(
                        "a chunk of {length} bytes at offset {offset} ends past blob {}'s {} bytes",
                        new.id, new.size
                    ),
                )
            })?;
        let _held = self.locks.hold(&new.id).await;
        let meta = match self.row(&new.id).await? {
            Some(row) if row.meta.app != new.app && offset == 0 => return Err(unknown(&new.id)),
            Some(row) if row.meta.app != new.app => return Err(gap(&new.id, 0, offset)),
            Some(row) if row.deleting => return Err(removed(&new.id)),
            Some(row) => {
                declared_alike(&row.meta, new)?;
                row.meta
            }
            None if offset == 0 => self.insert(new).await?.ok_or_else(|| removed(&new.id))?,
            None => return Err(gap(&new.id, 0, offset)),
        };
        if !meta.complete() && offset == meta.received {
            return self.append(meta, offset, bytes).await;
        }
        if end > meta.received {
            return Err(gap(&new.id, meta.received, offset));
        }
        if !self.holds(&new.id, offset, bytes).await? {
            return Err(BackendError::new(
                ErrorCode::Conflict,
                format!(
                    "the chunk at offset {offset} differs from the bytes blob {} already holds",
                    new.id
                ),
            )
            .with_reason("blob_chunk_mismatch"));
        }
        Ok(meta)
    }

    async fn put(
        &self,
        new: NewBlob,
        bytes: Bytes,
        owner: Option<BlobOwner>,
    ) -> Result<BlobMeta, BackendError> {
        within(&new)?;
        if bytes.len() as u64 != new.size {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                format!(
                    "blob {} declares {} bytes and carries {}",
                    new.id,
                    new.size,
                    bytes.len()
                ),
            ));
        }
        let _held = self.locks.hold(&new.id).await;
        self.put_locked(&new, bytes, owner).await
    }

    async fn read(
        &self,
        id: &BlobId,
        offset: u64,
        max_len: u64,
    ) -> Result<BlobChunk, BackendError> {
        check_read_len(max_len)?;
        let meta = self.meta(id).await?;
        if !meta.complete() {
            return Err(BackendError::new(
                ErrorCode::NotFound,
                format!("blob {id} is still uploading"),
            ));
        }
        let size = meta.size;
        let remaining = size.checked_sub(offset).ok_or_else(|| {
            BackendError::new(
                ErrorCode::BadRequest,
                format!("offset {offset} is past blob {id}'s {size} bytes"),
            )
        })?;
        let length = if remaining <= max_len {
            remaining
        } else {
            max_len - max_len % 3
        };
        if length == 0 && remaining > 0 {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                format!("a read of {max_len} bytes returns nothing; ask for at least 3"),
            ));
        }
        let path = self.path(id);
        let missing = id.clone();
        let data = blocking(move || {
            let file = match open_read_no_follow(&path) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return Err(BackendError::new(
                        ErrorCode::NotFound,
                        format!("blob {missing} is gone"),
                    ));
                }
                Err(error) => return Err(io_failed("open", &path, &error)),
            };
            let found = file
                .metadata()
                .map_err(|error| io_failed("inspect", &path, &error))?
                .len();
            if found != size {
                return Err(BackendError::new(
                    ErrorCode::Internal,
                    format!(
                        "{} holds {found} bytes, but its blob has {size}",
                        path.display()
                    ),
                ));
            }
            let mut data = vec![0; usize::try_from(length).unwrap_or(usize::MAX)];
            file.read_exact_at(&mut data, offset)
                .map_err(|error| io_failed("read", &path, &error))?;
            Ok(data)
        })
        .await?;
        Ok(BlobChunk {
            data: Bytes::from(data),
            offset: offset + length,
            size,
        })
    }

    async fn meta(&self, id: &BlobId) -> Result<BlobMeta, BackendError> {
        match self.row(id).await? {
            Some(row) if !row.deleting => Ok(row.meta),
            _ => Err(unknown(id)),
        }
    }

    fn path(&self, id: &BlobId) -> PathBuf {
        self.dir.join(id.as_str())
    }

    fn bind(
        &self,
        tx: &Transaction<'_>,
        ids: &[BlobId],
        owner: &BlobOwner,
        app: Option<AppId>,
    ) -> Result<(), BackendError> {
        for id in ids {
            match row(tx, id).map_err(rusqlite_failed)? {
                Some(row)
                    if app.is_some() && row.meta.app.is_some_and(|blob| Some(blob) != app) =>
                {
                    return Err(unknown(id));
                }
                Some(row) if !row.deleting && row.meta.complete() => {}
                Some(row) if !row.deleting => {
                    return Err(BackendError::new(
                        ErrorCode::NotFound,
                        format!("blob {id} is still uploading"),
                    ));
                }
                _ => return Err(unknown(id)),
            }
            add_ref(tx, id, owner).map_err(rusqlite_failed)?;
            if matches!(owner, BlobOwner::Note(_)) {
                tx.execute(
                    "UPDATE blobs SET app = NULL WHERE id = ?1 AND NOT EXISTS \
                     (SELECT 1 FROM blob_refs WHERE blob_id = ?1 AND owner_kind != 'note')",
                    [id.as_str()],
                )
                .map_err(rusqlite_failed)?;
            }
        }
        Ok(())
    }

    fn unbind(
        &self,
        tx: &Transaction<'_>,
        owner: &BlobOwner,
        ids: Option<&[BlobId]>,
    ) -> Result<Vec<BlobId>, BackendError> {
        let dropped = drop_refs(tx, owner, ids).map_err(rusqlite_failed)?;
        let mut left = Vec::new();
        for id in dropped {
            let marked = tx
                .execute(
                    "UPDATE blobs SET deleting = 1 WHERE id = ?1 \
                     AND NOT EXISTS (SELECT 1 FROM blob_refs WHERE blob_id = ?1)",
                    [id.as_str()],
                )
                .map_err(rusqlite_failed)?;
            if marked > 0 {
                left.push(id);
            }
        }
        Ok(left)
    }

    fn unbind_and_keep(
        &self,
        tx: &Transaction<'_>,
        owner: &BlobOwner,
        ids: &[BlobId],
    ) -> Result<(), BackendError> {
        drop_refs(tx, owner, Some(ids))
            .map(drop)
            .map_err(rusqlite_failed)
    }

    async fn collect(&self, ids: Vec<BlobId>) {
        for id in ids {
            if let Err(error) = self.collect_one(&id).await {
                removal_failed(&id, &error);
            }
        }
    }
}

pub(crate) async fn sweep(
    store: &Store,
    blobs: &dyn BlobStore,
    now: i64,
) -> Result<usize, BackendError> {
    let cutoff = now - RETENTION_MS;
    let found: Vec<String> = store
        .read(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT id FROM blobs WHERE deleting = 1 OR (created_at < ?1 \
                 AND NOT EXISTS (SELECT 1 FROM blob_refs WHERE blob_id = blobs.id))",
            )?;
            let ids = stmt
                .query_map([cutoff], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            Ok(ids)
        })
        .await
        .map_err(storage)?;
    let ids = found
        .iter()
        .map(|id| BlobId::parse(id))
        .collect::<Result<Vec<_>, _>>()?;
    let count = ids.len();
    blobs.collect(ids).await;
    Ok(count)
}

pub(crate) async fn sweep_daily(
    store: Store,
    blobs: Arc<dyn BlobStore>,
    clock: Clock,
    stopped: CancellationToken,
) {
    loop {
        match sweep(&store, &*blobs, clock.now_ms()).await {
            Ok(removed) => tracing::info!(
                event = "blobs.sweep",
                subsystem = "blobs",
                outcome = "ok",
                removed,
                "swept unreferenced blobs"
            ),
            Err(error) => tracing::warn!(
                error_kind = %error.cause(),
                event = "blobs.sweep",
                subsystem = "blobs",
                outcome = "error",
                "cannot sweep unreferenced blobs: {error}"
            ),
        }
        tokio::select! {
            () = stopped.cancelled() => return,
            () = tokio::time::sleep(SWEEP_EVERY) => {}
        }
    }
}

pub(crate) async fn upload(
    blobs: &dyn BlobStore,
    app: AppId,
    params: BlobUploadParams,
) -> Result<BlobUploadResult, BackendError> {
    let id = BlobId::parse(&params.id)?;
    label(&params.name, "name", "blob_name_chars", NAME_CHARS)?;
    label(
        &params.mime_type,
        "MIME type",
        "blob_mime_chars",
        MIME_CHARS,
    )?;
    let bytes = decode_base64(&params.data, &CHUNK_LIMIT)?;
    let new = NewBlob {
        id,
        name: params.name,
        mime_type: params.mime_type,
        size: params.size,
        limit: UPLOAD_LIMIT,
        app: Some(app),
    };
    let meta = blobs.write_chunk(&new, params.offset, &bytes).await?;
    Ok(BlobUploadResult {
        complete: meta.complete(),
        id: params.id,
        offset: meta.received,
    })
}

fn check_read_len(max_len: u64) -> Result<(), BackendError> {
    if max_len > READ_BYTES {
        return Err(BackendError::limit(
            LimitExceeded {
                name: "blob_read_bytes",
                limit: READ_BYTES,
                actual: max_len,
            },
            "A blob read asks for too many bytes.",
        ));
    }
    Ok(())
}

pub(crate) async fn read(
    blobs: &dyn BlobStore,
    app: AppId,
    params: BlobReadParams,
) -> Result<BlobReadResult, BackendError> {
    let id = BlobId::parse(&params.id)?;
    let length = params.length.unwrap_or(READ_BYTES);
    check_read_len(length)?;
    let meta = blobs.meta(&id).await?;
    if meta.app.is_some_and(|blob| blob != app) {
        return Err(unknown(&id));
    }
    let chunk = blobs.read(&id, params.offset, length).await?;
    Ok(BlobReadResult {
        data: STANDARD.encode(&chunk.data),
        offset: chunk.offset,
        size: chunk.size,
        name: meta.name,
        mime_type: meta.mime_type,
    })
}

struct Row {
    meta: BlobMeta,
    deleting: bool,
}

fn row(conn: &Connection, id: &BlobId) -> rusqlite::Result<Option<Row>> {
    conn.query_row(
        "SELECT name, mime_type, size, received, sha256, created_at, deleting, app \
         FROM blobs WHERE id = ?1",
        [id.as_str()],
        |row| {
            Ok(Row {
                meta: BlobMeta {
                    id: id.clone(),
                    name: row.get(0)?,
                    mime_type: row.get(1)?,
                    size: from_sql(row.get(2)?),
                    received: from_sql(row.get(3)?),
                    sha256: row.get(4)?,
                    created_at: row.get(5)?,
                    app: row
                        .get::<_, Option<String>>(7)?
                        .map(|app| {
                            app.parse::<AppId>().map_err(|error| {
                                rusqlite::Error::FromSqlConversionFailure(
                                    7,
                                    rusqlite::types::Type::Text,
                                    error.into(),
                                )
                            })
                        })
                        .transpose()?,
                },
                deleting: row.get::<_, i64>(6)? != 0,
            })
        },
    )
    .optional()
}

fn to_sql(bytes: u64) -> i64 {
    i64::try_from(bytes).unwrap_or(i64::MAX)
}

fn from_sql(bytes: i64) -> u64 {
    u64::try_from(bytes).unwrap_or(0)
}

fn add_ref(tx: &Transaction<'_>, id: &BlobId, owner: &BlobOwner) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT OR IGNORE INTO blob_refs (blob_id, owner_kind, owner_id) VALUES (?1, ?2, ?3)",
        params![id.as_str(), owner.kind(), owner.id()],
    )?;
    Ok(())
}

fn drop_refs(
    tx: &Transaction<'_>,
    owner: &BlobOwner,
    ids: Option<&[BlobId]>,
) -> rusqlite::Result<Vec<BlobId>> {
    let Some(ids) = ids else {
        let mut stmt =
            tx.prepare("SELECT blob_id FROM blob_refs WHERE owner_kind = ?1 AND owner_id = ?2")?;
        let held: Vec<String> = stmt
            .query_map(params![owner.kind(), owner.id()], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        tx.execute(
            "DELETE FROM blob_refs WHERE owner_kind = ?1 AND owner_id = ?2",
            params![owner.kind(), owner.id()],
        )?;
        return Ok(held
            .iter()
            .filter_map(|id| BlobId::parse(id).ok())
            .collect());
    };
    let mut dropped = Vec::new();
    for id in ids {
        let deleted = tx.execute(
            "DELETE FROM blob_refs WHERE blob_id = ?1 AND owner_kind = ?2 AND owner_id = ?3",
            params![id.as_str(), owner.kind(), owner.id()],
        )?;
        if deleted > 0 {
            dropped.push(id.clone());
        }
    }
    Ok(dropped)
}

fn within(new: &NewBlob) -> Result<(), BackendError> {
    if new.size > new.limit.max {
        return Err(BackendError::limit(
            LimitExceeded {
                name: new.limit.name,
                limit: new.limit.max,
                actual: new.size,
            },
            "The blob is too large.",
        ));
    }
    Ok(())
}

fn declared_alike(stored: &BlobMeta, new: &NewBlob) -> Result<(), BackendError> {
    let differs = [
        ("size", stored.size != new.size),
        ("name", stored.name != new.name),
        ("MIME type", stored.mime_type != new.mime_type),
    ]
    .into_iter()
    .find_map(|(field, differs)| differs.then_some(field));
    match differs {
        None => Ok(()),
        Some(field) => Err(BackendError::new(
            ErrorCode::Conflict,
            format!(
                "the chunk declares another {field} than blob {}'s first chunk",
                new.id
            ),
        )
        .with_reason("blob_chunk_mismatch")),
    }
}

fn label(value: &str, what: &str, limit: &'static str, max: u64) -> Result<(), BackendError> {
    if value.trim().is_empty() || value.contains('\0') {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            format!("a blob's {what} is not blank and holds no NUL"),
        ));
    }
    let chars = value.chars().count() as u64;
    if chars > max {
        return Err(BackendError::limit(
            LimitExceeded {
                name: limit,
                limit: max,
                actual: chars,
            },
            &format!("The blob's {what} is too long."),
        ));
    }
    Ok(())
}

fn gap(id: &BlobId, received: u64, offset: u64) -> BackendError {
    BackendError::new(
        ErrorCode::BadRequest,
        format!(
            "blob {id} holds {received} bytes; a chunk starts there or lies within them, not at \
             offset {offset}"
        ),
    )
}

fn unknown(id: &BlobId) -> BackendError {
    crate::blobs::unknown_blob(id)
}

fn removed(id: &BlobId) -> BackendError {
    BackendError::new(
        ErrorCode::NotFound,
        format!("blob {id} is being removed; upload it again under a new id"),
    )
}

fn removal_failed(id: &BlobId, error: &BackendError) {
    tracing::warn!(
        error_kind = %error.cause(),
        event = "blobs.collect",
        subsystem = "blobs",
        outcome = "error",
        blob = %id,
        "cannot remove an unreferenced blob; the next sweep does: {error}"
    );
}

fn ensure_folder(dir: &Path) -> Result<(), BackendError> {
    ensure_private_dir(dir).map_err(|error| io_failed("create", dir, &error))?;
    check_private(dir).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!("the blobs folder is refused: {error}"),
        )
    })
}

fn sync_folder(dir: &Path) -> Result<(), BackendError> {
    sync_dir(dir).map_err(|error| io_failed("sync", dir, &error))
}

fn hash(file: &File, size: u64) -> io::Result<String> {
    let mut digest = Sha256::new();
    let mut buffer = vec![0; HASH_BUFFER];
    let mut at = 0;
    while at < size {
        let want = usize::try_from(size - at).map_or(HASH_BUFFER, |left| left.min(HASH_BUFFER));
        file.read_exact_at(&mut buffer[..want], at)?;
        digest.update(&buffer[..want]);
        at += want as u64;
    }
    Ok(hex::encode(digest.finalize()))
}

async fn blocking<T: Send + 'static>(
    job: impl FnOnce() -> Result<T, BackendError> + Send + 'static,
) -> Result<T, BackendError> {
    tokio::task::spawn_blocking(job).await.map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!("a blob file task failed: {error}"),
        )
    })?
}

fn io_failed(what: &str, path: &Path, error: &io::Error) -> BackendError {
    let message = format!("cannot {what} {}: {error}", path.display());
    if minicode_platform::capacity::io_full(error) {
        return minicode_platform::capacity::storage_full(message);
    }
    BackendError::new(ErrorCode::Internal, message)
}

fn storage(error: StoreError) -> BackendError {
    error.internal("cannot read or write blobs")
}

fn rusqlite_failed(error: rusqlite::Error) -> BackendError {
    storage(StoreError::Sqlite(error))
}

#[derive(Default)]
struct Locks(Mutex<HashMap<BlobId, Arc<tokio::sync::Mutex<()>>>>);

struct Held<'a> {
    locks: &'a Locks,
    id: BlobId,
    guard: Option<OwnedMutexGuard<()>>,
}

impl Locks {
    async fn hold(&self, id: &BlobId) -> Held<'_> {
        let lock = Arc::clone(
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(id.clone())
                .or_default(),
        );
        Held {
            locks: self,
            id: id.clone(),
            guard: Some(lock.lock_owned().await),
        }
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        drop(self.guard.take());
        let mut locks = self.locks.0.lock().unwrap_or_else(PoisonError::into_inner);
        if locks
            .get(&self.id)
            .is_some_and(|lock| Arc::strong_count(lock) == 1)
        {
            locks.remove(&self.id);
        }
    }
}

#[cfg(test)]
mod tests;
