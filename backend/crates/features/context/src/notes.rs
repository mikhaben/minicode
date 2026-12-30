use std::path::{Path, PathBuf};
use std::sync::Arc;

use bytes::Bytes;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use tokio::sync::{Mutex, watch};

use super::mentions::js_trim;
use super::paths;
use minicode_display::notes::{PLACEHOLDER_SLUG, is_placeholder_slug};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{Clock, LimitExceeded};
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::AppId;
use minicode_protocol::context::{Note, NoteImage, NoteScope, NoteUpsert, NotesListParams};
use minicode_runtime::blobs::{BlobId, BlobLimit, BlobOwner, BlobStore, NewBlob, unknown_blob};

pub(crate) const SCHEMA: &str = include_str!("schema.sql");

const BODY_BYTES: usize = 1_000_000;

const TITLE_CHARS: usize = 200;

const SOURCE_BLOCK_CHARS: usize = 128;

const SLUG_CHARS: usize = 48;

const SLUG_TRIES: usize = 1000;

const IMAGE_BYTES: BlobLimit = BlobLimit {
    name: "note_image_bytes",
    max: 20 * 1024 * 1024,
};

const IMAGE_STEM_CHARS: usize = 80;

const IMAGE_TYPES: [(&str, &str); 6] = [
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("svg", "image/svg+xml"),
];

pub(crate) enum ImageSource {
    Path(String),
    Blob(BlobId, AppId),
}

#[derive(Clone)]
pub struct NotesService {
    store: Store,
    clock: Clock,
    home: Option<PathBuf>,
    blobs: Arc<dyn BlobStore>,
    revision: Arc<watch::Sender<u64>>,
    order: Arc<Mutex<()>>,
}

impl NotesService {
    pub fn new(
        store: Store,
        clock: Clock,
        home: Option<PathBuf>,
        blobs: Arc<dyn BlobStore>,
    ) -> NotesService {
        NotesService {
            store,
            clock,
            home,
            blobs,
            revision: Arc::new(watch::channel(0).0),
            order: Arc::default(),
        }
    }

    pub async fn list(&self, filter: NotesListParams) -> Result<Vec<Note>, BackendError> {
        read(&self.store, move |conn| {
            let mut statement = conn.prepare_cached(
                "SELECT * FROM notes WHERE (?1 IS NULL OR source_session_id = ?1) \
                 AND (?2 IS NULL OR scope_project_id IS NULL OR scope_project_id = ?2) \
                 ORDER BY updated_at DESC, id ASC",
            )?;
            let rows = statement.query_map(
                params![filter.source_session_id, filter.project_id],
                row_note,
            )?;
            rows.collect::<Result<Vec<_>, _>>()
                .map_err(StoreError::from)
        })
        .await
    }

    pub async fn get(&self, id: &str) -> Result<Option<Note>, BackendError> {
        valid_id(id, "note")?;
        let id = id.to_owned();
        read(&self.store, move |conn| find(conn, &id)).await
    }

    pub(crate) async fn by_slugs(&self, slugs: &[&str]) -> Result<Vec<Note>, BackendError> {
        let slugs: Vec<String> = slugs.iter().map(|slug| (*slug).to_owned()).collect();
        read(&self.store, move |conn| {
            let mut statement = conn.prepare_cached("SELECT * FROM notes WHERE slug = ?1")?;
            let mut notes = Vec::new();
            for slug in &slugs {
                notes.extend(statement.query_row(params![slug], row_note).optional()?);
            }
            Ok(notes)
        })
        .await
    }

