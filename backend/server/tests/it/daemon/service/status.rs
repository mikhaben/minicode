use std::collections::BTreeSet;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use minicode_platform::fs::FileLock;
use serde_json::{Value, json};

use super::super::{assert_exit, json_line, read_json, stderr, stdout};
use super::{current_build, target_name, wire_error};
use crate::support::daemon::{wait_exit, wait_for_file_within};
use crate::support::service::ServiceFixture;

const HELD_BOOT: Duration = Duration::from_secs(60);

#[track_caller]
fn status(fixture: &ServiceFixture) -> Value {
    let output = fixture.status();
    assert_exit(&output, 0);
    json_line(&output)
}

#[track_caller]
fn assert_fixture_keys(status: &Value, state: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("tests/fixtures/service-status/{state}.json"));
    let fixture = read_json(&path);
    let keys = |value: &Value| {
        value
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<BTreeSet<_>>()
    };
    assert_eq!(status["state"], fixture["state"], "{status}");
    assert_eq!(keys(status), keys(&fixture), "{status}");
}

fn lock_held(fixture: &ServiceFixture) -> bool {
    FileLock::is_held(&fixture.daemon().data("server/lock")).unwrap()
}

#[tokio::test]
async fn every_status_state_has_the_fixture_s_keys() {
    let fixture = ServiceFixture::new();
    let a = fixture.payload("a");
    assert_fixture_keys(&status(&fixture), "not_installed");

    assert_exit(&fixture.install(&a, &[]), 0);
    let running = fixture.status();
    assert_exit(&running, 0);
    assert!(
        stdout(&running).contains(&format!("\"runningBuild\":{{\"buildId\":\"{}\"", a.id)),
        "{}",
        stdout(&running)
    );
    assert_fixture_keys(&json_line(&running), "running");
    let endpoint = std::fs::read(fixture.daemon().data("server/endpoint.json")).unwrap();

    fixture.stop();
    std::fs::write(fixture.daemon().data("server/endpoint.json"), &endpoint).unwrap();
    std::fs::write(
        fixture.daemon().data("server/boot.json"),
        json!({ "pid": std::process::id(), "phase": "starting_modules", "at": 0 }).to_string(),
    )
    .unwrap();
    let stale = status(&fixture);
    assert_eq!(stale["state"], "stopped", "{stale}");
    std::fs::remove_file(fixture.daemon().data("server/endpoint.json")).unwrap();
    std::fs::remove_file(fixture.daemon().data("server/boot.json")).unwrap();

    let mut booting = fixture
        .launcher(
            &["serve"],
            &[("MINICODE_TEST_PAUSE", "serve.before_store_open")],
        )
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pause = fixture.daemon().sandbox().root().join("pause");
    wait_for_file_within(&pause.join("serve.before_store_open.reached"), HELD_BOOT);
    let starting = status(&fixture);
    assert_eq!(starting["phase"], "opening_store", "{starting}");
    assert_eq!(starting["pid"], booting.id(), "{starting}");
    assert_fixture_keys(&starting, "starting");
    std::fs::write(pause.join("serve.before_store_open.release"), b"").unwrap();
    let deadline = std::time::Instant::now() + HELD_BOOT;
    while fixture
        .daemon()
        .endpoint_record()
        .is_none_or(|record| record.pid != booting.id())
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the released boot never served"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(fixture.answering().await, a.id);

    let stopped = fixture.service(&["stop"]);
    assert_exit(&stopped, 0);
    assert!(wait_exit(&mut booting, HELD_BOOT).is_some());
    assert_fixture_keys(&json_line(&stopped), "stopped");
    assert_fixture_keys(&status(&fixture), "stopped");

    assert_exit(&fixture.service(&["start", "--clear-stop"]), 0);
    assert_eq!(fixture.answering().await, a.id);
    fixture.stop();
    let failing = fixture
        .launcher(&["serve"], &[("MINICODE_TEST_FAIL_SERVE_BUILD", &a.id)])
        .output()
        .unwrap();
    assert_exit(&failing, 78);
    let failed = status(&fixture);
    assert_eq!(failed["fault"]["reason"], "test_failure", "{failed}");
    assert_fixture_keys(&failed, "failed");
}

