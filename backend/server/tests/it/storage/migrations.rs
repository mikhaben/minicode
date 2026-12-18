use minicode_platform::store::{ModuleSchema, Step, Store};
use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tracing_subscriber::prelude::*;

const LEDGER: &str = "CREATE TABLE _migrations (
    module TEXT NOT NULL, version INTEGER NOT NULL, name TEXT NOT NULL, sha256 TEXT NOT NULL,
    PRIMARY KEY (module, version)
) STRICT;";

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/storage")
}

fn hash(source: &str) -> String {
    hex::encode(Sha256::digest(source.as_bytes()))
}

fn source(step: &Step) -> &'static str {
    match step {
        Step::Sql(sql) => sql,
        Step::Rust { source, .. } => source,
    }
}

fn stamp(conn: &Connection, module: &ModuleSchema, version: usize) {
    conn.execute(
        "INSERT INTO _migrations VALUES (?1,0,'baseline',?2)",
        params![module.id, hash("")],
    )
    .unwrap();
    for step in &module.migrations[..version] {
        conn.execute(
            "INSERT INTO _migrations VALUES (?1,?2,?3,?4)",
            params![module.id, step.version, step.name, hash(source(&step.step))],
        )
        .unwrap();
    }
}

#[tokio::test]
async fn every_snapshot_upgrades_and_latest_matches_current_schema() {
    let modules = minicode_host::module_schemas();
    let mut expected_files = BTreeSet::new();
    for module in &modules {
        let newest = module.migrations.len();
        let current = fixtures().join(module.id).join(format!("v{newest}.sql"));
        assert_eq!(
            std::fs::read_to_string(&current).unwrap(),
            module.schema,
            "{} schema.sql differs from its newest snapshot: copy it there and update snapshots.txt \
             (D345)",
            module.id
        );
        for version in 0..=newest {
            let snapshot = fixtures().join(module.id).join(format!("v{version}.sql"));
            expected_files.insert(snapshot.clone());
            let sql = std::fs::read_to_string(&snapshot)
                .unwrap_or_else(|e| panic!("missing snapshot {}: {e}", snapshot.display()));
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("host.db");
            minicode_platform::fs::create_private_file(&path).unwrap();
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch("PRAGMA application_id=1296256836;")
                .unwrap();
            conn.execute_batch(LEDGER).unwrap();
            for other in &modules {
                conn.execute_batch(if other.id == module.id {
                    &sql
                } else {
                    other.schema
                })
                .unwrap();
                stamp(
                    &conn,
                    other,
                    if other.id == module.id {
                        version
                    } else {
                        other.migrations.len()
                    },
                );
            }
            drop(conn);
            let store = Store::open(&path, &modules)
                .unwrap_or_else(|e| panic!("{} v{version}: {e}", module.id));
            store.close().await.unwrap();
        }
    }
    let actual_files: BTreeSet<_> = std::fs::read_dir(fixtures())
        .unwrap()
        .filter_map(|entry| {
            let entry = entry.unwrap();
            entry.file_type().unwrap().is_dir().then_some(entry.path())
        })
        .flat_map(|dir| {
            std::fs::read_dir(dir)
                .unwrap()
                .map(|entry| entry.unwrap().path())
        })
        .collect();
    assert_eq!(
        actual_files, expected_files,
        "snapshot inventory differs from declared module versions"
    );
}

#[test]
fn snapshots_match_the_frozen_hash_manifest() {
    let manifest = std::fs::read_to_string(fixtures().join("snapshots.txt")).unwrap();
    let recorded: BTreeSet<String> = manifest
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect();
    let mut actual = BTreeSet::new();
    for module in minicode_host::module_schemas() {
        for version in 0..=module.migrations.len() {
            let snapshot = fixtures().join(module.id).join(format!("v{version}.sql"));
            let bytes = std::fs::read(&snapshot)
                .unwrap_or_else(|e| panic!("missing snapshot {}: {e}", snapshot.display()));
            actual.insert(format!(
                "{} {version} {}",
                module.id,
                hex::encode(Sha256::digest(&bytes))
            ));
        }
    }
    if let Some(line) = actual.difference(&recorded).next() {
        let mut parts = line.split(' ');
        let (module, version) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        panic!(
            "{module}/v{version}.sql differs from snapshots.txt or has no line there: update \
             the module's v0 line with the snapshot (D345, docs/migrations.md)"
        );
    }
    if let Some(line) = recorded.difference(&actual).next() {
        panic!("snapshots.txt line {line:?} has no matching snapshot file");
    }
}