    pub async fn upsert(&self, input: NoteUpsert) -> Result<Note, BackendError> {
        valid_id(&input.id, "note")?;
        if let Some(session) = input
            .source_session_id
            .as_deref()
            .filter(|id| !id.is_empty())
        {
            valid_id(session, "session")?;
        }
        let scope = match input.scope {
            None => None,
            Some(NoteScope::Machine) => Some(None),
            Some(NoteScope::Project { project_id }) => Some(Some(project_id)),
            Some(NoteScope::Unknown) => {
                return Err(BackendError::new(
                    ErrorCode::BadRequest,
                    "a note's scope is the machine or a project",
                )
                .with_reason("unknown_note_scope"));
            }
        };
        if input.body.len() > BODY_BYTES {
            let exceeded = LimitExceeded {
                name: "note_body_bytes",
                limit: BODY_BYTES as u64,
                actual: input.body.len() as u64,
            };
            return Err(BackendError::limit(exceeded, "the note body is too long:"));
        }
        let title: String = js_trim(&input.title).chars().take(TITLE_CHARS).collect();
        let title = match js_trim(&title) {
            "" => "Untitled".to_owned(),
            title => title.to_owned(),
        };
        let body = input.body.replace("\r\n", "\n").replace('\r', "\n");
        let source_cwd = input
            .source_cwd
            .as_deref()
            .map(js_trim)
            .filter(|cwd| !cwd.is_empty())
            .map(str::to_owned);
        let source_session = input
            .source_session_id
            .as_deref()
            .map(js_trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned);
        let source_block = input.source_block_id;
        if let Some(block) = &source_block {
            if block.is_empty() || source_session.is_none() {
                return Err(BackendError::new(
                    ErrorCode::BadRequest,
                    "a note's source block needs its session and an id",
                )
                .with_reason("note_source_incomplete"));
            }
            let chars = block.chars().count();
            if chars > SOURCE_BLOCK_CHARS {
                let exceeded = LimitExceeded {
                    name: "note_source_block_chars",
                    limit: SOURCE_BLOCK_CHARS as u64,
                    actual: chars as u64,
                };
                return Err(BackendError::limit(
                    exceeded,
                    "the note's source block id is too long:",
                ));
            }
        }
        let (id, now, finalize_slug) = (input.id, self.clock.now_ms(), input.finalize_slug);
        let saved = write(&self.store, move |tx| {
            let existing = find(tx, &id).map_err(store_failed)?;
            let source_cwd =
                source_cwd.or_else(|| existing.as_ref().and_then(|note| note.source_cwd.clone()));
            match &existing {
                Some(note) => {
                    let scope_project = scope.unwrap_or_else(|| scope_project(note));
                    let updated_at = if note.title == title && note.body == body {
                        note.updated_at
                    } else {
                        now
                    };
                    tx.execute(
                        "UPDATE notes SET title = ?1, body = ?2, updated_at = ?3, \
                         source_cwd = ?4, scope_project_id = ?5 WHERE id = ?6",
                        params![title, body, updated_at, source_cwd, scope_project, id],
                    )
                    .map_err(sqlite_failed)?;
                    let base = slugify(&title);
                    if finalize_slug && is_placeholder_slug(&note.slug) && base != PLACEHOLDER_SLUG
                    {
                        let slug = free_slug(tx, &base, now)?;
                        tx.execute(
                            "UPDATE notes SET slug = ?1 WHERE id = ?2",
                            params![slug, id],
                        )
                        .map_err(sqlite_failed)?;
                    }
                }
                None => {
                    if let (Some(session), Some(block)) = (&source_session, &source_block) {
                        source_free(tx, session, block)?;
                    }
                    let slug = free_slug(tx, &slugify(&title), now)?;
                    tx.execute(
                        "INSERT INTO notes (id, slug, title, body, source_session_id, \
                         source_block_id, source_cwd, scope_project_id, created_at, updated_at) \
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
                        params![
                            id,
                            slug,
                            title,
                            body,
                            source_session,
                            source_block,
                            source_cwd,
                            scope.flatten(),
                            now
                        ],
                    )
                    .map_err(sqlite_failed)?;
                }
            }
            find(tx, &id)
                .map_err(store_failed)?
                .ok_or_else(|| missing_after_write(&id))
        })
        .await?;
        self.record_write();
        Ok(saved)
    }

    pub(crate) async fn delete(&self, id: &str) -> Result<bool, BackendError> {
        valid_id(id, "note")?;
        let blobs = Arc::clone(&self.blobs);
        let (service, id) = (self.clone(), id.to_owned());
        self.ordered(async move { service.delete_ordered(&id, blobs).await })
            .await
    }

