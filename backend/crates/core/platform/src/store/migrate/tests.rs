use super::*;
use crate::store::Store;
use std::path::PathBuf;

const V0: &str = "CREATE TABLE items (id INTEGER PRIMARY KEY, body TEXT NOT NULL) STRICT;";
const V1: &str =
    "CREATE TABLE items (id INTEGER PRIMARY KEY, body TEXT NOT NULL, extra TEXT) STRICT;";
const ADD: Migration = Migration {
    version: 1,
    name: "extra",
    step: Step::Sql("ALTER TABLE items ADD COLUMN extra TEXT;"),
};
const LEDGER_ROWS: &str =
    "SELECT module, version, name, sha256 FROM _migrations ORDER BY module, version";

fn module(schema: &'static str, migrations: &'static [Migration]) -> ModuleSchema {
    ModuleSchema {
        id: "items",
        schema,
        migrations,
    }
}

fn temp_db() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("host.db");
    (dir, path)
}

async fn seed(path: &Path) {
    let store = Store::open(path, &[module(V0, &[])]).unwrap();
    store
        .write(|tx| {
            tx.execute("INSERT INTO items VALUES (1, '{\"old\":\"kept\"}')", [])?;
            Ok(())
        })
        .await
        .unwrap();
    store.close().await.unwrap();
}

fn ledger(path: &Path) -> Vec<(String, u32, String, String)> {
    let conn = Connection::open(path).unwrap();
    conn.prepare(LEDGER_ROWS)
        .unwrap()
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn body(path: &Path) -> String {
    Connection::open(path)
        .unwrap()
        .query_row("SELECT body FROM items WHERE id=1", [], |row| row.get(0))
        .unwrap()
}

fn backups(path: &Path) -> Vec<PathBuf> {
    let folder = super::super::backup_folder(path);
    if !folder.exists() {
        return Vec::new();
    }
    let mut paths: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "db"))
        .collect();
    paths.sort();
    paths
}

#[tokio::test]
async fn fresh_stamps_all_steps_without_running_them_or_backing_up() {
    let (_dir, path) = temp_db();
    Store::open(&path, &[module(V1, &[ADD])])
        .unwrap()
        .close()
        .await
        .unwrap();
    assert_eq!(
        ledger(&path).iter().map(|r| r.1).collect::<Vec<_>>(),
        [0, 1]
    );
    assert!(backups(&path).is_empty());
    Store::open(&path, &[module(V1, &[ADD])])
        .unwrap()
        .close()
        .await
        .unwrap();
    assert!(backups(&path).is_empty());
}

