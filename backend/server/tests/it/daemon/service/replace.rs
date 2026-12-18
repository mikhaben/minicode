use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;

use super::super::{assert_exit, json_line, read_json};
use super::{assert_untouched, message, wire_error};
use crate::support::catalogs::StartupCatalogs;
use crate::support::daemon::{DaemonOptions, wait_exit, wait_for_file_within};
use crate::support::service::{Build, ServiceFixture};

const OTHER_GENERATION: &str = "MINICODE_TEST_OTHER_GENERATION_BUILD";

const INSTALL_WAIT: Duration = Duration::from_secs(80);

fn last_install(fixture: &ServiceFixture) -> Value {
    read_json(&fixture.daemon().data("server/last-install.json"))
}

fn catalog_env(catalogs: &StartupCatalogs) -> Vec<(String, String)> {
    catalogs.options(DaemonOptions::default()).env
}

fn install_held_by_catalogs(fixture: &ServiceFixture, build: &Build) -> StartupCatalogs {
    let catalogs = StartupCatalogs::new_in(fixture.daemon().sandbox().root());
    let env = catalog_env(&catalogs);
    let env: Vec<(&str, &str)> = env
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    assert_exit(&fixture.install(build, &env), 0);
    catalogs
}

#[tokio::test]
async fn an_install_during_boot_waits_for_the_booting_daemon() {
    let fixture = ServiceFixture::new();
    let (a, b) = (fixture.payload("a"), fixture.payload("b"));
    assert_exit(&fixture.install(&a, &[]), 0);
    fixture.stop();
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
    wait_for_file_within(&pause.join("serve.before_store_open.reached"), INSTALL_WAIT);
    let before = fixture.calls().len();

    let mut install = fixture
        .install_command(&b, &["--interrupt-work"], &[])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    std::thread::sleep(Duration::from_secs(3));
    assert!(
        install.try_wait().unwrap().is_none(),
        "the install ended while the daemon was still booting"
    );
    assert_untouched(&fixture.calls()[before..]);
    assert!(booting.try_wait().unwrap().is_none());

    std::fs::write(pause.join("serve.before_store_open.release"), b"").unwrap();
    let status = wait_exit(&mut install, INSTALL_WAIT).expect("the install finished");
    let mut refusal = String::new();
    std::io::Read::read_to_string(&mut install.stderr.take().unwrap(), &mut refusal).unwrap();
    assert!(status.success(), "{status}: {refusal}");
    assert!(wait_exit(&mut booting, INSTALL_WAIT).is_some());
    assert_eq!(fixture.answering().await, b.id);
    assert_eq!(last_install(&fixture)["outcome"], "installed");
}

#[tokio::test]
async fn a_refusal_that_changed_nothing_is_not_recorded() {
    let fixture = ServiceFixture::new();
    let (a, b, c) = (
        fixture.payload("a"),
        fixture.payload("b"),
        fixture.payload("c"),
    );
    assert_exit(&fixture.install(&b, &[]), 0);
    let recorded = std::fs::read(fixture.daemon().data("server/last-install.json")).unwrap();
    assert_eq!(last_install(&fixture)["buildId"], b.id.as_str());

    let older = fixture.install(&a, &[]);
    assert_exit(&older, 78);
    assert_eq!(wire_error(&older)["reason"], "older_build");
    assert_exit(&fixture.service(&["stop"]), 0);
    let before = fixture.calls().len();
    let stopped = fixture.install(&c, &[]);
    assert_exit(&stopped, 1);
    assert_eq!(wire_error(&stopped)["reason"], "stopped");
    assert_untouched(&fixture.calls()[before..]);
    assert_eq!(
        std::fs::read(fixture.daemon().data("server/last-install.json")).unwrap(),
        recorded
    );

    assert_exit(&fixture.install_with(&c, &["--clear-stop"], &[]), 0);
    assert_eq!(fixture.answering().await, c.id);
    assert!(!fixture.daemon().data("server/stop-request").exists());
}