    async fn delete_ordered(
        &self,
        id: &str,
        blobs: Arc<dyn BlobStore>,
    ) -> Result<bool, BackendError> {
        let owner = BlobOwner::Note(id.to_owned());
        let (store_blobs, id) = (Arc::clone(&blobs), id.to_owned());
        let (deleted, orphans) = write(&self.store, move |tx| {
            let deleted = tx
                .execute("DELETE FROM notes WHERE id = ?1", params![id])
                .map_err(sqlite_failed)?
                > 0;
            let orphans = store_blobs.unbind(tx, &owner, None)?;
            Ok((deleted, orphans))
        })
        .await?;
        blobs.collect(orphans).await;
        if deleted {
            self.record_write();
        }
        Ok(deleted)
    }

    pub(crate) async fn save_image(
        &self,
        note_id: &str,
        source: ImageSource,
    ) -> Result<NoteImage, BackendError> {
        valid_id(note_id, "note")?;
        let blobs = Arc::clone(&self.blobs);
        let (service, note_id) = (self.clone(), note_id.to_owned());
        self.ordered(async move { service.save_image_ordered(&note_id, source, blobs).await })
            .await
    }

    async fn save_image_ordered(
        &self,
        note_id: &str,
        source: ImageSource,
        blobs: Arc<dyn BlobStore>,
    ) -> Result<NoteImage, BackendError> {
        let owner = BlobOwner::Note(note_id.to_owned());
        let (name, blob) = match source {
            ImageSource::Path(path) => {
                let path = self.image_path(&path)?;
                let names = image_names(&path)?;
                let bytes = read_image(path).await?;
                let new = NewBlob {
                    id: BlobId::new(),
                    name: names.stored,
                    mime_type: names.mime_type.to_owned(),
                    size: bytes.len() as u64,
                    limit: IMAGE_BYTES,
                    app: None,
                };
                let meta = blobs.put(new, bytes, Some(owner)).await?;
                (names.shown, meta.id)
            }
            ImageSource::Blob(id, app) => {
                let meta = blobs.meta(&id).await?;
                if meta.app.is_some_and(|blob| blob != app) {
                    return Err(unknown_blob(&id));
                }
                image_names(Path::new(&meta.name))?;
                within_limit(meta.size)?;
                let (store_blobs, bound) = (Arc::clone(&blobs), id.clone());
                write(&self.store, move |tx| {
                    store_blobs.bind(tx, std::slice::from_ref(&bound), &owner, Some(app))
                })
                .await?;
                (meta.name, id)
            }
        };
        self.record_write();
        Ok(NoteImage {
            name,
            reference: format!("blob:{blob}"),
        })
    }

    async fn ordered<T, F>(&self, operation: F) -> Result<T, BackendError>
    where
        F: std::future::Future<Output = Result<T, BackendError>> + Send + 'static,
        T: Send + 'static,
    {
        let turn = Arc::clone(&self.order).lock_owned().await;
        let task = tokio::spawn(async move {
            let _turn = turn;
            operation.await
        });
        task.await.map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("the note operation stopped: {error}"),
            )
        })?
    }

    pub(crate) fn record_write(&self) -> u64 {
        let mut next = 0;
        self.revision.send_modify(|revision| {
            *revision += 1;
            next = *revision;
        });
        next
    }

    pub(crate) fn revisions(&self) -> watch::Receiver<u64> {
        self.revision.subscribe()
    }

    fn image_path(&self, path: &str) -> Result<PathBuf, BackendError> {
        let path = paths::expand(path, self.home.as_deref());
        if !path.is_absolute() {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "an image path must be absolute or start with ~",
            ));
        }
        paths::guard(&path, "a note image")?;
        Ok(path)
    }
}

struct ImageNames {
    shown: String,
    stored: String,
    mime_type: &'static str,
}

