use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc as std_mpsc;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use minicode_platform::store::{Store, StoreError};
use tokio::sync::oneshot;

const ITEMS: &str = "CREATE TABLE items (name TEXT NOT NULL);";

const READ_DEADLINE: Duration = Duration::from_secs(10);

fn temp_db() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("minicode.db");
    (dir, path)
}

async fn insert(store: &Store, name: &'static str) {
    store
        .write(move |tx| {
            tx.execute("INSERT INTO items (name) VALUES (?1)", [name])?;
            Ok(())
        })
        .await
        .unwrap();
}

fn names_on_disk(path: &Path) -> Vec<String> {
    let conn = rusqlite::Connection::open(path).unwrap();
    let mut stmt = conn
        .prepare("SELECT name FROM items ORDER BY rowid")
        .unwrap();
    stmt.query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn poll_once<F: Future>(fut: Pin<&mut F>) -> Poll<F::Output> {
    fut.poll(&mut Context::from_waker(Waker::noop()))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn write_jobs_never_overlap() {
    let (_dir, path) = temp_db();
    let store = Store::open(
        &path,
        &[minicode_platform::store::ModuleSchema {
            id: "items",
            schema: ITEMS,
            migrations: &[],
        }],
    )
    .unwrap();
    let inside = Arc::new(AtomicUsize::new(0));

    let mut writes = Vec::new();
    for n in 0..64 {
        let store = store.clone();
        let inside = Arc::clone(&inside);
        writes.push(tokio::spawn(async move {
            store
                .write(move |tx| {
                    let others_at_start = inside.fetch_add(1, Ordering::SeqCst);
                    tx.execute("INSERT INTO items (name) VALUES (?1)", [format!("w{n}")])?;
                    let others_at_end = inside.fetch_sub(1, Ordering::SeqCst) - 1;
                    Ok(others_at_start + others_at_end)
                })
                .await
                .unwrap()
        }));
    }
    let mut overlaps = 0;
    for write in writes {
        overlaps += write.await.unwrap();
    }

    assert_eq!(
        overlaps, 0,
        "write jobs ran inside each other's transactions"
    );
    store.close().await.unwrap();
    assert_eq!(names_on_disk(&path).len(), 64);
}

#[tokio::test]
async fn a_failing_job_rolls_back_only_itself() {
    let (_dir, path) = temp_db();
    let store = Store::open(
        &path,
        &[minicode_platform::store::ModuleSchema {
            id: "items",
            schema: ITEMS,
            migrations: &[],
        }],
    )
    .unwrap();

    insert(&store, "before").await;
    let failed = store
        .write(|tx| {
            tx.execute("INSERT INTO items (name) VALUES ('one')", [])?;
            tx.execute("INSERT INTO items (name) VALUES ('two')", [])?;
            Err::<(), _>(StoreError::Decode {
                what: "test failure".into(),
            })
        })
        .await;
    insert(&store, "after").await;
    store.close().await.unwrap();

    assert!(
        matches!(failed, Err(StoreError::Decode { .. })),
        "{failed:?}"
    );
    assert_eq!(names_on_disk(&path), ["before", "after"]);
}

#[tokio::test]
async fn domain_jobs_roll_back_failures_and_keep_their_error_type() {
    #[derive(Debug, PartialEq, Eq)]
    struct Refused(&'static str);

    let (_dir, path) = temp_db();
    let store = Store::open(
        &path,
        &[minicode_platform::store::ModuleSchema {
            id: "items",
            schema: ITEMS,
            migrations: &[],
        }],
    )
    .unwrap();
    let failed = store
        .write_job(|tx| {
            tx.execute("INSERT INTO items (name) VALUES ('refused')", [])
                .unwrap();
            Err::<(), _>(Refused("domain refusal"))
        })
        .await
        .unwrap();
    assert_eq!(failed, Err(Refused("domain refusal")));
    let saved = store
        .write_job(|tx| {
            tx.execute("INSERT INTO items (name) VALUES ('saved')", [])
                .unwrap();
            Ok::<_, Refused>("accepted")
        })
        .await
        .unwrap();
    assert_eq!(saved, Ok("accepted"));
    store.close().await.unwrap();
    assert_eq!(names_on_disk(&path), ["saved"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_read_completes_while_a_write_job_is_blocked() {
    let (_dir, path) = temp_db();
    let store = Store::open(
        &path,
        &[minicode_platform::store::ModuleSchema {
            id: "items",
            schema: ITEMS,
            migrations: &[],
        }],
    )
    .unwrap();
    insert(&store, "committed").await;

    let (started_tx, started) = oneshot::channel();
    let (release, release_rx) = std_mpsc::channel::<()>();
    let blocked = tokio::spawn({
        let store = store.clone();
        async move {
            store
                .write(move |tx| {
                    tx.execute("INSERT INTO items (name) VALUES ('uncommitted')", [])?;
                    started_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    Ok(())
                })
                .await
        }
    });
    started.await.unwrap();

    let read = tokio::time::timeout(
        READ_DEADLINE,
        store.read(|conn| {
            let mut stmt = conn.prepare("SELECT name FROM items ORDER BY rowid")?;
            let names = stmt
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(names)
        }),
    )
    .await;
    release.send(()).unwrap();
    blocked.await.unwrap().unwrap();

    let names = read
        .expect("the read waited for the blocked write job")
        .unwrap();
    assert_eq!(names, ["committed"]);
    store.close().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn close_commits_every_job_queued_before_it() {
    let (_dir, path) = temp_db();
    let store = Store::open(
        &path,
        &[minicode_platform::store::ModuleSchema {
            id: "items",
            schema: ITEMS,
            migrations: &[],
        }],
    )
    .unwrap();

    let (started_tx, started) = oneshot::channel();
    let (release, release_rx) = std_mpsc::channel::<()>();
    let first = tokio::spawn({
        let store = store.clone();
        async move {
            store
                .write(move |tx| {
                    started_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    tx.execute("INSERT INTO items (name) VALUES ('first')", [])?;
                    Ok(())
                })
                .await
        }
    });
    started.await.unwrap();

    let mut second = Box::pin(store.write(|tx| {
        tx.execute("INSERT INTO items (name) VALUES ('second')", [])?;
        Ok(())
    }));
    assert!(poll_once(second.as_mut()).is_pending());
    let mut closing = Box::pin(store.clone().close());
    assert!(poll_once(closing.as_mut()).is_pending());

    release.send(()).unwrap();
    closing.await.unwrap();
    second.await.unwrap();
    first.await.unwrap().unwrap();
    assert_eq!(names_on_disk(&path), ["first", "second"]);

    assert!(matches!(
        store.write(|_| Ok(())).await,
        Err(StoreError::Closed)
    ));
    assert!(matches!(
        store.read(|_| Ok(())).await,
        Err(StoreError::Closed)
    ));
}

#[tokio::test]
async fn a_panicking_job_leaves_the_writer_running() {
    let (_dir, path) = temp_db();
    let store = Store::open(
        &path,
        &[minicode_platform::store::ModuleSchema {
            id: "items",
            schema: ITEMS,
            migrations: &[],
        }],
    )
    .unwrap();

    let panicked = tokio::spawn({
        let store = store.clone();
        async move {
            store
                .write(|_| -> Result<(), StoreError> { panic!("job bug") })
                .await
        }
    })
    .await;
    assert!(panicked.unwrap_err().is_panic());

    insert(&store, "still writing").await;
    store.close().await.unwrap();
    assert_eq!(names_on_disk(&path), ["still writing"]);
}

#[tokio::test]
async fn the_writer_runs_with_the_product_pragmas() {
    let (_dir, path) = temp_db();
    let store = Store::open(&path, &[]).unwrap();
    let pragmas = store
        .write(|tx| {
            let text = |name: &str| -> Result<String, StoreError> {
                Ok(tx.query_row(&format!("PRAGMA {name}"), [], |row| row.get(0))?)
            };
            let int = |name: &str| -> Result<i64, StoreError> {
                Ok(tx.query_row(&format!("PRAGMA {name}"), [], |row| row.get(0))?)
            };
            Ok((
                text("journal_mode")?,
                int("synchronous")?,
                int("foreign_keys")?,
                int("busy_timeout")?,
                int("journal_size_limit")?,
            ))
        })
        .await
        .unwrap();
    store.close().await.unwrap();

    assert_eq!(pragmas, ("wal".to_owned(), 2, 1, 5000, 33_554_432));
}

#[tokio::test]
async fn database_wal_and_shm_are_created_owner_only() {
    use std::os::unix::fs::PermissionsExt;

    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o022));
    let (_dir, path) = temp_db();
    let store = Store::open(
        &path,
        &[minicode_platform::store::ModuleSchema {
            id: "items",
            schema: ITEMS,
            migrations: &[],
        }],
    )
    .unwrap();
    insert(&store, "x").await;

    for suffix in ["", "-wal", "-shm"] {
        let file = PathBuf::from(format!("{}{suffix}", path.display()));
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "{} has mode {mode:o}", file.display());
    }
    store.close().await.unwrap();
}