#[test]
fn declared_steps_match_the_frozen_checksum_manifest() {
    let manifest = std::fs::read_to_string(fixtures().join("migrations.txt")).unwrap();
    let mut recorded: Vec<_> = manifest
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .collect();
    let mut expected = Vec::new();
    for module in minicode_host::module_schemas() {
        for step in module.migrations {
            expected.push(format!(
                "{} {} {} {}",
                module.id,
                step.version,
                step.name,
                hash(source(&step.step))
            ));
        }
    }
    recorded.sort();
    expected.sort();
    assert_eq!(
        recorded, expected,
        "released migrations must remain frozen; append new steps and checksums"
    );
}

#[derive(Clone)]
struct Timings(Arc<Mutex<Vec<u64>>>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Timings {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        #[derive(Default)]
        struct Fields {
            comparison: bool,
            ns: Option<u64>,
        }
        impl tracing::field::Visit for Fields {
            fn record_u64(&mut self, field: &tracing::field::Field, value: u64) {
                if field.name() == "elapsed_ns" {
                    self.ns = Some(value);
                }
            }
            fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
                if field.name() == "event" && value == "store.schema_compare" {
                    self.comparison = true;
                }
            }
            fn record_debug(
                &mut self,
                _field: &tracing::field::Field,
                _value: &dyn std::fmt::Debug,
            ) {
            }
        }
        let mut fields = Fields::default();
        event.record(&mut fields);
        if fields.comparison
            && let Some(ns) = fields.ns
        {
            self.0.lock().unwrap().push(ns);
        }
    }
}

#[tokio::test]
async fn measure_open_time_schema_comparison_over_real_modules() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("host.db");
    let modules = minicode_host::module_schemas();
    Store::open(&path, &modules).unwrap().close().await.unwrap();
    let timings = Timings(Arc::default());
    let subscriber = tracing_subscriber::registry().with(timings.clone());
    let dispatch = tracing::Dispatch::new(subscriber);
    for _ in 0..20 {
        let store =
            tracing::dispatcher::with_default(&dispatch, || Store::open(&path, &modules)).unwrap();
        store.close().await.unwrap();
    }
    let mut samples = timings.0.lock().unwrap();
    assert_eq!(samples.len(), 20);
    samples.sort();
    let median = (samples[9] + samples[10]) / 2;
    eprintln!(
        "schema comparison: {} modules, median of 20 opens = {median} ns ({:.3} ms), test build",
        modules.len(),
        median as f64 / 1_000_000.0
    );
}

#[test]
fn storage_refusals_exit_78_and_are_reported_by_status() {
    use crate::daemon::{assert_exit, json_line, read_json, stderr};
    use crate::support::daemon::{Daemon, DaemonOptions};
    for (sql, reason) in [
        (
            "INSERT INTO _migrations VALUES ('backend',2,'future','hash')",
            "schema_newer",
        ),
        (
            "UPDATE _migrations SET sha256='edited' WHERE module='backend'",
            "migration_changed",
        ),
        ("DROP TABLE _migrations", "schema_changed"),
        (
            "ALTER TABLE settings ADD COLUMN unexpected TEXT",
            "schema_drift",
        ),
        (
            "DELETE FROM _migrations WHERE module='notifications'",
            "migration_failed",
        ),
        (
            "DELETE FROM _migrations WHERE module='notifications'",
            "backup_failed",
        ),
    ] {
        let mut daemon = Daemon::start(DaemonOptions::default());
        daemon.stop();
        let path = daemon.data("db/host.db");
        Connection::open(&path).unwrap().execute_batch(sql).unwrap();
        if reason == "backup_failed" {
            std::fs::write(daemon.data("db/backups"), b"blocks backup directory").unwrap();
        }
        let before = std::fs::read(&path).unwrap();
        let refusal = daemon.cli(&["serve"]);
        assert_exit(&refusal, 78);
        let fault = read_json(&daemon.data("server/fault.json"));
        assert_eq!(fault["reason"], reason);
        assert!(stderr(&refusal).contains(fault["message"].as_str().unwrap()));
        let started = std::time::Instant::now();
        let status = daemon.cli(&["status"]);
        assert!(
            status.status.success() && !status.stdout.is_empty(),
            "status for {reason} did not return successful JSON output after {:?}: {status:?}",
            started.elapsed()
        );
        assert_eq!(json_line(&status)["fault"]["reason"], reason);
        assert_eq!(
            std::fs::read(&path).unwrap(),
            before,
            "{reason} changed the database"
        );
    }
}