fn image_names(path: &Path) -> Result<ImageNames, BackendError> {
    let shown = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (stem, extension) = match shown.rfind('.') {
        Some(dot) if dot > 0 => (&shown[..dot], shown[dot + 1..].to_lowercase()),
        _ => (shown.as_str(), String::new()),
    };
    let Some(&(_, mime_type)) = IMAGE_TYPES.iter().find(|(known, _)| *known == extension) else {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            "Image must be a PNG, JPG, GIF, WebP, or SVG file.",
        ));
    };
    let safe: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .take(IMAGE_STEM_CHARS)
        .collect();
    let stem = match safe.trim_matches('-') {
        "" => "image",
        stem => stem,
    };
    Ok(ImageNames {
        stored: format!("{stem}.{extension}"),
        shown,
        mime_type,
    })
}

async fn read_image(path: PathBuf) -> Result<Bytes, BackendError> {
    let shown = path.display().to_string();
    let max = usize::try_from(IMAGE_BYTES.max).unwrap_or(usize::MAX - 1);
    let read = tokio::task::spawn_blocking(move || paths::read_regular(&path, max))
        .await
        .map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("the image read stopped: {error}"),
            )
        })?;
    let image = read.map_err(|error| {
        let code = match error.kind() {
            std::io::ErrorKind::NotFound => ErrorCode::NotFound,
            std::io::ErrorKind::PermissionDenied => ErrorCode::Forbidden,
            std::io::ErrorKind::InvalidInput => ErrorCode::BadRequest,
            _ => ErrorCode::Internal,
        };
        BackendError::new(code, format!("cannot read {shown}: {error}"))
    })?;
    within_limit(image.size)?;
    Ok(Bytes::from(image.bytes))
}

fn within_limit(size: u64) -> Result<(), BackendError> {
    if size > IMAGE_BYTES.max {
        let exceeded = LimitExceeded {
            name: IMAGE_BYTES.name,
            limit: IMAGE_BYTES.max,
            actual: size,
        };
        return Err(BackendError::limit(exceeded, "the image is too large:"));
    }
    Ok(())
}

pub(crate) fn slugify(title: &str) -> String {
    let mut slug = String::new();
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
        if slug.len() >= SLUG_CHARS {
            break;
        }
    }
    match slug.trim_end_matches('-') {
        "" => "note".to_owned(),
        slug => slug.to_owned(),
    }
}

fn free_slug(tx: &Transaction<'_>, base: &str, now: i64) -> Result<String, BackendError> {
    let taken = |slug: &str| -> Result<bool, BackendError> {
        Ok(tx
            .query_row("SELECT 1 FROM notes WHERE slug = ?1", params![slug], |_| {
                Ok(())
            })
            .optional()
            .map_err(sqlite_failed)?
            .is_some())
    };
    let mut slug = base.to_owned();
    let mut index = 0;
    while index < SLUG_TRIES && taken(&slug)? {
        index += 1;
        slug = if index < SLUG_TRIES {
            format!("{base}-{}", index + 1)
        } else {
            format!("{base}-{now}")
        };
    }
    Ok(slug)
}

pub(crate) fn valid_id(id: &str, what: &str) -> Result<(), BackendError> {
    let valid = !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if valid {
        Ok(())
    } else {
        Err(BackendError::new(
            ErrorCode::BadRequest,
            format!("Invalid {what} id"),
        ))
    }
}

fn source_free(tx: &Transaction<'_>, session: &str, block: &str) -> Result<(), BackendError> {
    let taken: Option<String> = tx
        .query_row(
            "SELECT id FROM notes WHERE source_session_id = ?1 AND source_block_id = ?2",
            params![session, block],
            |row| row.get(0),
        )
        .optional()
        .map_err(sqlite_failed)?;
    match taken {
        Some(note) => Err(BackendError::new(
            ErrorCode::Conflict,
            format!("note {note} was already saved from this message"),
        )
        .with_reason("note_source_taken")),
        None => Ok(()),
    }
}

fn scope_project(note: &Note) -> Option<String> {
    match &note.scope {
        Some(NoteScope::Project { project_id }) => Some(project_id.clone()),
        _ => None,
    }
}

