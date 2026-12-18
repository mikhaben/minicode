use std::process::{Child, Output, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

use super::super::{assert_exit, json_line, read_json};
use crate::support::daemon::{wait_exit, wait_for_file_within};
use crate::support::service::{Build, ServiceFixture};

const HELD_FOR: Duration = Duration::from_secs(12);

const INSTALL_WAIT: Duration = Duration::from_secs(80);

fn boot_at(fixture: &ServiceFixture, at: i64) {
    let path = fixture.daemon().data("server/boot.json");
    let mut record = read_json(&path);
    record["at"] = json!(at);
    std::fs::write(path, record.to_string()).unwrap();
}

fn install_held_at(fixture: &ServiceFixture, build: &Build, point: &str) -> Output {
    let mut install = fixture
        .install_command(build, &[], &[("MINICODE_TEST_PAUSE", point)])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let pause = fixture.daemon().sandbox().root().join("pause");
    wait_for_file_within(&pause.join(format!("{point}.reached")), INSTALL_WAIT);
    std::thread::sleep(HELD_FOR);
    std::fs::write(pause.join(format!("{point}.release")), b"").unwrap();
    assert!(
        wait_exit(&mut install, INSTALL_WAIT).is_some(),
        "the install did not finish"
    );
    install.wait_with_output().unwrap()
}

#[tokio::test]
async fn a_slow_first_boot_is_not_rolled_back() {
    let fixture = ServiceFixture::new();
    let (a, b) = (fixture.payload("a"), fixture.payload("b"));
    assert_exit(&fixture.install(&a, &[]), 0);

    let output = install_held_at(&fixture, &b, "serve.before_store_open");
    assert_exit(&output, 0);
    let last = read_json(&fixture.daemon().data("server/last-install.json"));
    assert_eq!(last["outcome"], "installed", "{last}");
    assert_eq!(fixture.answering().await, b.id);
}

#[tokio::test]
async fn a_slow_module_start_is_not_rolled_back() {
    let fixture = ServiceFixture::new();
    let (a, b) = (fixture.payload("a"), fixture.payload("b"));
    assert_exit(&fixture.install(&a, &[]), 0);

    let output = install_held_at(&fixture, &b, "serve.before_bind");
    assert_exit(&output, 0);
    let last = read_json(&fixture.daemon().data("server/last-install.json"));
    assert_eq!(last["outcome"], "installed", "{last}");
    assert_eq!(fixture.answering().await, b.id);
}

fn reached(fixture: &ServiceFixture, point: &str) {
    let pause = fixture.daemon().sandbox().root().join("pause");
    wait_for_file_within(&pause.join(format!("{point}.reached")), INSTALL_WAIT);
}

fn serve_held_at(fixture: &ServiceFixture, point: &str) -> Child {
    let daemon = fixture
        .launcher(&["serve"], &[("MINICODE_TEST_PAUSE", point)])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    reached(fixture, point);
    daemon
}

#[track_caller]
fn starting(fixture: &ServiceFixture) -> Value {
    let status = json_line(&fixture.status());
    assert_eq!(status["state"], "starting", "{status}");
    status
}

fn end(mut daemon: Child) {
    daemon.kill().unwrap();
    daemon.wait().unwrap();
}

#[tokio::test]
async fn a_boot_phase_held_past_the_limit_the_backend_waits_for_it_reads_overdue() {
    let fixture = ServiceFixture::new();
    let a = fixture.payload("a");
    assert_exit(&fixture.install(&a, &[]), 0);
    fixture.stop();

    let store = serve_held_at(&fixture, "serve.before_store_open");
    boot_at(&fixture, i64::MAX);
    let fresh = starting(&fixture);
    assert_eq!(
        (&fresh["phase"], &fresh["overdue"]),
        (&json!("opening_store"), &json!(false)),
        "a store open inside its limit is not overdue: {fresh}"
    );
    boot_at(&fixture, i64::MIN);
    let late = starting(&fixture);
    assert_eq!(
        late["overdue"], true,
        "a store open the daemon began over 120 s ago is overdue: {late}"
    );
    end(store);

    let modules = serve_held_at(&fixture, "serve.before_bind");
    boot_at(&fixture, i64::MAX);
    let fresh = starting(&fixture);
    assert_eq!(
        (&fresh["phase"], &fresh["overdue"]),
        (&json!("starting_modules"), &json!(false)),
        "modules inside their limit are not overdue: {fresh}"
    );
    boot_at(&fixture, i64::MIN);
    let late = starting(&fixture);
    assert_eq!(
        late["overdue"], true,
        "modules starting for over 120 s are overdue: {late}"
    );
    end(modules);
}

#[tokio::test]
async fn a_restart_replaces_a_service_daemon_held_in_its_boot() {
    let fixture = ServiceFixture::new();
    let a = fixture.payload("a");
    assert_exit(&fixture.install(&a, &[]), 0);
    fixture.stop();
    let point = "serve.before_store_open";
    let mut start = fixture
        .launcher(&["service", "start"], &[("MINICODE_TEST_PAUSE", point)])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    reached(&fixture, point);
    start.kill().unwrap();
    start.wait().unwrap();
    let held = starting(&fixture);

    let restarted = fixture.service(&["restart"]);
    assert_exit(&restarted, 0);
    let running = json_line(&restarted);
    assert_eq!(running["state"], "running", "{running}");
    assert_ne!(
        running["pid"], held["pid"],
        "the daemon held in its boot was replaced: {running}"
    );
    assert_eq!(fixture.answering().await, a.id);
}
