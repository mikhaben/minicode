use std::os::unix::fs::PermissionsExt;
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::super::{assert_exit, json_line, read_json};
use super::{current_build, wire_error};
use crate::support::daemon::{wait_exit, wait_for_file_within};
use crate::support::service::ServiceFixture;

const SERVE_WAIT: Duration = Duration::from_secs(60);

#[tokio::test]
async fn a_same_build_repair_records_the_verified_folder_and_keeps_it_for_rollback() {
    let fixture = ServiceFixture::new();
    let (a, b) = (fixture.payload("a"), fixture.payload("b"));
    assert_exit(&fixture.install(&a, &[]), 0);
    fixture.stop();
    let damaged = fixture.runtime_good().unwrap();
    let target = minicode_platform::payload::native_target().unwrap().name;
    std::fs::remove_file(damaged.join(target).join("minicode-host")).unwrap();
    assert_exit(&fixture.install(&a, &[]), 0);
    let fresh: Vec<_> = std::fs::read_dir(fixture.daemon().data("runtime"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir() && path != &damaged)
        .collect();
    assert_eq!(fresh.len(), 1, "{fresh:?}");
    let repaired = &fresh[0];
    assert_eq!(fixture.runtime_good().as_ref(), Some(repaired));
    assert_exit(&fixture.service(&["restart"]), 0);
    assert_eq!(fixture.runtime_good().as_ref(), Some(repaired));
    let failed = fixture.install(&b, &[("MINICODE_TEST_FAIL_SERVE_BUILD", &b.id)]);
    assert_exit(&failed, 1);
    assert_eq!(last_install(&fixture)["outcome"], "rolled_back");
    assert_eq!(fixture.runtime_good().as_ref(), Some(repaired));
    assert!(repaired.is_dir());
    assert_eq!(fixture.answering().await, a.id);
}

#[track_caller]
fn status_with(fixture: &ServiceFixture, candidate: &std::path::Path) -> Value {
    let output = fixture.service(&["status", "--candidate", candidate.to_str().unwrap()]);
    assert_exit(&output, 0);
    json_line(&output)
}

fn last_install(fixture: &ServiceFixture) -> Value {
    read_json(&fixture.daemon().data("server/last-install.json"))
}

#[tokio::test]
async fn a_serving_build_over_a_damaged_install_is_the_same_build_and_a_reinstall_repairs_it() {
    let fixture = ServiceFixture::new();
    let b = fixture.payload("b");
    assert_exit(&fixture.install(&b, &[]), 0);
    std::fs::remove_dir_all(fixture.runtime_good().unwrap()).unwrap();

    let damaged = status_with(&fixture, &b.root);
    assert_eq!(damaged["state"], "running", "{damaged}");
    assert!(damaged["damage"].as_str().is_some(), "{damaged}");
    assert_eq!(
        damaged["installedBuild"]["buildId"],
        b.id.as_str(),
        "{damaged}"
    );
    assert_eq!(damaged["candidate"]["order"], "same", "{damaged}");

    assert_exit(&fixture.install(&b, &[]), 0);
    let repaired = status_with(&fixture, &b.root);
    assert!(repaired.get("damage").is_none(), "{repaired}");
    assert_eq!(repaired["installed"], true, "{repaired}");
    assert!(fixture.runtime_good().unwrap().is_dir());
    assert_eq!(fixture.answering().await, b.id);
}

#[tokio::test]
async fn an_older_build_cannot_replace_a_damaged_install_while_no_daemon_runs() {
    let fixture = ServiceFixture::new();
    let (a, b) = (fixture.payload("a"), fixture.payload("b"));
    assert_exit(&fixture.install(&b, &[]), 0);
    fixture.stop();
    std::fs::remove_dir_all(fixture.runtime_good().unwrap()).unwrap();

    let older = fixture.install(&a, &[]);
    assert_exit(&older, 78);
    assert_eq!(wire_error(&older)["reason"], "older_build");
    assert_eq!(current_build(&fixture), b.id);
    assert_exit(&fixture.install_with(&b, &["--clear-stop"], &[]), 0);
    assert_eq!(fixture.answering().await, b.id);
}

#[tokio::test]
async fn a_build_the_database_refuses_is_recorded_as_a_failed_install_of_that_build() {
    let fixture = ServiceFixture::new();
    let (a, b) = (fixture.payload("a"), fixture.payload("b"));
    assert_exit(&fixture.install(&a, &[]), 0);
    let db = rusqlite::Connection::open(fixture.daemon().data("db/host.db")).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db.execute_batch("CREATE TABLE drifted (x TEXT);").unwrap();
    drop(db);

    let refused = fixture.install(&b, &[]);
    assert_exit(&refused, 78);
    let error = wire_error(&refused);
    assert_eq!(error["reason"], "update_refused");
    let last = last_install(&fixture);
    assert_eq!(last["buildId"], b.id.as_str(), "{last}");
    assert_eq!(last["outcome"], "failed", "{last}");
    assert_eq!(last["reason"], "update_refused", "{last}");
    assert_eq!(last["message"], error["message"], "{last}");
    assert_eq!(current_build(&fixture), a.id);
    assert_eq!(fixture.answering().await, a.id);
}

#[tokio::test]
async fn a_confirmed_install_that_fails_before_lifting_a_stop_leaves_the_service_stopped() {
    let fixture = ServiceFixture::new();
    let (a, b) = (fixture.payload("a"), fixture.payload("b"));
    assert_exit(&fixture.install(&a, &[]), 0);
    assert_exit(&fixture.service(&["stop"]), 0);
    let recorded = std::fs::read(fixture.daemon().data("server/last-install.json")).unwrap();
    let runtime = fixture.daemon().data("runtime");
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o500)).unwrap();

    let started = Instant::now();
    let failed = fixture.install_with(&b, &["--clear-stop"], &[]);
    let took = started.elapsed();
    std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_ne!(failed.status.code(), Some(0));
    assert!(
        took < Duration::from_secs(30),
        "the failure waited {took:?} for a recovery the held stop blocks"
    );
    assert_ne!(wire_error(&failed)["reason"], "service_not_started");
    let status = json_line(&fixture.status());
    assert_eq!(status["state"], "stopped", "{status}");
    assert_eq!(status["stopRequested"], true, "{status}");
    assert_eq!(
        std::fs::read(fixture.daemon().data("server/last-install.json")).unwrap(),
        recorded
    );
    assert_eq!(current_build(&fixture), a.id);
}

#[tokio::test]
async fn a_stop_requested_while_serve_takes_its_lock_keeps_the_daemon_stopped() {
    let fixture = ServiceFixture::new();
    let a = fixture.payload("a");
    assert_exit(&fixture.install(&a, &[]), 0);
    fixture.stop();
    let mut serve = fixture
        .launcher(&["serve"], &[("MINICODE_TEST_PAUSE", "serve.lock_taken")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pause = fixture.daemon().sandbox().root().join("pause");
    wait_for_file_within(&pause.join("serve.lock_taken.reached"), SERVE_WAIT);
    std::fs::write(fixture.daemon().data("server/stop-request"), b"").unwrap();
    std::fs::write(pause.join("serve.lock_taken.release"), b"").unwrap();

    let exited = wait_exit(&mut serve, SERVE_WAIT).expect("serve exits");
    assert!(exited.success(), "{exited}");
    let status = json_line(&fixture.status());
    assert_eq!(status["state"], "stopped", "{status}");
    assert_eq!(status["stopRequested"], true, "{status}");
}
