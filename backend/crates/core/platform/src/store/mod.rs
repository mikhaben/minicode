mod backup;
mod migrate;
mod schema;
mod writer;

pub use backup::BackupError;
pub use migrate::{Migration, MigrationError, ModuleSchema, Step};

use minicode_kernel::LogCause;
use std::fs::File;
use std::panic;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;

use rusqlite::{Connection, OpenFlags, Transaction};
use tokio::sync::{Semaphore, mpsc, oneshot};
use writer::Msg;

const WRITER_PRAGMAS: &str = "PRAGMA busy_timeout=5000; PRAGMA journal_mode=WAL; \
     PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON; PRAGMA journal_size_limit=33554432;";

const READER_PRAGMAS: &str = "PRAGMA busy_timeout=5000;";

const READERS: usize = 8;

const INTERACTIVE_READER_RESERVE: usize = 2;

const BACKGROUND_READERS: usize = READERS - INTERACTIVE_READER_RESERVE;

const WRITER_QUEUE: usize = 256;

pub(crate) const APPLICATION_ID: i32 = 0x4D43_4F44;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database file is not private: {0}")]
    UnsafeFile(#[from] crate::fs::FsError),
    #[error("database file changed while opening {path}", path = path.display())]
    FileChanged { path: PathBuf },
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("the store is closed")]
    Closed,
    #[error("{path} is not a Minicode database (application_id 0x{application_id:08X})", path = path.display())]
    ForeignDatabase { path: PathBuf, application_id: i32 },
    #[error("{path} predates storage migrations; delete {path} to reset", path = path.display())]
    SchemaChanged { path: PathBuf },
    #[error("{path} was written by a newer Minicode ({module} version {stored}, this build knows {known}); install the newer build or restore a backup from {backups}", path = path.display(), known = known.map_or_else(|| "no such module".to_owned(), |v| v.to_string()), backups = backup_folder(path).display())]
    SchemaNewer {
        path: PathBuf,
        module: String,
        stored: u32,
        known: Option<u32>,
    },
    #[error("{path} ran {module} step {version} with different content than this build; restore a backup from {backups}", path = path.display(), backups = backup_folder(path).display())]
    MigrationChanged {
        path: PathBuf,
        module: String,
        version: u32,
    },
    #[error("cannot migrate {path}: {module} step {version}: {source}", path = path.display())]
    Migration {
        path: PathBuf,
        module: String,
        version: u32,
        source: MigrationError,
    },
    #[error("{path} does not match this build's schema after migrating: {diff}", path = path.display())]
    SchemaDrift { path: PathBuf, diff: String },
    #[error("cannot back up {path} before migrating: {source}", path = path.display())]
    Backup { path: PathBuf, source: BackupError },
    #[error("cannot create the schema in {path}: {source}", path = path.display())]
    Schema {
        path: PathBuf,
        source: rusqlite::Error,
    },
    #[error("cannot {what} {path}: {source}", path = path.display())]
    Io {
        what: &'static str,
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("cannot decode {what}")]
    Decode { what: String },
}

impl LogCause for StoreError {
    fn cause(&self) -> std::borrow::Cow<'static, str> {
        format!("store.{}", self.kind()).into()
    }
}

impl StoreError {
    pub fn kind(&self) -> &'static str {
        match self {
            StoreError::UnsafeFile(_) => "unsafe_file",
            StoreError::FileChanged { .. } => "file_changed",
            StoreError::Sqlite(_) => "sqlite",
            StoreError::Closed => "closed",
            StoreError::ForeignDatabase { .. } => "foreign_database",
            StoreError::SchemaChanged { .. } => "schema_changed",
            StoreError::SchemaNewer { .. } => "schema_newer",
            StoreError::MigrationChanged { .. } => "migration_changed",
            StoreError::Migration { .. } => "migration_failed",
            StoreError::SchemaDrift { .. } => "schema_drift",
            StoreError::Backup { .. } => "backup_failed",
            StoreError::Schema { .. } => "schema_failed",
            StoreError::Io { .. } => "io",
            StoreError::Decode { .. } => "decode",
        }
    }

    pub fn is_storage_full(&self) -> bool {
        match self {
            StoreError::Sqlite(error) | StoreError::Schema { source: error, .. } => {
                crate::capacity::sqlite_full(error)
            }
            StoreError::Io { source, .. } => crate::capacity::io_full(source),
            StoreError::Backup {
                source: BackupError::Io(error),
                ..
            } => crate::capacity::io_full(error),
            StoreError::Backup {
                source: BackupError::Sqlite(error),
                ..
            } => crate::capacity::sqlite_full(error),
            _ => false,
        }
    }

    pub fn internal(self, context: &str) -> minicode_kernel::error::BackendError {
        if self.is_storage_full() {
            return crate::capacity::storage_full(format!("{context}: {self}"));
        }
        minicode_kernel::error::BackendError::new(
            minicode_kernel::error::ErrorCode::Internal,
            format!("{context}: {self}"),
        )
    }
}

