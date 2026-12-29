use std::path::PathBuf;

use super::*;
use minicode_platform::store::ModuleSchema;

const SCHEMA: &str = include_str!("../schema.sql");

fn base_schema() -> ModuleSchema {
    ModuleSchema {
        id: "base",
        schema: "CREATE TABLE base_items (id TEXT PRIMARY KEY) STRICT;",
        migrations: &[],
    }
}

fn jobs_schema() -> ModuleSchema {
    ModuleSchema {
        id: "jobs",
        schema: SCHEMA,
        migrations: &[],
    }
}

fn test_store() -> (tempfile::TempDir, JobStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("host.db"), &[jobs_schema()]).unwrap();
    (dir, JobStore::new(store))
}

fn new_local(id: &str, now: i64, fingerprint: &str) -> NewJob {
    NewJob {
        id: id.to_owned(),
        role: JobRole::Local,
        app: AppId::MINICODE,
        machine_id: None,
        machine_name: None,
        origin_env: None,
        session_id: None,
        project_id: None,
        cwd: "/tmp/work".to_owned(),
        rel_dir: None,
        title: "cargo test".to_owned(),
        command: None,
        transfer_manifest: None,
        locks: vec![],
        timeout_ms: None,
        max_wait_ms: None,
        commit_sha: None,
        base_commit: None,
        initial_state: JobState::Queued { queued_at: now },
        owner: Some(ProcessRef {
            pid: 42,
            started_at: "t0".to_owned(),
        }),
        detached: false,
        acknowledged: true,
        delivered: true,
        request_fingerprint: fingerprint.to_owned(),
        created_at: now,
    }
}

#[tokio::test]
async fn idempotent_insert_matches_same_fingerprint_and_refuses_different_content() {
    let (_dir, store) = test_store();
    let inserted = store
        .insert_or_match(new_local("job-1", 100, "fp-a"))
        .await
        .unwrap();
    assert!(matches!(inserted, InsertOutcome::Inserted(_)));
    let repeated = store
        .insert_or_match(new_local("job-1", 101, "fp-a"))
        .await
        .unwrap();
    assert!(matches!(repeated, InsertOutcome::Existing(_)));
    let conflict = store
        .insert_or_match(new_local("job-1", 102, "fp-b"))
        .await
        .unwrap_err();
    assert_eq!(conflict.code, ErrorCode::Conflict);
    assert_eq!(conflict.reason.as_deref(), Some("job_id_conflict"));
}

#[tokio::test]
async fn retention_keeps_200_ended_per_machine_plus_active_and_unacknowledged() {
    let (_dir, store) = test_store();
    for index in 0..205_u64 {
        let id = format!("ended-{index}");
        store
            .insert_or_match(new_local(&id, index as i64, &id))
            .await
            .unwrap();
        let (_, _, _pruned) = store
            .mark_ended(&id, JobOutcome::Exited { code: 0 }, (index + 1) as i64)
            .await
            .unwrap();
    }
    let mut unack = new_local("unack", 1, "unack");
    unack.acknowledged = false;
    store.insert_or_match(unack).await.unwrap();
    store
        .mark_ended("unack", JobOutcome::Exited { code: 0 }, 2)
        .await
        .unwrap();
    store
        .insert_or_match(new_local("active", 300, "active"))
        .await
        .unwrap();
    let all = store.list_all().await.unwrap();
    assert!(all.iter().any(|job| job.id == "unack"));
    assert!(all.iter().any(|job| job.id == "active"));
    assert!(all.iter().any(|job| job.id == "ended-204"));
    assert!(!all.iter().any(|job| job.id == "ended-0"));
    assert_eq!(
        all.iter()
            .filter(|job| job.id.starts_with("ended-"))
            .count(),
        ENDED_RETENTION_PER_MACHINE
    );
}

#[tokio::test]
async fn store_adds_jobs_module_with_automatic_backup_and_backup_restores_older_schema() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("host.db");
    let old = Store::open(&db, &[base_schema()]).unwrap();
    old.write(|tx| {
        tx.execute("INSERT INTO base_items (id) VALUES ('kept')", [])?;
        Ok(())
    })
    .await
    .unwrap();
    old.close().await.unwrap();

    let upgraded = Store::open(&db, &[base_schema(), jobs_schema()]).unwrap();
    let jobs = JobStore::new(upgraded.clone());
    jobs.insert_or_match(new_local("job-after-upgrade", 10, "fp"))
        .await
        .unwrap();
    upgraded.close().await.unwrap();

    let reopened = Store::open(&db, &[base_schema(), jobs_schema()]).unwrap();
    assert!(
        JobStore::new(reopened.clone())
            .get("job-after-upgrade")
            .await
            .unwrap()
            .is_some()
    );
    reopened.close().await.unwrap();

    let Err(refused) = Store::open(&db, &[base_schema()]) else {
        panic!("expected schema mismatch refusal");
    };
    assert!(
        matches!(
            refused,
            StoreError::SchemaNewer { ref module, .. } if module == "jobs"
        ),
        "{refused:?}"
    );

    let backups_dir = dir.path().join("backups");
    let backup = std::fs::read_dir(&backups_dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with("-before-migration.db"))
        })
        .expect("automatic backup created");
    for suffix in ["", "-wal", "-shm"] {
        let path = PathBuf::from(format!("{}{suffix}", db.display()));
        let _ = std::fs::remove_file(path);
    }
    std::fs::copy(&backup, &db).unwrap();
    let restored = Store::open(&db, &[base_schema()]).unwrap();
    let kept: String = restored
        .read(|conn| {
            Ok(
                conn.query_row("SELECT id FROM base_items WHERE id = 'kept'", [], |row| {
                    row.get(0)
                })?,
            )
        })
        .await
        .unwrap();
    assert_eq!(kept, "kept");
    restored.close().await.unwrap();
}