#[tokio::test]
async fn new_modules_are_created_and_stamped_in_module_order() {
    let (_dir, path) = temp_db();
    seed(&path).await;
    let new = ModuleSchema {
        id: "new",
        schema: "CREATE INDEX items_body ON items(body);",
        migrations: &[],
    };
    Store::open(&path, &[module(V0, &[]), new])
        .unwrap()
        .close()
        .await
        .unwrap();
    assert_eq!(
        ledger(&path)
            .iter()
            .map(|r| r.0.as_str())
            .collect::<Vec<_>>(),
        ["items", "new"]
    );
    assert_eq!(backups(&path).len(), 1);
    assert_eq!(body(&path), r#"{"old":"kept"}"#);
}

fn rewrite(tx: &Transaction<'_>) -> Result<(), MigrationError> {
    let json: String = tx.query_row("SELECT body FROM items WHERE id=1", [], |r| r.get(0))?;
    let mut value: serde_json::Value = serde_json::from_str(&json)?;
    value["new"] = value["old"].take();
    value.as_object_mut().expect("seed is object").remove("old");
    tx.execute("UPDATE items SET body=?1", [serde_json::to_string(&value)?])?;
    Ok(())
}

const REWRITE: Migration = Migration {
    version: 2,
    name: "json",
    step: Step::Rust {
        run: rewrite,
        source: "frozen rewrite source",
    },
};

#[tokio::test]
async fn sql_and_rust_json_steps_apply_once_and_add_column_matches_fresh() {
    let (_dir, path) = temp_db();
    seed(&path).await;
    Store::open(&path, &[module(V1, &[ADD, REWRITE])])
        .unwrap()
        .close()
        .await
        .unwrap();
    assert_eq!(body(&path), r#"{"new":"kept"}"#);
    assert_eq!(ledger(&path).len(), 3);
    let copies = backups(&path);
    assert_eq!(copies.len(), 1);
    assert_eq!(body(&copies[0]), r#"{"old":"kept"}"#);
    assert_eq!(ledger(&copies[0]).len(), 1);
    Store::open(&path, &[module(V1, &[ADD, REWRITE])])
        .unwrap()
        .close()
        .await
        .unwrap();
    assert_eq!(backups(&path), copies);
}

#[tokio::test]
async fn failing_second_step_rolls_back_first_step_data_and_ledger() {
    const FAIL: Migration = Migration {
        version: 2,
        name: "fail",
        step: Step::Sql("UPDATE items SET body='changed'; INSERT INTO absent VALUES (1);"),
    };
    let (_dir, path) = temp_db();
    seed(&path).await;
    let before = ledger(&path);
    assert!(matches!(
        Store::open(&path, &[module(V1, &[ADD, FAIL])]),
        Err(StoreError::Migration { version: 2, .. })
    ));
    assert_eq!(ledger(&path), before);
    assert_eq!(body(&path), r#"{"old":"kept"}"#);
    let conn = Connection::open(&path).unwrap();
    assert_eq!(
        conn.prepare("SELECT * FROM items").unwrap().column_count(),
        2
    );
    assert_eq!(backups(&path).len(), 1);
}

#[tokio::test]
async fn newer_unknown_gapped_and_edited_ledgers_refuse_before_any_write() {
    for (change, reason) in [
        (
            "INSERT INTO _migrations VALUES ('items',2,'future','hash')",
            "newer",
        ),
        (
            "INSERT INTO _migrations VALUES ('unknown',0,'baseline','hash')",
            "unknown",
        ),
        ("DELETE FROM _migrations WHERE version=0", "changed"),
        (
            "UPDATE _migrations SET name='edited' WHERE version=1",
            "changed",
        ),
        (
            "UPDATE _migrations SET sha256='edited' WHERE version=1",
            "changed",
        ),
        (
            "UPDATE _migrations SET sha256='edited' WHERE version=0",
            "changed",
        ),
    ] {
        let (_dir, path) = temp_db();
        Store::open(&path, &[module(V1, &[ADD])])
            .unwrap()
            .close()
            .await
            .unwrap();
        Connection::open(&path)
            .unwrap()
            .execute_batch(change)
            .unwrap();
        let before = std::fs::read(&path).unwrap();
        let checked = Store::check(&path, &[module(V1, &[ADD])]).unwrap_err();
        let error = Store::open(&path, &[module(V1, &[ADD])]).err().unwrap();
        assert_eq!(checked.to_string(), error.to_string());
        match reason {
            "newer" => assert!(matches!(
                error,
                StoreError::SchemaNewer {
                    stored: 2,
                    known: Some(1),
                    ..
                }
            )),
            "unknown" => assert!(matches!(error, StoreError::SchemaNewer { known: None, .. })),
            _ => assert!(matches!(error, StoreError::MigrationChanged { .. })),
        }
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(backups(&path).is_empty());
    }
}

#[tokio::test]
async fn changed_sql_and_rust_source_are_refused() {
    const SQL_EDIT: Migration = Migration {
        version: 1,
        name: "extra",
        step: Step::Sql("ALTER TABLE items ADD COLUMN extra TEXT; -- edited"),
    };
    const RUST_EDIT: Migration = Migration {
        version: 2,
        name: "json",
        step: Step::Rust {
            run: rewrite,
            source: "edited rewrite source",
        },
    };
    let (_dir, path) = temp_db();
    Store::open(&path, &[module(V1, &[ADD, REWRITE])])
        .unwrap()
        .close()
        .await
        .unwrap();
    for steps in [&[SQL_EDIT, REWRITE][..], &[ADD, RUST_EDIT][..]] {
        let before = std::fs::read(&path).unwrap();
        assert!(matches!(
            Store::open(&path, &[module(V1, steps)]),
            Err(StoreError::MigrationChanged { .. })
        ));
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
}

#[tokio::test]
async fn pre_ledger_refuses_and_immutable_probe_does_not_check_history() {
    let (_dir, path) = temp_db();
    seed(&path).await;
    Connection::open(&path)
        .unwrap()
        .execute_batch("DROP TABLE _migrations")
        .unwrap();
    let before = std::fs::read(&path).unwrap();
    let error = Store::open(&path, &[module(V0, &[])]).err().unwrap();
    assert!(matches!(error, StoreError::SchemaChanged { .. }));
    assert_eq!(
        error.to_string(),
        format!(
            "{0} predates storage migrations; delete {0} to reset",
            path.display()
        )
    );
    assert!(matches!(
        crate::store::read_immutable(&path, |_| Ok(())).unwrap(),
        crate::store::Immutable::Minicode(())
    ));
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn invalid_declarations_do_not_even_create_a_database_file() {
    const GAP: Migration = Migration {
        version: 2,
        name: "gap",
        step: Step::Sql("SELECT 1;"),
    };
    const DUP: Migration = Migration {
        version: 2,
        name: "extra",
        step: Step::Sql("SELECT 1;"),
    };
    const EMPTY: Migration = Migration {
        version: 1,
        name: "empty",
        step: Step::Sql("  "),
    };
    for m in [
        module(V0, &[GAP]),
        module(V0, &[ADD, DUP]),
        module(V0, &[EMPTY]),
        module("", &[ADD]),
    ] {
        let (_dir, path) = temp_db();
        assert!(matches!(
            Store::open(&path, &[m]),
            Err(StoreError::Migration { version: 0, .. })
        ));
        assert!(!path.exists());
    }
}

#[tokio::test]
async fn drift_detects_unique_check_and_literal_changes_on_every_open() {
    for (old, new) in [
        ("CREATE TABLE t(x TEXT UNIQUE);", "CREATE TABLE t(x TEXT);"),
        (
            "CREATE TABLE t(x INTEGER CHECK(x>0));",
            "CREATE TABLE t(x INTEGER CHECK(x>=0));",
        ),
        (
            "CREATE TABLE t(x TEXT DEFAULT 'a  b');",
            "CREATE TABLE t(x TEXT DEFAULT 'a b');",
        ),
        (
            "CREATE TABLE t(x TEXT DEFAULT \"NULL\");",
            "CREATE TABLE t(x TEXT DEFAULT NULL);",
        ),
    ] {
        let (_dir, path) = temp_db();
        Store::open(&path, &[module(old, &[])])
            .unwrap()
            .close()
            .await
            .unwrap();
        assert!(
            matches!(Store::open(&path,&[module(new,&[])]),Err(StoreError::SchemaDrift{diff,..}) if diff.contains("stored") && diff.contains("expected") && diff.contains("t"))
        );
        assert!(backups(&path).is_empty());
    }
}

#[tokio::test]
async fn table_rebuild_rename_matches_fresh_with_references_and_index() {
    const OLD: &str = "CREATE TABLE x(id INTEGER PRIMARY KEY, body TEXT);
        CREATE TABLE child(parent INTEGER REFERENCES \"x\"(id));
        CREATE INDEX x_body ON \"x\"(body);";
    const NEW: &str = "CREATE TABLE x(id INTEGER PRIMARY KEY, body TEXT, extra TEXT);
        CREATE TABLE child(parent INTEGER REFERENCES x(id));
        CREATE INDEX x_body ON x(body);";
    const REBUILD: Migration = Migration {
        version: 1,
        name: "rebuild",
        step: Step::Sql(
            "CREATE TABLE new_x(id INTEGER PRIMARY KEY, body TEXT, extra TEXT);
             INSERT INTO new_x(id, body) SELECT id, body FROM x;
             DROP TABLE x;
             CREATE INDEX x_body ON new_x(body);
             ALTER TABLE new_x RENAME TO x;",
        ),
    };
    let (_dir, path) = temp_db();
    let store = Store::open(&path, &[module(OLD, &[])]).unwrap();
    store
        .write(|tx| {
            tx.execute_batch("INSERT INTO x VALUES(1,'kept'); INSERT INTO child VALUES(1);")?;
            Ok(())
        })
        .await
        .unwrap();
    store.close().await.unwrap();
    let store = Store::open(&path, &[module(NEW, &[REBUILD])]).unwrap();
    store.close().await.unwrap();
    let conn = Connection::open(&path).unwrap();
    let row: (String, Option<String>, i64) = conn
        .query_row(
            "SELECT body, extra, child.parent FROM x JOIN child ON child.parent=x.id",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(row, ("kept".to_owned(), None, 1));
}

#[tokio::test]
async fn drift_after_pending_step_rolls_back_data_and_ledger() {
    const CHANGE: Migration = Migration {
        version: 1,
        name: "change",
        step: Step::Sql("UPDATE items SET body='wrong';"),
    };
    let (_dir, path) = temp_db();
    seed(&path).await;
    let before = ledger(&path);
    assert!(matches!(
        Store::open(&path, &[module(V1, &[CHANGE])]),
        Err(StoreError::SchemaDrift { .. })
    ));
    assert_eq!(ledger(&path), before);
    assert_eq!(body(&path), r#"{"old":"kept"}"#);
}

#[tokio::test]
async fn foreign_keys_are_off_for_rebuild_but_violations_cannot_commit() {
    const OLD: &str = "CREATE TABLE parent(id INTEGER PRIMARY KEY); CREATE TABLE child(id INTEGER REFERENCES parent(id) ON DELETE CASCADE);";
    const NEW: &str = "CREATE TABLE parent(id INTEGER PRIMARY KEY, x TEXT); CREATE TABLE child(id INTEGER REFERENCES parent(id) ON DELETE CASCADE);";
    const REBUILD: Migration = Migration {
        version: 1,
        name: "rebuild",
        step: Step::Sql(
            "CREATE TABLE new_parent(id INTEGER PRIMARY KEY,x TEXT); INSERT INTO new_parent(id) SELECT id FROM parent; DROP TABLE parent; ALTER TABLE new_parent RENAME TO parent;",
        ),
    };
    const VIOLATE: Migration = Migration {
        version: 1,
        name: "violate",
        step: Step::Sql("INSERT INTO child VALUES(99);"),
    };
    let (_dir, path) = temp_db();
    let store = Store::open(&path, &[module(OLD, &[])]).unwrap();
    store
        .write(|tx| {
            tx.execute_batch("INSERT INTO parent VALUES(1); INSERT INTO child VALUES(1);")?;
            Ok(())
        })
        .await
        .unwrap();
    store.close().await.unwrap();
    Store::open(&path, &[module(NEW, &[REBUILD])])
        .unwrap()
        .close()
        .await
        .unwrap();
    assert_eq!(
        Connection::open(&path)
            .unwrap()
            .query_row("SELECT count(*) FROM child", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
    let (_dir, path) = temp_db();
    Store::open(&path, &[module(OLD, &[])])
        .unwrap()
        .close()
        .await
        .unwrap();
    let before = ledger(&path);
    assert!(
        matches!(Store::open(&path,&[module(OLD,&[VIOLATE])]),Err(StoreError::Migration{source,..}) if source.0.contains("child"))
    );
    assert_eq!(ledger(&path), before);
    assert_eq!(
        Connection::open(&path)
            .unwrap()
            .query_row("SELECT count(*) FROM child", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn backup_failure_prevents_any_migration() {
    let (_dir, path) = temp_db();
    seed(&path).await;
    std::fs::write(super::super::backup_folder(&path), b"not a directory").unwrap();
    let before = ledger(&path);
    let error = Store::open(&path, &[module(V1, &[ADD])]).err().unwrap();
    assert!(matches!(error, StoreError::Backup { .. }));
    assert!(error.to_string().starts_with(&format!(
        "cannot back up {} before migrating:",
        path.display()
    )));
    assert_eq!(ledger(&path), before);
    assert_eq!(body(&path), r#"{"old":"kept"}"#);
}

#[tokio::test]
async fn backup_removes_only_its_interrupted_temporary_files() {
    let (_dir, path) = temp_db();
    seed(&path).await;
    let folder = super::super::backup_folder(&path);
    crate::fs::ensure_private_dir(&folder).unwrap();
    let partial = folder.join(".host-backup-00000000-0000-0000-0000-000000000000.tmp");
    std::fs::write(&partial, b"partial vacuum").unwrap();
    let other_prefix = folder.join("other-backup-00000000-0000-0000-0000-000000000000.tmp");
    let other_suffix = folder.join(".host-backup-00000000-0000-0000-0000-000000000000.keep");
    for other in [&other_prefix, &other_suffix] {
        std::fs::write(other, b"kept").unwrap();
    }
    let directory = folder.join(".host-backup-directory.tmp");
    std::fs::create_dir(&directory).unwrap();
    Store::open(&path, &[module(V1, &[ADD])])
        .unwrap()
        .close()
        .await
        .unwrap();
    assert!(!partial.exists());
    for other in [&other_prefix, &other_suffix] {
        assert_eq!(std::fs::read(other).unwrap(), b"kept");
    }
    assert!(directory.is_dir());
    let copy = std::fs::read_dir(&folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.to_string_lossy().ends_with("-before-migration.db"))
        .unwrap();
    assert_eq!(body(&copy), r#"{"old":"kept"}"#);
    assert_eq!(ledger(&copy).len(), 1);
    assert_eq!(ledger(&path).len(), 2);
}

#[tokio::test]
async fn backup_retention_keeps_three_private_complete_copies() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, path) = temp_db();
    seed(&path).await;
    const FAIL: Migration = Migration {
        version: 2,
        name: "fail",
        step: Step::Sql("SELECT * FROM absent;"),
    };
    for _ in 0..5 {
        assert!(Store::open(&path, &[module(V1, &[ADD, FAIL])]).is_err());
    }
    let copies = backups(&path);
    assert_eq!(copies.len(), 3);
    for copy in copies {
        assert_eq!(body(&copy), r#"{"old":"kept"}"#);
        assert_eq!(
            std::fs::metadata(copy).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert_eq!(
        std::fs::read_dir(super::super::backup_folder(&path))
            .unwrap()
            .count(),
        3
    );
}

#[test]
fn normalization_preserves_quotes_and_removes_only_outside_comments_and_spaces() {
    assert_eq!(
        schema::normalize(
            "CREATE /* comment */ TABLE \"items\" ( x TEXT, y TEXT DEFAULT '-- /*  literal */' )"
        ),
        "CREATE TABLE items(x TEXT,y TEXT DEFAULT '-- /*  literal */')"
    );
    assert_eq!(
        schema::normalize("SELECT 'a''  b', \"odd name\", [odd  name], `odd  name` -- ignore\n"),
        "SELECT 'a''  b',\"odd name\",[odd  name],`odd  name`"
    );
    for sql in [
        "CREATE TABLE IF NOT EXISTS \"x\"(id INTEGER)",
        "CREATE UNIQUE INDEX IF NOT EXISTS \"i\" ON \"x\"(id)",
        "CREATE VIEW IF NOT EXISTS \"v\" AS SELECT id FROM x",
        "CREATE TRIGGER IF NOT EXISTS \"t\" AFTER INSERT ON \"x\" BEGIN SELECT 1; END",
    ] {
        assert_eq!(
            schema::normalize(sql),
            schema::normalize(&sql.replace('"', ""))
        );
    }
    for sql in [
        "CREATE TABLE x(\"id\" INTEGER)",
        "CREATE TABLE x(id TEXT DEFAULT \"NULL\")",
        "CREATE INDEX i ON x(\"id\")",
        "CREATE VIEW v AS SELECT \"id\" FROM x",
        "CREATE TRIGGER t AFTER INSERT ON x BEGIN SELECT \"NULL\"; END",
    ] {
        assert_ne!(
            schema::normalize(sql),
            schema::normalize(&sql.replace('"', ""))
        );
    }
}

#[tokio::test]
async fn backup_sync_and_rename_finish_before_steps_and_sync_failure_blocks_them() {
    use std::cell::RefCell;
    const CHANGE: Migration = Migration {
        version: 1,
        name: "change",
        step: Step::Sql("UPDATE items SET body='changed';"),
    };
    for fail in [false, true] {
        let (_dir, path) = temp_db();
        seed(&path).await;
        let before = ledger(&path);
        let stages = RefCell::new(Vec::new());
        let mut conn = Connection::open(&path).unwrap();
        let result = apply_with_backup(
            &mut conn,
            &path,
            &[module(V0, &[CHANGE])],
            false,
            |conn, db| {
                assert!(conn.is_autocommit(), "backup must run before BEGIN");
                let old: String = conn
                    .query_row("SELECT body FROM items WHERE id=1", [], |r| r.get(0))
                    .unwrap();
                assert_eq!(old, r#"{"old":"kept"}"#, "steps ran before backup");
                backup::copy_with(
                    conn,
                    db,
                    |file| {
                        assert!(
                            backups(db).is_empty(),
                            "snapshot was renamed before file sync"
                        );
                        assert!(stages.borrow().iter().all(|s| *s == "parent"));
                        file.sync_all()?;
                        stages.borrow_mut().push("file");
                        Ok(())
                    },
                    |folder| {
                        if folder.file_name().is_some_and(|n| n == "backups") {
                            assert_eq!(
                                backups(db).len(),
                                1,
                                "directory sync must follow snapshot rename"
                            );
                            assert!(
                                stages.borrow().contains(&"file"),
                                "directory synced before file"
                            );
                            assert_eq!(body(&backups(db)[0]), r#"{"old":"kept"}"#);
                            if fail {
                                return Err(std::io::Error::other(
                                    "injected directory sync failure",
                                ));
                            }
                            crate::fs::sync_dir(folder)?;
                            stages.borrow_mut().push("backup directory");
                        } else {
                            crate::fs::sync_dir(folder)?;
                            stages.borrow_mut().push("parent");
                        }
                        Ok(())
                    },
                )
                .map_err(|source| StoreError::Backup {
                    path: db.to_owned(),
                    source,
                })
            },
        );
        drop(conn);
        if fail {
            assert!(matches!(result, Err(StoreError::Backup { .. })));
            assert_eq!(ledger(&path), before);
            assert_eq!(body(&path), r#"{"old":"kept"}"#);
            assert_eq!(*stages.borrow(), ["parent", "file"]);
        } else {
            result.unwrap();
            assert_eq!(body(&path), "changed");
            assert_eq!(
                *stages.borrow(),
                ["parent", "file", "backup directory", "backup directory"]
            );
        }
    }
}

#[tokio::test]
async fn later_module_failure_rolls_back_steps_and_new_modules_together() {
    const CHANGE: Migration = Migration {
        version: 1,
        name: "change",
        step: Step::Sql("UPDATE items SET body='changed';"),
    };
    const FAIL: Migration = Migration {
        version: 1,
        name: "fail",
        step: Step::Sql("SELECT * FROM missing;"),
    };
    let (_dir, path) = temp_db();
    let tail = || ModuleSchema {
        id: "tail",
        schema: "CREATE TABLE tail(x TEXT);",
        migrations: &[],
    };
    let store = Store::open(&path, &[module(V0, &[]), tail()]).unwrap();
    store
        .write(|tx| {
            tx.execute("INSERT INTO items VALUES(1,'kept')", [])?;
            Ok(())
        })
        .await
        .unwrap();
    store.close().await.unwrap();
    let before = ledger(&path);
    let new = ModuleSchema {
        id: "new",
        schema: "CREATE TABLE new_table(x TEXT);",
        migrations: &[],
    };
    let tail = ModuleSchema {
        id: "tail",
        schema: "CREATE TABLE tail(x TEXT);",
        migrations: &[FAIL],
    };
    assert!(
        matches!(Store::open(&path,&[module(V0,&[CHANGE]),new,tail]),Err(StoreError::Migration{module,..}) if module=="tail")
    );
    assert_eq!(ledger(&path), before);
    assert_eq!(body(&path), "kept");
    assert!(
        !Connection::open(&path)
            .unwrap()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='new_table')",
                [],
                |r| r.get::<_, bool>(0)
            )
            .unwrap()
    );
}

#[tokio::test]
async fn history_is_rechecked_inside_the_upgrade_transaction() {
    let (_dir, path) = temp_db();
    seed(&path).await;
    let mut conn = Connection::open(&path).unwrap();
    let result = apply_with_backup(&mut conn, &path, &[module(V1, &[ADD])], false, |conn, _| {
        conn.execute(
            "INSERT INTO _migrations VALUES('later_writer',0,'baseline',?1)",
            [hash("")],
        )?;
        Ok(())
    });
    drop(conn);
    assert!(
        matches!(result,Err(StoreError::SchemaNewer{module,known:None,..}) if module=="later_writer")
    );
    assert_eq!(body(&path), r#"{"old":"kept"}"#);
    assert_eq!(
        ledger(&path).iter().filter(|row| row.0 == "items").count(),
        1
    );
    assert_eq!(
        Connection::open(&path)
            .unwrap()
            .prepare("SELECT * FROM items")
            .unwrap()
            .column_count(),
        2
    );
}

#[test]
fn refusal_diagnostics_match_the_storage_contract() {
    let path = PathBuf::from("/data/db/host.db");
    let cases = [
        (
            StoreError::SchemaNewer {
                path: path.clone(),
                module: "items".into(),
                stored: 2,
                known: Some(1),
            },
            "/data/db/host.db was written by a newer Minicode (items version 2, this build knows 1); install the newer build or restore a backup from /data/db/backups",
        ),
        (
            StoreError::SchemaNewer {
                path: path.clone(),
                module: "unknown".into(),
                stored: 0,
                known: None,
            },
            "/data/db/host.db was written by a newer Minicode (unknown version 0, this build knows no such module); install the newer build or restore a backup from /data/db/backups",
        ),
        (
            StoreError::MigrationChanged {
                path: path.clone(),
                module: "items".into(),
                version: 1,
            },
            "/data/db/host.db ran items step 1 with different content than this build; restore a backup from /data/db/backups",
        ),
        (
            StoreError::Migration {
                path: path.clone(),
                module: "items".into(),
                version: 1,
                source: MigrationError("bad JSON".into()),
            },
            "cannot migrate /data/db/host.db: items step 1: bad JSON",
        ),
        (
            StoreError::SchemaDrift {
                path: path.clone(),
                diff: "stored table t; expected table u".into(),
            },
            "/data/db/host.db does not match this build's schema after migrating: stored table t; expected table u",
        ),
        (
            StoreError::Backup {
                path,
                source: backup::BackupError::Io(std::io::Error::other("disk failure")),
            },
            "cannot back up /data/db/host.db before migrating: disk failure",
        ),
    ];
    for (error, expected) in cases {
        assert_eq!(error.to_string(), expected);
    }
}

fn fingerprint(path: &Path) -> (String, std::time::SystemTime) {
    (
        hex::encode(Sha256::digest(std::fs::read(path).unwrap())),
        std::fs::metadata(path).unwrap().modified().unwrap(),
    )
}

#[tokio::test]
async fn check_refuses_drift_as_open_does_without_writing_the_file() {
    let (_dir, path) = temp_db();
    seed(&path).await;
    let before = fingerprint(&path);
    let checked = Store::check(&path, &[module(V1, &[])]).unwrap_err();
    assert_eq!(fingerprint(&path), before);
    assert!(
        matches!(checked, StoreError::SchemaDrift { .. }),
        "{checked}"
    );
    let opened = Store::open(&path, &[module(V1, &[])]).err().unwrap();
    assert_eq!(checked.to_string(), opened.to_string());
}

#[tokio::test]
async fn check_accepts_a_matching_or_missing_database() {
    let (_dir, path) = temp_db();
    Store::check(&path, &[module(V0, &[])]).unwrap();
    assert!(!path.exists());
    seed(&path).await;
    let before = fingerprint(&path);
    Store::check(&path, &[module(V0, &[])]).unwrap();
    assert_eq!(fingerprint(&path), before);
}

#[tokio::test]
async fn check_without_pending_steps_does_not_copy_data() {
    let (_dir, path) = temp_db();
    seed(&path).await;
    crate::store::CHECK_COPIES.with(|copies| copies.set(0));
    Store::check(&path, &[module(V0, &[])]).unwrap();
    assert_eq!(crate::store::CHECK_COPIES.with(|copies| copies.get()), 0);
}

#[tokio::test]
async fn check_without_pending_steps_refuses_invalid_foreign_keys() {
    const SCHEMA: &str = "CREATE TABLE parent(id INTEGER PRIMARY KEY); CREATE TABLE child(id INTEGER REFERENCES parent(id));";
    let (_dir, path) = temp_db();
    Store::open(&path, &[module(SCHEMA, &[])])
        .unwrap()
        .close()
        .await
        .unwrap();
    Connection::open(&path)
        .unwrap()
        .execute_batch("PRAGMA foreign_keys=OFF; INSERT INTO child VALUES(9)")
        .unwrap();
    let before = fingerprint(&path);
    let checked = Store::check(&path, &[module(SCHEMA, &[])]).unwrap_err();
    let opened = Store::open(&path, &[module(SCHEMA, &[])]).err().unwrap();
    assert_eq!(checked.to_string(), opened.to_string());
    assert_eq!(fingerprint(&path), before);
}

#[tokio::test]
async fn check_creates_a_module_the_ledger_lacks_only_on_its_copy() {
    let (_dir, path) = temp_db();
    seed(&path).await;
    let before = fingerprint(&path);
    let new = ModuleSchema {
        id: "new",
        schema: "CREATE INDEX items_body ON items(body);",
        migrations: &[],
    };
    Store::check(&path, &[module(V0, &[]), new]).unwrap();
    assert_eq!(fingerprint(&path), before);
    assert_eq!(
        ledger(&path)
            .iter()
            .map(|r| r.0.as_str())
            .collect::<Vec<_>>(),
        ["items"]
    );
    assert!(backups(&path).is_empty());
}

#[tokio::test]
async fn check_sees_a_commit_only_in_the_wal() {
    let (_dir, path) = temp_db();
    let store = Store::open(&path, &[module(V0, &[])]).unwrap();
    store
        .write(|tx| {
            tx.execute_batch("CREATE TABLE drifted (x TEXT);")?;
            Ok(())
        })
        .await
        .unwrap();
    let wal = path.with_file_name("host.db-wal");
    assert!(std::fs::metadata(&wal).unwrap().len() > 0);
    let checked = Store::check(&path, &[module(V0, &[])]).unwrap_err();
    assert!(
        matches!(&checked, StoreError::SchemaDrift { diff, .. } if diff.contains("drifted")),
        "{checked}"
    );
    store.close().await.unwrap();
}