fn backup_folder(path: &Path) -> PathBuf {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .join("backups")
}

#[derive(Clone)]
pub struct Store {
    jobs: mpsc::Sender<Msg>,
    shared: Arc<Shared>,
}

struct Shared {
    path: PathBuf,
    writer: Mutex<Option<JoinHandle<()>>>,
    readers: Arc<Semaphore>,
    background_readers: Arc<Semaphore>,
    idle: Mutex<Vec<Connection>>,
    reads: AtomicU64,
    writes: AtomicU64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StoreStats {
    pub reads: u64,
    pub writes: u64,
}

impl Store {
    pub fn open(path: &Path, modules: &[ModuleSchema]) -> Result<Store, StoreError> {
        let started = std::time::Instant::now();
        let opened = Store::open_checked(path, modules);
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        match &opened {
            Ok(_) => tracing::info!(
                event = "storage.opened",
                outcome = "ok",
                modules = modules.len() as u64,
                duration_ms,
            ),
            Err(error) => tracing::error!(
                event = "storage.opened",
                outcome = "error",
                error_kind = error.kind(),
                modules = modules.len() as u64,
                duration_ms,
            ),
        }
        opened
    }

    fn open_checked(path: &Path, modules: &[ModuleSchema]) -> Result<Store, StoreError> {
        migrate::validate(path, modules)?;
        let file = create_private(path)?;
        let sqlite_path = sqlite_path(path)?;
        let mut conn = Connection::open_with_flags(
            &sqlite_path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        check_identity(&sqlite_path, &file)?;
        check_identity(path, &file)?;
        let fresh = schema::check_application_id(&conn, path)?;
        migrate::apply(&mut conn, path, modules, fresh)?;
        conn.execute_batch(WRITER_PRAGMAS)?;

        let (jobs, queue) = mpsc::channel(WRITER_QUEUE);
        let writer = writer::spawn(conn, queue).map_err(|source| StoreError::Io {
            what: "start the writer thread of",
            path: path.to_path_buf(),
            source,
        })?;
        Ok(Store {
            jobs,
            shared: Arc::new(Shared {
                path: sqlite_path,
                writer: Mutex::new(Some(writer)),
                readers: Arc::new(Semaphore::new(READERS)),
                background_readers: Arc::new(Semaphore::new(BACKGROUND_READERS)),
                idle: Mutex::new(Vec::new()),
                reads: AtomicU64::new(0),
                writes: AtomicU64::new(0),
            }),
        })
    }

    pub fn stats(&self) -> StoreStats {
        StoreStats {
            reads: self.shared.reads.load(Ordering::Relaxed),
            writes: self.shared.writes.load(Ordering::Relaxed),
        }
    }

    pub fn check(path: &Path, modules: &[ModuleSchema]) -> Result<(), StoreError> {
        Self::check_reading(path, modules, |_| {})
    }

    pub fn check_reading(
        path: &Path,
        modules: &[ModuleSchema],
        read: impl FnOnce(&Connection),
    ) -> Result<(), StoreError> {
        migrate::validate(path, modules)?;
        let Some(file) = crate::fs::open_private_file(path)? else {
            return Ok(());
        };
        let sqlite_path = sqlite_path(path)?;
        let conn = Connection::open_with_flags(
            &sqlite_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        check_identity(&sqlite_path, &file)?;
        check_identity(path, &file)?;
        conn.execute_batch(READER_PRAGMAS)?;
        if schema::check_application_id(&conn, path)? {
            return Ok(());
        }
        read(&conn);
        {
            let tx = conn.unchecked_transaction()?;
            let versions = migrate::history(&tx, path, modules)?;
            if modules.iter().all(|module| {
                versions
                    .get(module.id)
                    .is_some_and(|version| *version as usize == module.migrations.len())
            }) {
                migrate::check_foreign_keys(&tx, path)?;
                return schema::compare(&tx, path, modules);
            }
        }
        #[cfg(test)]
        CHECK_COPIES.with(|copies| copies.set(copies.get() + 1));
        let mut memory = Connection::open_in_memory()?;
        let step = rusqlite::backup::Backup::new(&conn, &mut memory)?.step(-1)?;
        if step != rusqlite::backup::StepResult::Done {
            return Err(StoreError::Sqlite(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
                Some(format!(
                    "cannot copy {} to check it: {step:?}",
                    path.display()
                )),
            )));
        }
        migrate::apply_with_backup(&mut memory, path, modules, false, |_, _| Ok(()))
    }

    pub async fn write<T, F>(&self, job: F) -> Result<T, StoreError>
    where
        F: FnOnce(&Transaction<'_>) -> Result<T, StoreError> + Send + 'static,
        T: Send + 'static,
    {
        let (job, done) = writer::job(job);
        self.shared.writes.fetch_add(1, Ordering::Relaxed);
        self.jobs
            .send(Msg::Job(job))
            .await
            .map_err(|_| StoreError::Closed)?;
        let outcome = if minicode_kernel::testing::test_mode() {
            tokio::task::spawn_blocking(move || done.blocking_recv())
                .await
                .map_err(|_| StoreError::Closed)?
                .map_err(|_| StoreError::Closed)
        } else {
            done.await.map_err(|_| StoreError::Closed)
        };
        match outcome? {
            Ok(result) => result,
            Err(payload) => panic::resume_unwind(payload),
        }
    }

    pub async fn write_job<T, E, F>(&self, job: F) -> Result<Result<T, E>, StoreError>
    where
        F: FnOnce(&Transaction<'_>) -> Result<T, E> + Send + 'static,
        T: Send + 'static,
        E: Send + 'static,
    {
        self.write(move |tx| {
            tx.execute_batch("SAVEPOINT domain_job")?;
            let outcome = job(tx);
            tx.execute_batch(if outcome.is_ok() {
                "RELEASE domain_job"
            } else {
                "ROLLBACK TO domain_job; RELEASE domain_job"
            })?;
            Ok(outcome)
        })
        .await
    }

    pub async fn read<T, F>(&self, query: F) -> Result<T, StoreError>
    where
        F: FnOnce(&Connection) -> Result<T, StoreError> + Send + 'static,
        T: Send + 'static,
    {
        self.read_with_priority(query, true).await
    }

    pub async fn read_interactive<T, F>(&self, query: F) -> Result<T, StoreError>
    where
        F: FnOnce(&Connection) -> Result<T, StoreError> + Send + 'static,
        T: Send + 'static,
    {
        self.read_with_priority(query, false).await
    }

    async fn read_with_priority<T, F>(&self, query: F, background: bool) -> Result<T, StoreError>
    where
        F: FnOnce(&Connection) -> Result<T, StoreError> + Send + 'static,
        T: Send + 'static,
    {
        if self.jobs.is_closed() {
            return Err(StoreError::Closed);
        }
        self.shared.reads.fetch_add(1, Ordering::Relaxed);
        let background_permit = if background {
            Some(
                Arc::clone(&self.shared.background_readers)
                    .acquire_owned()
                    .await
                    .map_err(|_| StoreError::Closed)?,
            )
        } else {
            None
        };
        let permit = Arc::clone(&self.shared.readers)
            .acquire_owned()
            .await
            .map_err(|_| StoreError::Closed)?;
        let shared = Arc::clone(&self.shared);
        let task = tokio::task::spawn_blocking(move || {
            let idle = shared.idle().pop();
            let conn = match idle {
                Some(conn) => conn,
                None => {
                    let file = crate::fs::open_private_file(&shared.path)?.ok_or_else(|| {
                        StoreError::FileChanged {
                            path: shared.path.clone(),
                        }
                    })?;
                    let conn = Connection::open_with_flags(
                        &shared.path,
                        OpenFlags::SQLITE_OPEN_READ_ONLY
                            | OpenFlags::SQLITE_OPEN_NO_MUTEX
                            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
                    )?;
                    check_identity(&shared.path, &file)?;
                    conn.execute_batch(READER_PRAGMAS)?;
                    conn
                }
            };
            let result = query(&conn);
            if conn.is_autocommit() && !shared.readers.is_closed() {
                shared.idle().push(conn);
            }
            drop(permit);
            drop(background_permit);
            result
        });
        match task.await {
            Ok(result) => result,
            Err(err) if err.is_panic() => panic::resume_unwind(err.into_panic()),
            Err(_) => Err(StoreError::Closed),
        }
    }

    pub async fn close(self) -> Result<(), StoreError> {
        self.shared.readers.close();
        self.shared.background_readers.close();
        self.shared.idle().clear();
        let (ack, closed) = oneshot::channel();
        self.jobs
            .send(Msg::Close(ack))
            .await
            .map_err(|_| StoreError::Closed)?;
        let result = closed.await.map_err(|_| StoreError::Closed)?;
        let writer = self
            .shared
            .writer
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(writer) = writer {
            let joined = tokio::task::spawn_blocking(move || writer.join()).await;
            if let Ok(Err(payload)) = joined {
                panic::resume_unwind(payload);
            }
        }
        result
    }
}

#[cfg(test)]
thread_local! {
    static CHECK_COPIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Shared {
    fn idle(&self) -> std::sync::MutexGuard<'_, Vec<Connection>> {
        self.idle.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Immutable<T> {
    Missing,
    Empty,
    Foreign { application_id: i32 },
    Minicode(T),
}

pub fn read_immutable<T>(
    path: &Path,
    query: impl FnOnce(&Connection) -> Result<T, StoreError>,
) -> Result<Immutable<T>, StoreError> {
    let Some(file) = crate::fs::open_private_file(path)? else {
        return Ok(Immutable::Missing);
    };
    let sqlite_path = sqlite_path(path)?;
    let conn = Connection::open_with_flags(
        immutable_uri(&sqlite_path),
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    check_identity(&sqlite_path, &file)?;
    check_identity(path, &file)?;
    match schema::check_application_id(&conn, path) {
        Ok(true) => Ok(Immutable::Empty),
        Ok(false) => Ok(Immutable::Minicode(query(&conn)?)),
        Err(StoreError::ForeignDatabase { application_id, .. }) => {
            Ok(Immutable::Foreign { application_id })
        }
        Err(error) => Err(error),
    }
}

fn immutable_uri(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut uri = String::from("file:");
    for &byte in path.as_os_str().as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'.' | b'_' | b'~') {
            uri.push(char::from(byte));
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    uri.push_str("?immutable=1");
    uri
}

fn create_private(path: &Path) -> Result<File, StoreError> {
    if let Some(file) = crate::fs::open_private_file(path)? {
        return Ok(file);
    }
    match crate::fs::create_private_file(path) {
        Ok(file) => {
            crate::fs::check_private_handle(path, &file)?;
            Ok(file)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            crate::fs::open_private_file(path)?.ok_or_else(|| StoreError::FileChanged {
                path: path.to_owned(),
            })
        }
        Err(source) => Err(StoreError::Io {
            what: "create, mode 0600,",
            path: path.to_owned(),
            source,
        }),
    }
}

fn check_identity(path: &Path, file: &File) -> Result<(), StoreError> {
    let metadata = std::fs::symlink_metadata(path).map_err(|source| StoreError::Io {
        what: "inspect",
        path: path.to_owned(),
        source,
    })?;
    let opened = file.metadata().map_err(|source| StoreError::Io {
        what: "inspect",
        path: path.to_owned(),
        source,
    })?;
    if !metadata.is_file() || !crate::user_files::same_file(&metadata, &opened) {
        return Err(StoreError::FileChanged {
            path: path.to_owned(),
        });
    }
    Ok(())
}

fn sqlite_path(path: &Path) -> Result<PathBuf, StoreError> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let parent = parent.canonicalize().map_err(|source| StoreError::Io {
        what: "resolve the database directory of",
        path: path.to_owned(),
        source,
    })?;
    let name = path.file_name().ok_or_else(|| StoreError::FileChanged {
        path: path.to_owned(),
    })?;
    Ok(parent.join(name))
}

#[cfg(test)]
mod tests;
