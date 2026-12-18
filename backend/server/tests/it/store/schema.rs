use minicode_kernel::error::ErrorCode;
use minicode_platform::store::{ModuleSchema, Store, StoreError};
use minicode_protocol::Namespace;
use minicode_runtime::backend::SCHEMA as BACKEND_SCHEMA;
use minicode_runtime::backend::meta::load_identity;
use rusqlite::Connection;
use std::path::PathBuf;

fn module(id: &'static str, schema: &'static str) -> ModuleSchema {
    ModuleSchema {
        id,
        schema,
        migrations: &[],
    }
}

fn temp_db() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("host.db");
    (dir, path)
}

#[tokio::test]
async fn schema_creation_and_reopen_preserve_the_backend_data() {
    let (_dir, path) = temp_db();
    let store = Store::open(&path, &[module("backend", BACKEND_SCHEMA)]).unwrap();
    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO metadata (key, value) VALUES ('kept', 'value')",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    store.close().await.unwrap();
    let store = Store::open(&path, &[module("backend", BACKEND_SCHEMA)]).unwrap();
    let kept: String = store
        .read(|conn| {
            Ok(
                conn.query_row("SELECT value FROM metadata WHERE key = 'kept'", [], |row| {
                    row.get(0)
                })?,
            )
        })
        .await
        .unwrap();
    store.close().await.unwrap();
    assert_eq!(kept, "value");
}
#[tokio::test]
async fn module_order_and_atomic_schema_creation() {
    const ITEMS: &str = "CREATE TABLE items (name TEXT);";
    const INDEX: &str = "CREATE INDEX items_name ON items (name);";
    let (_dir, path) = temp_db();
    let Err(error) = Store::open(&path, &[module("index", INDEX), module("items", ITEMS)]) else {
        panic!("index created before its table");
    };
    assert!(matches!(error, StoreError::Schema { .. }));
    let conn = Connection::open(&path).unwrap();
    let objects: i64 = conn
        .query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))
        .unwrap();
    let application_id: i32 = conn
        .query_row("PRAGMA application_id", [], |row| row.get(0))
        .unwrap();
    assert_eq!((objects, application_id), (0, 0));
    drop(conn);
    let Err(error) = Store::open(
        &path,
        &[
            module("items", ITEMS),
            module("broken", "CREATE TABLE broken (;"),
        ],
    ) else {
        panic!("broken schema created");
    };
    assert!(matches!(error, StoreError::Schema { .. }));
    Store::open(&path, &[module("items", ITEMS), module("index", INDEX)])
        .unwrap()
        .close()
        .await
        .unwrap();
    Store::open(&path, &[module("items", ITEMS), module("index", INDEX)])
        .unwrap()
        .close()
        .await
        .unwrap();
}

#[tokio::test]
async fn foreign_application_id_is_refused() {
    for (name, setup, expected_id) in [
        ("untagged.db", "CREATE TABLE theirs (x TEXT);", 0),
        (
            "tagged.db",
            "PRAGMA application_id = 305419896;",
            0x1234_5678,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        minicode_platform::fs::create_private_file(&path).unwrap();
        Connection::open(&path)
            .unwrap()
            .execute_batch(setup)
            .unwrap();
        let before = std::fs::read(&path).unwrap();

        let Err(err) = Store::open(&path, &[module("backend", BACKEND_SCHEMA)]) else {
            panic!("{name} opened");
        };
        let StoreError::ForeignDatabase {
            path: refused,
            application_id,
        } = &err
        else {
            panic!("{name}: expected ForeignDatabase, got {err:?}");
        };
        assert_eq!(refused, &path);
        assert_eq!(*application_id, expected_id);
        assert_eq!(
            err.to_string(),
            format!(
                "{} is not a Minicode database (application_id 0x{expected_id:08X})",
                path.display()
            )
        );
        assert_eq!(std::fs::read(&path).unwrap(), before, "{name} changed");
        assert!(
            !dir.path().join(format!("{name}-wal")).exists(),
            "{name} was switched to WAL"
        );
    }
}

#[tokio::test]
async fn other_namespace_is_refused() {
    let (_dir, path) = temp_db();
    let store = Store::open(&path, &[module("backend", BACKEND_SCHEMA)]).unwrap();
    let first = load_identity(&store, Namespace::Dev).await.unwrap();
    store.close().await.unwrap();
    assert_eq!(first.namespace, Namespace::Dev);
    let environment_id = uuid::Uuid::parse_str(&first.environment_id).unwrap();
    assert_eq!(environment_id.get_version_num(), 4);
    let metadata = || -> Vec<(String, String)> {
        let conn = Connection::open(&path).unwrap();
        let mut stmt = conn
            .prepare("SELECT key, value FROM metadata ORDER BY key")
            .unwrap();
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    let recorded = metadata();

    let store = Store::open(&path, &[module("backend", BACKEND_SCHEMA)]).unwrap();
    let refused = load_identity(&store, Namespace::Prod).await.unwrap_err();
    let again = load_identity(&store, Namespace::Dev).await.unwrap();
    store.close().await.unwrap();

    assert_eq!(refused.code, ErrorCode::Conflict);
    assert_eq!(refused.reason.as_deref(), Some("namespace_mismatch"));
    assert!(
        refused.message.contains("namespace dev") && refused.message.contains("namespace prod"),
        "{}",
        refused.message
    );
    assert_eq!(again, first);
    assert_eq!(metadata(), recorded);
}