#[tokio::test]
async fn a_build_that_does_not_boot_is_recorded_rolled_back() {
    let fixture = ServiceFixture::new();
    let (a, b) = (fixture.payload("a"), fixture.payload("b"));
    assert_exit(&fixture.install(&a, &[]), 0);

    let output = fixture.install(&b, &[("MINICODE_TEST_FAIL_SERVE_BUILD", &b.id)]);
    assert_exit(&output, 1);
    let status = json_line(&fixture.status());
    let last = &status["lastInstall"];
    assert_eq!(last["buildId"], b.id.as_str(), "{status}");
    assert_eq!(last["outcome"], "rolled_back", "{status}");
    assert_eq!(last["reason"], "service_not_started", "{status}");
    assert!(
        last["message"]
            .as_str()
            .is_some_and(|text| text.contains("fault test_failure")),
        "{status}"
    );
    assert_eq!(fixture.answering().await, a.id);
}

#[tokio::test]
async fn an_idle_daemon_of_another_generation_is_replaced() {
    let fixture = ServiceFixture::new();
    let (a, b) = (fixture.payload("a"), fixture.payload("b"));
    assert_exit(&fixture.install(&a, &[]), 0);
    let before = fixture.calls().len();

    let refused = fixture.install(&b, &[(OTHER_GENERATION, &a.id)]);
    assert_exit(&refused, 1);
    assert_eq!(wire_error(&refused)["reason"], "protocol_mismatch");
    assert_untouched(&fixture.calls()[before..]);
    assert_eq!(fixture.answering().await, a.id);

    let replaced = fixture.install_with(
        &b,
        &["--replace-other-generation"],
        &[(OTHER_GENERATION, &a.id)],
    );
    assert_exit(&replaced, 0);
    assert_eq!(fixture.answering().await, b.id);
    assert_eq!(last_install(&fixture)["outcome"], "installed");
}

#[tokio::test]
async fn a_busy_daemon_of_another_generation_is_kept_without_the_interrupt_flag() {
    let fixture = ServiceFixture::new();
    let (a, b) = (fixture.payload("a"), fixture.payload("b"));
    let catalogs = install_held_by_catalogs(&fixture, &a);
    catalogs.started().await;
    let recorded = std::fs::read(fixture.daemon().data("server/last-install.json")).unwrap();
    let before = fixture.calls().len();

    let busy = fixture.install_with(
        &b,
        &["--replace-other-generation"],
        &[(OTHER_GENERATION, &a.id)],
    );
    assert_exit(&busy, 1);
    assert_eq!(
        wire_error(&busy)["reason"],
        "running_work",
        "{}",
        message(&busy)
    );
    assert_untouched(&fixture.calls()[before..]);
    assert_eq!(fixture.answering().await, a.id);
    assert_eq!(
        std::fs::read(fixture.daemon().data("server/last-install.json")).unwrap(),
        recorded
    );

    let interrupted = fixture.install_with(
        &b,
        &["--replace-other-generation", "--interrupt-work"],
        &[(OTHER_GENERATION, &a.id)],
    );
    assert_exit(&interrupted, 0);
    assert_eq!(fixture.answering().await, b.id);
}

#[tokio::test]
async fn a_busy_daemon_of_this_generation_is_replaced_with_the_interrupt_flag() {
    let fixture = ServiceFixture::new();
    let (a, b) = (fixture.payload("a"), fixture.payload("b"));
    let catalogs = install_held_by_catalogs(&fixture, &a);
    catalogs.started().await;

    let busy = fixture.install(&b, &[]);
    assert_exit(&busy, 1);
    assert_eq!(wire_error(&busy)["reason"], "running_work");
    assert_eq!(fixture.answering().await, a.id);

    assert_exit(&fixture.install_with(&b, &["--interrupt-work"], &[]), 0);
    assert_eq!(fixture.answering().await, b.id);
}

