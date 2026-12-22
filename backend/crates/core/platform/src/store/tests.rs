use std::os::unix::fs::PermissionsExt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use rusqlite::Connection;
use tokio::sync::Notify;

use super::{
    BACKGROUND_READERS, INTERACTIVE_READER_RESERVE, Immutable, ModuleSchema, Store, StoreError,
    read_immutable,
};

#[tokio::test(start_paused = true)]
async fn paused_time_holds_still_during_a_write() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("test.db"), &[]).unwrap();
    let started = tokio::time::Instant::now();
    let timer = tokio::spawn(tokio::time::sleep(Duration::from_secs(60 * 60)));
    tokio::task::yield_now().await;
    store
        .write(|_| {
            std::thread::sleep(Duration::from_millis(20));
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(started.elapsed(), Duration::ZERO);
    timer.abort();
    store.close().await.unwrap();
}

const KV: ModuleSchema = ModuleSchema {
    id: "kv",
    schema: "CREATE TABLE kv (key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT;",
    migrations: &[],
};

fn read_kv(conn: &Connection) -> Option<String> {
    conn.query_row("SELECT value FROM kv WHERE key = 'id'", [], |row| {
        row.get(0)
    })
    .ok()
}

#[tokio::test]
async fn the_rehearsal_hands_its_reader_rows_still_in_the_wal_and_only_of_a_minicode_database() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("host.db");
    let mut seen = None;
    Store::check_reading(&path, &[KV], |conn| seen = Some(read_kv(conn))).unwrap();
    assert_eq!(seen, None, "a missing database has nothing to read");
    assert!(!path.exists());

    let store = Store::open(&path, &[KV]).unwrap();
    store
        .write(|tx| {
            tx.execute("INSERT INTO kv VALUES ('id', 'env-1')", [])?;
            Ok(())
        })
        .await
        .unwrap();
    let immutable = read_immutable(&path, |conn| Ok(read_kv(conn))).unwrap();
    assert!(
        matches!(immutable, Immutable::Minicode(None)),
        "the row is still only in the -wal"
    );
    Store::check_reading(&path, &[KV], |conn| seen = Some(read_kv(conn))).unwrap();
    assert_eq!(seen, Some(Some("env-1".to_owned())));
    store.close().await.unwrap();

    let foreign = dir.path().join("foreign.db");
    Connection::open(&foreign)
        .unwrap()
        .execute_batch("CREATE TABLE kv (key TEXT, value TEXT);")
        .unwrap();
    std::fs::set_permissions(&foreign, std::fs::Permissions::from_mode(0o600)).unwrap();
    let mut called = false;
    let checked = Store::check_reading(&foreign, &[KV], |_| called = true).unwrap_err();
    assert!(
        matches!(checked, StoreError::ForeignDatabase { .. }),
        "{checked}"
    );
    assert!(!called, "a database of another program is never read");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interactive_reads_keep_reserved_headroom_during_background_burst() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("burst.db"), &[KV]).unwrap();
    store
        .write(|tx| {
            tx.execute("INSERT INTO kv VALUES ('id', 'live')", [])?;
            Ok(())
        })
        .await
        .unwrap();

    let entered = Arc::new(AtomicUsize::new(0));
    let entered_notify = Arc::new(Notify::new());
    let release = Arc::new((Mutex::new(false), Condvar::new()));

    let mut background = Vec::new();
    for _ in 0..(BACKGROUND_READERS + 4) {
        let store = store.clone();
        let entered = Arc::clone(&entered);
        let entered_notify = Arc::clone(&entered_notify);
        let release = Arc::clone(&release);
        background.push(tokio::spawn(async move {
            store
                .read(move |conn| {
                    if entered.fetch_add(1, Ordering::AcqRel) + 1 >= BACKGROUND_READERS {
                        entered_notify.notify_waiters();
                    }
                    let (lock, condvar) = &*release;
                    let mut released = lock.lock().unwrap();
                    while !*released {
                        released = condvar.wait(released).unwrap();
                    }
                    Ok(read_kv(conn))
                })
                .await
        }));
    }

    while entered.load(Ordering::Acquire) < BACKGROUND_READERS {
        let notified = entered_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if entered.load(Ordering::Acquire) >= BACKGROUND_READERS {
            break;
        }
        notified.await;
    }

    let mut interactive = Vec::new();
    for _ in 0..INTERACTIVE_READER_RESERVE {
        let store = store.clone();
        interactive.push(tokio::spawn(async move {
            store.read_interactive(|conn| Ok(read_kv(conn))).await
        }));
    }
    for task in interactive {
        assert_eq!(task.await.unwrap().unwrap(), Some("live".to_owned()));
    }

    assert_eq!(entered.load(Ordering::Acquire), BACKGROUND_READERS);
    {
        let (lock, condvar) = &*release;
        *lock.lock().unwrap() = true;
        condvar.notify_all();
    }
    for task in background {
        assert_eq!(task.await.unwrap().unwrap(), Some("live".to_owned()));
    }
    store.close().await.unwrap();
}
