use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use rusqlite::Connection;

use super::{Immutable, ModuleSchema, Store, StoreError, read_immutable};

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