#[tokio::test]
async fn a_rollback_to_another_generation_is_recorded_rolled_back() {
    let fixture = ServiceFixture::new();
    let (a, b) = (fixture.payload("a"), fixture.payload("b"));
    assert_exit(&fixture.install(&a, &[]), 0);

    let output = fixture.install_with(
        &b,
        &["--replace-other-generation"],
        &[
            (OTHER_GENERATION, &a.id),
            ("MINICODE_TEST_FAIL_SERVE_BUILD", &b.id),
        ],
    );
    assert_exit(&output, 1);
    assert!(
        message(&output).contains(&format!("the previous build {} is serving again", a.id)),
        "{}",
        message(&output)
    );
    let last = last_install(&fixture);
    assert_eq!(last["buildId"], b.id.as_str(), "{last}");
    assert_eq!(last["outcome"], "rolled_back", "{last}");
    assert_eq!(fixture.answering().await, a.id);
}

const SERVED_WITHIN: Duration = Duration::from_secs(30);

fn install_killed_before_the_new_build_answers(
    fixture: &ServiceFixture,
    build: &Build,
    env: &[(&str, &str)],
) {
    let point = "serve.lock_taken";
    let mut env = env.to_vec();
    env.push(("MINICODE_TEST_PAUSE", point));
    let mut install = fixture
        .install_command(build, &[], &env)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pause = fixture.daemon().sandbox().root().join("pause");
    wait_for_file_within(&pause.join(format!("{point}.reached")), INSTALL_WAIT);
    install.kill().unwrap();
    install.wait().unwrap();
    std::fs::write(pause.join(format!("{point}.release")), b"").unwrap();
}

fn last_good_build(fixture: &ServiceFixture) -> Value {
    json_line(&fixture.status())["lastGoodBuildId"].clone()
}

#[tokio::test]
async fn a_build_serving_after_its_installer_was_killed_becomes_the_last_good_one() {
    let fixture = ServiceFixture::new();
    let (a, b) = (fixture.payload("a"), fixture.payload("b"));
    assert_exit(&fixture.install(&a, &[]), 0);

    install_killed_before_the_new_build_answers(&fixture, &b, &[]);
    let deadline = std::time::Instant::now() + SERVED_WITHIN;
    while last_good_build(&fixture) != b.id.as_str() {
        assert!(
            std::time::Instant::now() < deadline,
            "build {} serves, but the rollback target is still {}",
            b.id,
            last_good_build(&fixture)
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(fixture.answering().await, b.id);
}

#[tokio::test]
async fn a_build_that_never_serves_after_its_installer_was_killed_is_never_the_last_good_one() {
    let fixture = ServiceFixture::new();
    let (a, b) = (fixture.payload("a"), fixture.payload("b"));
    assert_exit(&fixture.install(&a, &[]), 0);

    install_killed_before_the_new_build_answers(
        &fixture,
        &b,
        &[("MINICODE_TEST_FAIL_SERVE_BUILD", &b.id)],
    );
    wait_for_file_within(&fixture.daemon().data("server/fault.json"), SERVED_WITHIN);
    let status = json_line(&fixture.status());
    assert_eq!(status["fault"]["build"], b.id.as_str(), "{status}");
    assert_eq!(
        status["lastGoodBuildId"],
        a.id.as_str(),
        "a build that failed to serve names the rollback target: {status}"
    );
}

#[tokio::test]
async fn a_build_serving_from_outside_the_installed_runtime_never_becomes_the_last_good_one() {
    let fixture = ServiceFixture::new();
    let (a, b) = (fixture.payload("a"), fixture.payload("b"));
    assert_exit(&fixture.install(&a, &[]), 0);
    let a_runtime = fixture.runtime_good().unwrap();
    assert_exit(&fixture.install(&b, &[]), 0);
    fixture.stop();
    std::fs::write(
        fixture.daemon().data("runtime-good"),
        a_runtime.to_str().unwrap(),
    )
    .unwrap();

    let mut outside = fixture
        .payload_command(&b, &["serve"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + SERVED_WITHIN;
    while fixture
        .daemon()
        .endpoint_record()
        .is_none_or(|record| record.build != b.id)
    {
        assert!(
            std::time::Instant::now() < deadline,
            "build {} never served",
            b.id
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(fixture.answering().await, b.id);
    assert_eq!(
        last_good_build(&fixture),
        a.id.as_str(),
        "the installed build run from its payload folder, outside current/, is not the rollback target"
    );
    outside.kill().unwrap();
    outside.wait().unwrap();
}