fn find(conn: &Connection, id: &str) -> Result<Option<Note>, StoreError> {
    let mut statement = conn.prepare_cached("SELECT * FROM notes WHERE id = ?1")?;
    Ok(statement.query_row(params![id], row_note).optional()?)
}

fn row_note(row: &rusqlite::Row<'_>) -> rusqlite::Result<Note> {
    Ok(Note {
        id: row.get("id")?,
        slug: row.get("slug")?,
        title: row.get("title")?,
        body: row.get("body")?,
        source_session_id: row.get("source_session_id")?,
        source_block_id: row.get("source_block_id")?,
        source_cwd: row.get("source_cwd")?,
        scope: row
            .get::<_, Option<String>>("scope_project_id")?
            .map(|project_id| NoteScope::Project { project_id }),
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

async fn read<T, F>(store: &Store, query: F) -> Result<T, BackendError>
where
    F: FnOnce(&Connection) -> Result<T, StoreError> + Send + 'static,
    T: Send + 'static,
{
    store.read(query).await.map_err(store_failed)
}

async fn write<T, F>(store: &Store, job: F) -> Result<T, BackendError>
where
    F: FnOnce(&Transaction<'_>) -> Result<T, BackendError> + Send + 'static,
    T: Send + 'static,
{
    store.write_job(job).await.map_err(store_failed)?
}

fn sqlite_failed(error: rusqlite::Error) -> BackendError {
    store_failed(StoreError::from(error))
}

fn store_failed(error: StoreError) -> BackendError {
    error.internal("cannot read or write notes")
}

fn missing_after_write(id: &str) -> BackendError {
    BackendError::new(
        ErrorCode::Internal,
        format!("note {id} is missing right after its write"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_platform::store::ModuleSchema;
    use minicode_runtime::backend::SCHEMA as BACKEND_SCHEMA;
    use minicode_runtime::backend::blobs::Blobs;
    use minicode_testkit::sandbox::rooted;

    struct Rig {
        dir: tempfile::TempDir,
        notes: NotesService,
    }

    fn rig() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(
            &dir.path().join("host.db"),
            &[
                ModuleSchema {
                    id: "backend",
                    schema: BACKEND_SCHEMA,
                    migrations: &[],
                },
                ModuleSchema {
                    id: "context",
                    schema: SCHEMA,
                    migrations: &[],
                },
            ],
        )
        .unwrap();
        let blobs = Blobs::new(store.clone(), dir.path(), Clock::system());
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let notes = NotesService::new(store, Clock::system(), Some(home), blobs);
        Rig { dir, notes }
    }

    fn note(id: &str, title: &str) -> NoteUpsert {
        NoteUpsert {
            id: id.to_owned(),
            title: title.to_owned(),
            body: "Body".to_owned(),
            source_session_id: None,
            source_block_id: None,
            source_cwd: None,
            scope: None,
            finalize_slug: false,
        }
    }

    fn from_block(note: NoteUpsert, session: &str, block: &str) -> NoteUpsert {
        NoteUpsert {
            source_session_id: Some(session.to_owned()),
            source_block_id: Some(block.to_owned()),
            ..note
        }
    }

    fn scoped(note: NoteUpsert, scope: NoteScope) -> NoteUpsert {
        NoteUpsert {
            scope: Some(scope),
            ..note
        }
    }

    fn project_scope(id: &str) -> NoteScope {
        NoteScope::Project {
            project_id: id.to_owned(),
        }
    }

    async fn listed(
        notes: &NotesService,
        session: Option<&str>,
        project: Option<&str>,
    ) -> Vec<String> {
        notes
            .list(NotesListParams {
                source_session_id: session.map(str::to_owned),
                project_id: project.map(str::to_owned),
            })
            .await
            .unwrap()
            .into_iter()
            .map(|note| note.id)
            .collect()
    }

    #[test]
    fn an_oversized_note_body_or_image_is_refused_naming_the_limit() {
        rooted(
            "notes::tests::an_oversized_note_body_or_image_is_refused_naming_the_limit",
            |_| {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                runtime.block_on(async {
                    let rig = rig();
                    let sized = |bytes: usize| NoteUpsert {
                        body: "b".repeat(bytes),
                        ..note("n1", "Notes")
                    };
                    rig.notes.upsert(sized(1_000_000)).await.unwrap();
                    let error = rig.notes.upsert(sized(1_000_001)).await.unwrap_err();
                    assert_eq!(error.code, ErrorCode::LimitExceeded);
                    assert_eq!(
                        error.message,
                        "the note body is too long: note_body_bytes=1000000, asked for 1000001"
                    );

                    let image = rig.dir.path().join("home/big.png");
                    std::fs::write(&image, vec![0_u8; 20 * 1024 * 1024 + 1]).unwrap();
                    let error = rig
                        .notes
                        .save_image(
                            "n1",
                            ImageSource::Path(image.to_string_lossy().into_owned()),
                        )
                        .await
                        .unwrap_err();
                    assert_eq!(error.code, ErrorCode::LimitExceeded);
                    assert_eq!(
                        error.message,
                        "the image is too large: note_image_bytes=20971520, asked for 20971521"
                    );
                });
            },
        );
    }

    #[tokio::test]
    async fn a_note_keeps_its_first_source() {
        let rig = rig();
        let first = rig
            .notes
            .upsert(from_block(note("n1", "First"), "s1", "b1"))
            .await
            .unwrap();
        assert_eq!(
            (
                first.source_session_id.as_deref(),
                first.source_block_id.as_deref()
            ),
            (Some("s1"), Some("b1"))
        );
        let rewritten = rig
            .notes
            .upsert(from_block(note("n1", "Second"), "s2", "b2"))
            .await
            .unwrap();
        assert_eq!(rewritten.title, "Second");
        assert_eq!(
            (
                rewritten.source_session_id.as_deref(),
                rewritten.source_block_id.as_deref()
            ),
            (Some("s1"), Some("b1"))
        );
        let unsourced = rig.notes.upsert(note("n1", "Third")).await.unwrap();
        assert_eq!(
            (
                unsourced.source_session_id.as_deref(),
                unsourced.source_block_id.as_deref()
            ),
            (Some("s1"), Some("b1"))
        );
        let free = rig
            .notes
            .upsert(from_block(note("n2", "Other"), "s2", "b2"))
            .await
            .unwrap();
        assert_eq!(free.source_block_id.as_deref(), Some("b2"));
    }

    #[tokio::test]
    async fn a_second_note_for_the_same_message_is_refused() {
        let rig = rig();
        rig.notes
            .upsert(from_block(note("n1", "First"), "s1", "b1"))
            .await
            .unwrap();
        let error = rig
            .notes
            .upsert(from_block(note("n2", "Second"), "s1", "b1"))
            .await
            .unwrap_err();
        assert_eq!(
            (error.code, error.reason.as_deref()),
            (ErrorCode::Conflict, Some("note_source_taken"))
        );
        assert!(error.message.contains("n1"), "{}", error.message);
        assert_eq!(listed(&rig.notes, None, None).await, ["n1"]);
        rig.notes
            .upsert(from_block(
                note("n3", "Same block, other session"),
                "s2",
                "b1",
            ))
            .await
            .unwrap();
        rig.notes
            .upsert(from_block(
                note("n4", "Same session, other block"),
                "s1",
                "b2",
            ))
            .await
            .unwrap();
        rig.notes
            .upsert(from_block(note("n1", "Its own rewrite"), "s1", "b1"))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn an_untitled_note_takes_its_slug_from_its_final_title_once() {
        let rig = rig();
        assert_eq!(
            rig.notes.upsert(note("n1", "")).await.unwrap().slug,
            "untitled"
        );
        assert_eq!(
            rig.notes.upsert(note("n2", "")).await.unwrap().slug,
            "untitled-2"
        );
        let typing = rig.notes.upsert(note("n2", "Release pl")).await.unwrap();
        assert_eq!(typing.slug, "untitled-2");
        let last = |id: &str, title: &str| NoteUpsert {
            finalize_slug: true,
            ..note(id, title)
        };
        assert_eq!(
            rig.notes.upsert(last("n2", "")).await.unwrap().slug,
            "untitled-2"
        );
        let titled = rig.notes.upsert(last("n2", "Release plan")).await.unwrap();
        assert_eq!(titled.slug, "release-plan");
        assert_eq!(
            rig.notes.upsert(last("n2", "Launch")).await.unwrap().slug,
            "release-plan"
        );
        assert_eq!(
            rig.notes
                .upsert(note("n3", "Release plan"))
                .await
                .unwrap()
                .slug,
            "release-plan-2"
        );
        assert_eq!(
            rig.notes.upsert(last("n3", "Other")).await.unwrap().slug,
            "release-plan-2"
        );
    }

    #[tokio::test]
    async fn a_long_source_block_id_names_the_limit() {
        let rig = rig();
        rig.notes
            .upsert(from_block(
                note("n1", "At the limit"),
                "s1",
                &"b".repeat(128),
            ))
            .await
            .unwrap();
        let error = rig
            .notes
            .upsert(from_block(note("n2", "Past it"), "s1", &"é".repeat(129)))
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::LimitExceeded);
        assert_eq!(
            error.message,
            "the note's source block id is too long: note_source_block_chars=128, asked for 129"
        );
        assert_eq!(listed(&rig.notes, None, None).await, ["n1"]);
    }

    #[tokio::test]
    async fn block_without_session_is_refused() {
        let rig = rig();
        let without_session = NoteUpsert {
            source_block_id: Some("b1".to_owned()),
            ..note("n1", "No session")
        };
        let blank_session = from_block(note("n2", "Empty session"), "", "b1");
        let empty_block = from_block(note("n3", "Empty block"), "s1", "");
        for note in [without_session, blank_session, empty_block] {
            let id = note.id.clone();
            let error = rig.notes.upsert(note).await.unwrap_err();
            assert_eq!(
                (error.code, error.reason.as_deref()),
                (ErrorCode::BadRequest, Some("note_source_incomplete")),
                "{id}"
            );
        }
        assert!(listed(&rig.notes, None, None).await.is_empty());
    }

    #[tokio::test]
    async fn list_filters_by_source_and_project() {
        let rig = rig();
        let alpha = "project-alpha";
        let beta = "project-beta";
        rig.notes
            .upsert(from_block(note("machine", "Machine"), "s1", "b1"))
            .await
            .unwrap();
        rig.notes
            .upsert(scoped(
                note("explicit", "Explicit machine"),
                NoteScope::Machine,
            ))
            .await
            .unwrap();
        rig.notes
            .upsert(scoped(
                from_block(note("alpha", "Alpha"), "s1", "b2"),
                project_scope(alpha),
            ))
            .await
            .unwrap();
        rig.notes
            .upsert(scoped(
                from_block(note("beta", "Beta"), "s2", "b1"),
                project_scope(beta),
            ))
            .await
            .unwrap();
        let mut all = listed(&rig.notes, None, None).await;
        assert_eq!(all.len(), 4);
        all.sort();
        assert_eq!(all, ["alpha", "beta", "explicit", "machine"]);
        let order = listed(&rig.notes, None, None).await;
        let keep = |ids: &[&str]| -> Vec<String> {
            order
                .iter()
                .filter(|id| ids.contains(&id.as_str()))
                .cloned()
                .collect()
        };
        assert_eq!(
            listed(&rig.notes, None, Some(alpha)).await,
            keep(&["machine", "explicit", "alpha"])
        );
        assert_eq!(
            listed(&rig.notes, None, Some(beta)).await,
            keep(&["machine", "explicit", "beta"])
        );
        assert_eq!(
            listed(&rig.notes, Some("s1"), None).await,
            keep(&["machine", "alpha"])
        );
        assert_eq!(
            listed(&rig.notes, Some("s1"), Some(beta)).await,
            keep(&["machine"])
        );
        assert!(listed(&rig.notes, Some("s3"), None).await.is_empty());
    }
}