#[tokio::test]
async fn a_stop_holds_until_a_start_clears_it() {
    let fixture = ServiceFixture::new();
    let a = fixture.payload("a");
    assert_exit(&fixture.install(&a, &[]), 0);

    let stopped = fixture.service(&["stop"]);
    assert_exit(&stopped, 0);
    let stopped = json_line(&stopped);
    assert_eq!(
        (&stopped["state"], &stopped["stopRequested"]),
        (&json!("stopped"), &json!(true)),
        "{stopped}"
    );
    assert!(!lock_held(&fixture));

    let unit = fixture.launcher(&["serve"], &[]).output().unwrap();
    assert_exit(&unit, 0);
    assert_eq!(stderr(&unit).lines().count(), 1, "{}", stderr(&unit));
    assert!(stderr(&unit).contains("stop-request"), "{}", stderr(&unit));
    assert!(!lock_held(&fixture));
    assert_eq!(status(&fixture)["state"], "stopped");

    let refused = fixture.service(&["start"]);
    assert_exit(&refused, 1);
    assert_eq!(wire_error(&refused)["reason"], "stopped");
    assert!(!lock_held(&fixture));

    let started = fixture.service(&["start", "--clear-stop"]);
    assert_exit(&started, 0);
    let started = json_line(&started);
    assert_eq!(
        (&started["state"], &started["stopRequested"]),
        (&json!("running"), &json!(false)),
        "{started}"
    );
    assert_eq!(fixture.answering().await, a.id);
}

#[tokio::test]
async fn a_start_after_stop_rewrites_a_lost_unit_file() {
    let fixture = ServiceFixture::new();
    let a = fixture.payload("a");
    assert_exit(&fixture.install(&a, &[]), 0);
    assert_exit(&fixture.service(&["stop"]), 0);
    std::fs::remove_file(fixture.unit_file()).unwrap();
    let before = fixture.calls().len();

    let started = fixture.service(&["start", "--clear-stop"]);
    assert_exit(&started, 0);
    assert_eq!(json_line(&started)["state"], "running");
    assert!(fixture.unit_file().exists());
    assert_eq!(fixture.answering().await, a.id);
    if std::env::consts::OS == "macos" {
        let calls = &fixture.calls()[before..];
        let bootstrap = calls
            .iter()
            .position(|call| call[1] == "bootstrap")
            .expect("the label was bootstrapped");
        assert_eq!(calls[bootstrap - 1][1], "enable", "{calls:?}");
    }
}

#[tokio::test]
async fn a_status_read_reports_damage_instead_of_failing() {
    let fixture = ServiceFixture::new();
    let a = fixture.payload("a");
    assert_exit(&fixture.install(&a, &[]), 0);
    let runtime = fixture.runtime_good().unwrap();
    assert!(
        runtime
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(&format!("{}-{}-", a.id, target_name()))
    );
    std::fs::remove_dir_all(&runtime).unwrap();

    let serving = status(&fixture);
    assert_eq!(serving["state"], "running", "{serving}");
    assert!(serving["damage"].as_str().is_some(), "{serving}");
    assert_eq!(current_build(&fixture), a.id);

    fixture.stop();
    let down = status(&fixture);
    assert_eq!(down["state"], "not_installed", "{down}");
    assert!(down["damage"].as_str().is_some(), "{down}");
    assert_eq!(down["installed"], false, "{down}");
}

#[tokio::test]
async fn the_candidate_is_ordered_against_the_installed_build() {
    let fixture = ServiceFixture::new();
    let (a, b, c) = (
        fixture.payload("a"),
        fixture.payload("b"),
        fixture.payload("c"),
    );
    let rebuilt = fixture.payload_of_commit("b-rebuilt", "b");
    let unstamped = fixture.payload_unstamped("u");
    assert_exit(&fixture.install(&b, &[]), 0);
    assert_ne!(rebuilt.id, b.id);

    for (build, order) in [
        (&b, "same"),
        (&rebuilt, "same"),
        (&a, "older"),
        (&c, "newer"),
        (&unstamped, "unordered"),
    ] {
        let output = fixture.service(&["status", "--candidate", build.root.to_str().unwrap()]);
        assert_exit(&output, 0);
        let candidate = &json_line(&output)["candidate"];
        assert_eq!(candidate["order"], order, "{candidate}");
        assert_eq!(candidate["build"]["buildId"], build.id.as_str());
        assert_eq!(candidate["protocolDiffers"], false);
    }
    let missing = fixture.daemon().sandbox().root().join("no-payload");
    let output = fixture.service(&["status", "--candidate", missing.to_str().unwrap()]);
    assert_exit(&output, 0);
    assert!(json_line(&output)["candidateError"].as_str().is_some());
}
