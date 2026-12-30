mod boot;
mod environment;
mod repair;
mod replace;
mod status;

use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::process::Output;
use std::time::Duration;

use minicode_host::internals::service::{
    FORWARD_WITHIN, INSTALL_WITHIN, PRE_WITHIN, RECOVER_WITHIN, left_behind, running_work,
};
use minicode_kernel::service_budget as budget;
use minicode_platform::payload::{Os, bundle_executable, native_target};
use serde_json::{Value, json};

use super::{assert_exit, json_line, stderr};
use crate::support::daemon::{Daemon, DaemonOptions};
use crate::support::service::ServiceFixture;

#[track_caller]
fn wire_error(output: &Output) -> Value {
    serde_json::from_str(stderr(output).trim())
        .unwrap_or_else(|error| panic!("not a WireError ({error}): {}", stderr(output)))
}

#[track_caller]
fn message(output: &Output) -> String {
    wire_error(output)["message"].as_str().unwrap().to_owned()
}

#[track_caller]
fn assert_untouched(calls: &[Vec<String>]) {
    let swapped: Vec<_> = calls
        .iter()
        .filter(|call| {
            [
                "bootout",
                "bootstrap",
                "kickstart",
                "stop",
                "enable",
                "start",
            ]
            .iter()
            .any(|verb| call.iter().any(|word| word == verb))
        })
        .collect();
    assert!(swapped.is_empty(), "the service was touched: {swapped:?}");
}

#[tokio::test]
async fn interrupted_activation_publishes_only_after_current_and_repairs_on_retry() {
    interrupted_activation_at("before_current").await;
}

#[tokio::test]
async fn interrupted_activation_after_current_repairs_on_retry() {
    interrupted_activation_at("after_current").await;
}

#[tokio::test]
async fn interrupted_activation_after_launcher_repairs_on_retry() {
    interrupted_activation_at("after_launcher").await;
}

#[tokio::test]
async fn interrupted_activation_during_swap_keeps_current_present() {
    let root = tempfile::tempdir().unwrap();
    let a = root.path().join("a");
    let b = root.path().join("b");
    std::fs::create_dir(&a).unwrap();
    std::fs::create_dir(&b).unwrap();
    match minicode_platform::user_files::exchange(&a, &b) {
        Ok(()) => interrupted_activation_at("during_swap").await,
        Err(error) if error.kind() == std::io::ErrorKind::Unsupported => {}
        Err(error) => panic!("cannot probe exchange: {error}"),
    }
}

async fn interrupted_activation_at(point: &str) {
    use crate::support::daemon::wait_for_file_within;
    const ACTIVATION_WAIT: Duration = Duration::from_secs(60);
    let fixture = ServiceFixture::new();
    let a = fixture.payload("a");
    let b = fixture.payload("b");
    assert_exit(&fixture.install(&a, &[]), 0);
    let point = format!("payload.activate.{point}");
    let log = fixture.daemon().sandbox().root().join("activation.out");
    let output = std::fs::File::create(&log).unwrap();
    let mut child = fixture
        .install_command(&b, &[], &[("MINICODE_TEST_PAUSE", &point)])
        .stdout(output.try_clone().unwrap())
        .stderr(output)
        .spawn()
        .unwrap();
    let reached = std::panic::catch_unwind(|| {
        wait_for_file_within(
            &fixture
                .daemon()
                .sandbox()
                .root()
                .join(format!("pause/{point}.reached")),
            ACTIVATION_WAIT,
        )
    });
    if reached.is_err() {
        let _ = child.kill();
        let status = child.wait().unwrap();
        panic!(
            "activation did not reach {point}: {status}; {}",
            std::fs::read_to_string(&log).unwrap()
        );
    }
    child.kill().unwrap();
    child.wait().unwrap();
    let current = current_build(&fixture);
    assert!(current == a.id || current == b.id, "{current}");
    let status = fixture.status();
    assert_exit(&status, 0);
    let status = json_line(&status);
    assert_eq!(
        status["installedBuild"]["buildId"],
        current.as_str(),
        "{status}"
    );
    assert!(status.get("damage").is_none(), "{status}");
    assert_exit(&fixture.start_from_launcher(), 0);
    assert_eq!(fixture.answering().await, current);
    assert_exit(&fixture.install(&b, &[]), 0);
    assert_eq!(fixture.answering().await, b.id);
    assert_eq!(current_build(&fixture), b.id);
    assert_eq!(
        ServiceFixture::build_of(&fixture.runtime_good().unwrap()),
        b.id
    );
}

#[tokio::test]
async fn install_starts_the_payload_under_the_service_manager() {
    const BEFORE_BIND: &str = "serve.before_bind";
    let mut held = Daemon::new(DaemonOptions {
        env: vec![("MINICODE_TEST_PAUSE".into(), BEFORE_BIND.into())],
    });
    held.launch_held(BEFORE_BIND);
    let fixture = ServiceFixture::new();
    let a = fixture.payload("a");
    let output = fixture.install(
        &a,
        &[
            ("MINICODE_FAKE_SERVICE_PAYLOAD", "1"),
            ("MINICODE_TEST_PAUSE", BEFORE_BIND),
        ],
    );
    if !output.status.success() {
        eprintln!(
            "fake service log: {}",
            std::fs::read_to_string(fixture.daemon().data("logs/service.log")).unwrap_or_default()
        );
    }
    assert_exit(&output, 0);
    let status = json_line(&output);
    assert_eq!(status["runningBuild"]["buildId"], a.id.as_str());
    assert_eq!(status["installed"], true);
    assert_eq!(status["loaded"], true);
    assert_eq!(fixture.answering().await, a.id);
    let state = fixture.daemon().sandbox().root().join("service-state");
    let payload = super::read_json(&state.join("payload.json"));
    assert_eq!(payload["build"], a.id);
    assert_eq!(payload["pid"], status["pid"]);
    assert_eq!(
        payload["program"],
        service_program(&fixture).to_str().unwrap()
    );
    let hellos = std::fs::read_to_string(state.join("payload-hellos.jsonl")).unwrap();
    assert!(
        hellos.lines().any(|line| {
            let hello: Value = serde_json::from_str(line).unwrap();
            hello["client"]["name"] == "minicode-host service install"
        }),
        "install never handshook with its payload: {hellos}"
    );
    assert!(
        !fixture
            .daemon()
            .sandbox()
            .root()
            .join("pause/serve.before_bind.reached")
            .exists()
    );
    assert!(
        held.endpoint_record().is_none(),
        "the real daemon escaped its hold"
    );
    std::fs::write(
        held.sandbox()
            .root()
            .join("pause/serve.before_bind.release"),
        b"",
    )
    .unwrap();
    crate::support::daemon::wait_for_file(&held.data("server/endpoint.json"));
    held.stop();
}

#[tokio::test]
async fn install_never_reads_the_domain_listing() {
    let fixture = ServiceFixture::new();
    let a = fixture.payload("a");
    assert_exit(&fixture.install(&a, &[]), 0);
    let listings: Vec<_> = fixture
        .calls()
        .into_iter()
        .filter(|call| {
            call[0] == "launchctl" && call[1] == "print" && call[2].matches('/').count() == 1
        })
        .collect();
    assert!(listings.is_empty(), "the domain was listed: {listings:?}");
}

#[tokio::test]
async fn install_refuses_a_database_the_build_cannot_open_before_touching_anything() {
    let fixture = ServiceFixture::new();
    let a = fixture.payload("a");
    let b = fixture.payload("b");
    assert_exit(&fixture.install(&a, &[]), 0);
    let db = rusqlite::Connection::open(fixture.daemon().data("db/host.db")).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    db.execute_batch("CREATE TABLE drifted (x TEXT);").unwrap();
    drop(db);

    let before = fixture.calls().len();
    let output = fixture.install(&b, &[]);
    assert_exit(&output, 78);
    let error = wire_error(&output);
    assert_eq!(error["reason"], "update_refused");
    let last = super::read_json(&fixture.daemon().data("server/last-install.json"));
    assert_eq!(last["buildId"], b.id.as_str(), "{last}");
    assert_eq!(last["outcome"], "failed", "{last}");
    assert_eq!(last["reason"], "update_refused", "{last}");
    assert_eq!(last["message"], error["message"], "{last}");
    let refused = message(&output);
    assert!(
        refused.starts_with("schema_drift: this build cannot open "),
        "{refused}"
    );
    assert!(
        refused.contains("drifted")
            && refused.ends_with(
                "; nothing was installed and the running daemon keeps serving. Taking this \
                 build needs a database reset (DEV.md, Data folders)"
            ),
        "{refused}"
    );
    assert_eq!(current_build(&fixture), a.id);
    assert_untouched(&fixture.calls()[before..]);
    assert_eq!(fixture.answering().await, a.id);

    fixture.stop();
    let before = fixture.calls().len();
    let output = fixture.install(&b, &[]);
    assert_exit(&output, 78);
    let error = wire_error(&output);
    assert_eq!(error["reason"], "update_refused");
    let last = super::read_json(&fixture.daemon().data("server/last-install.json"));
    assert_eq!(last["buildId"], b.id.as_str(), "{last}");
    assert_eq!(last["outcome"], "failed", "{last}");
    assert_eq!(last["reason"], "update_refused", "{last}");
    assert_eq!(last["message"], error["message"], "{last}");
    let refused = message(&output);
    assert!(
        refused.starts_with("schema_drift: ")
            && refused.ends_with(
                "; nothing was installed. Taking this build needs a database reset (DEV.md, \
                 Data folders)"
            ),
        "{refused}"
    );
    assert_eq!(current_build(&fixture), a.id);
    assert_untouched(&fixture.calls()[before..]);
}

#[tokio::test]
async fn install_refuses_too_little_free_disk_before_touching_anything() {
    let fixture = ServiceFixture::new();
    let a = fixture.payload("a");
    let b = fixture.payload("b");
    assert_exit(&fixture.install(&a, &[]), 0);

    let before = fixture.calls().len();
    let output = fixture.install(&b, &[("MINICODE_TEST_FREE_DISK_BYTES", "1")]);
    assert_ne!(output.status.code(), Some(0));
    let error = wire_error(&output);
    assert_eq!(
        (&error["code"], &error["reason"]),
        (&json!("limit_exceeded"), &json!("free_disk")),
        "{error}"
    );
    let refused = message(&output);
    let need = refused
        .rsplit_once("free_disk_bytes=1, asked for ")
        .and_then(|(_, need)| need.parse::<u64>().ok());
    assert!(need.is_some_and(|need| need > 1), "{refused}");
    assert_eq!(current_build(&fixture), a.id);
    assert_untouched(&fixture.calls()[before..]);
    assert_eq!(fixture.answering().await, a.id);

    let enough = (1u64 << 50).to_string();
    let output = fixture.install(&b, &[("MINICODE_TEST_FREE_DISK_BYTES", &enough)]);
    assert_exit(&output, 0);
    assert_eq!(fixture.answering().await, b.id);
}

#[test]
fn a_running_work_refusal_names_each_kinds_holders() {
    use minicode_protocol::backend::{RunningWork, WorkHolder};
    let holder = |kind: &str, label: &str| WorkHolder {
        kind: kind.to_owned(),
        label: label.to_owned(),
    };
    let running = RunningWork {
        total: 6,
        kinds: [("report".to_owned(), 1), ("session".to_owned(), 5)]
            .into_iter()
            .collect(),
    };
    let holders = [
        holder("report", "delivery-1"),
        holder("session", "a"),
        holder("session", "b"),
        holder("session", "c"),
        holder("session", "d"),
        holder("session", "e"),
    ];
    assert_eq!(
        running_work(Some(&running), &holders),
        "1 agent report (delivery-1), 5 sessions (a, b, c and 2 more)"
    );
}

fn target_name() -> &'static str {
    native_target().unwrap().name
}

fn current_build(fixture: &ServiceFixture) -> String {
    let version = super::read_json(&fixture.daemon().data("current/version.json"));
    version["buildId"].as_str().unwrap().to_owned()
}

fn service_program(fixture: &ServiceFixture) -> PathBuf {
    let target = native_target().unwrap();
    if target.os == Os::Darwin {
        bundle_executable(&fixture.daemon().data("current").join(target.name))
    } else {
        fixture.daemon().data("bin/minicode-host")
    }
}

fn plist(fixture: &ServiceFixture) -> String {
    std::fs::read_to_string(
        fixture
            .daemon()
            .sandbox()
            .home()
            .join("Library/LaunchAgents/com.minicode.host.plist"),
    )
    .unwrap()
}

#[track_caller]
fn bundle_file(fixture: &ServiceFixture, file: &str, member: &str) -> Vec<u8> {
    let folder = fixture
        .daemon()
        .data("current")
        .join(native_target().unwrap().name);
    let flat = std::fs::metadata(folder.join(file)).unwrap();
    let linked = std::fs::metadata(folder.join("Minicode.app").join(member)).unwrap();
    assert_eq!(
        (flat.dev(), flat.ino()),
        (linked.dev(), linked.ino()),
        "{member}"
    );
    std::fs::read(folder.join(file)).unwrap()
}

#[tokio::test]
async fn a_failed_first_bundled_build_rolls_back_to_a_bare_binary_runtime() {
    if native_target().unwrap().os != Os::Darwin {
        return;
    }
    let fixture = ServiceFixture::new();
    let (a, c) = (fixture.payload("a"), fixture.payload("c"));
    assert_exit(&fixture.install(&a, &[]), 0);
    let good = fixture.runtime_good().unwrap();
    let target = native_target().unwrap().name;
    let mut manifest: Value =
        serde_json::from_slice(&std::fs::read(good.join("manifest.json")).unwrap()).unwrap();
    let files = manifest["files"].as_object_mut().unwrap();
    for file in ["Info.plist", "CodeResources"] {
        files.remove(&format!("{target}/{file}"));
        std::fs::remove_file(good.join(target).join(file)).unwrap();
    }
    let bytes = serde_json::to_vec(&manifest).unwrap();
    let id = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&bytes));
    std::fs::write(good.join("manifest.json"), &bytes).unwrap();
    let mut version: Value =
        serde_json::from_slice(&std::fs::read(good.join("version.json")).unwrap()).unwrap();
    version["buildId"] = Value::String(id.clone());
    std::fs::write(
        good.join("version.json"),
        serde_json::to_vec(&version).unwrap(),
    )
    .unwrap();

    let output = fixture.install(&c, &[("MINICODE_TEST_FAIL_SERVE_BUILD", &c.id)]);
    let failed = message(&output);
    assert!(
        failed.contains(&format!("; the previous build {id} is serving again")),
        "{failed}"
    );
    let launcher = fixture.daemon().data("bin/minicode-host");
    assert!(
        plist(&fixture).contains(&format!(
            "<key>ProgramArguments</key><array><string>{}</string>",
            launcher.display()
        )),
        "{}",
        plist(&fixture)
    );
    assert!(
        std::fs::read_to_string(&launcher)
            .unwrap()
            .contains(&format!("/current/{target}/minicode-host\" \"$@\"")),
    );
    assert!(
        !fixture
            .daemon()
            .data("current")
            .join(target)
            .join("Minicode.app")
            .exists()
    );
}

#[tokio::test]
async fn the_mac_service_runs_the_current_builds_app_bundle() {
    if native_target().unwrap().os != Os::Darwin {
        return;
    }
    let fixture = ServiceFixture::new();
    let (a, b, c) = (
        fixture.payload("a"),
        fixture.payload("b"),
        fixture.payload("c"),
    );
    assert_exit(&fixture.install(&a, &[]), 0);
    let program = service_program(&fixture);
    let unit = plist(&fixture);
    assert!(
        unit.contains(&format!(
            "<key>ProgramArguments</key><array><string>{}</string>",
            program.display()
        )),
        "{unit}"
    );
    assert!(
        unit.contains(
            "<key>AssociatedBundleIdentifiers</key><array><string>com.minicode.desktop</string>"
        ),
        "{unit}"
    );
    let launcher = std::fs::read_to_string(fixture.daemon().data("bin/minicode-host")).unwrap();
    assert!(
        launcher.contains("/Minicode.app/Contents/MacOS/minicode-host\" \"$@\""),
        "{launcher}"
    );
    bundle_file(&fixture, "minicode-host", "Contents/MacOS/minicode-host");
    assert_eq!(
        bundle_file(&fixture, "Info.plist", "Contents/Info.plist"),
        b"Info.plist of a"
    );
    assert_eq!(
        bundle_file(
            &fixture,
            "CodeResources",
            "Contents/_CodeSignature/CodeResources"
        ),
        b"CodeResources of a"
    );

    assert_exit(&fixture.install(&b, &[]), 0);
    assert_eq!(fixture.answering().await, b.id);
    assert_eq!(service_program(&fixture), program);
    assert_eq!(
        bundle_file(&fixture, "Info.plist", "Contents/Info.plist"),
        b"Info.plist of b"
    );

    let output = fixture.install(&c, &[("MINICODE_TEST_FAIL_SERVE_BUILD", &c.id)]);
    assert_exit(&output, 1);
    assert_eq!(fixture.answering().await, b.id);
    assert_eq!(
        bundle_file(&fixture, "Info.plist", "Contents/Info.plist"),
        b"Info.plist of b"
    );
    assert!(plist(&fixture).contains(&program.display().to_string()));
}

#[tokio::test]
async fn a_service_that_runs_the_launcher_moves_to_the_app_bundle() {
    if native_target().unwrap().os != Os::Darwin {
        return;
    }
    let fixture = ServiceFixture::new();
    let (a, b) = (fixture.payload("a"), fixture.payload("b"));
    assert_exit(&fixture.install(&a, &[]), 0);
    let path = fixture
        .daemon()
        .sandbox()
        .home()
        .join("Library/LaunchAgents/com.minicode.host.plist");
    let launcher = fixture.daemon().data("bin/minicode-host");
    let before = plist(&fixture)
        .replace(
            "<key>AssociatedBundleIdentifiers</key><array><string>com.minicode.desktop</string>\
             </array>\n",
            "",
        )
        .replace(
            &service_program(&fixture).display().to_string(),
            &launcher.display().to_string(),
        );
    assert!(before.contains(&format!("<string>{}</string>", launcher.display())));
    std::fs::write(&path, before).unwrap();

    assert_exit(&fixture.install(&b, &[]), 0);
    assert_eq!(fixture.answering().await, b.id);
    let after = plist(&fixture);
    assert!(
        after.contains(&service_program(&fixture).display().to_string()),
        "{after}"
    );
    assert!(
        after.contains("<key>AssociatedBundleIdentifiers</key>"),
        "{after}"
    );
}

fn starts(fixture: &ServiceFixture) -> (u64, Value) {
    let starts = super::read_json(&fixture.daemon().data("server/starts.json"));
    (
        starts["failures"].as_u64().unwrap(),
        starts["lastReason"].clone(),
    )
}

#[tokio::test]
async fn a_build_that_does_not_serve_is_rolled_back_to_the_last_good_one() {
    let fixture = ServiceFixture::new();
    let a = fixture.payload("a");
    let b = fixture.payload("b");
    assert_exit(&fixture.install(&a, &[]), 0);
    let launcher = std::fs::read_to_string(fixture.daemon().data("bin/minicode-host")).unwrap();
    assert!(launcher.contains("exec \"$BASE/current/"), "{launcher}");
    let good = fixture.runtime_good().unwrap();
    assert_eq!(ServiceFixture::build_of(&good), a.id);

    let output = fixture.install(&b, &[("MINICODE_TEST_FAIL_SERVE_BUILD", &b.id)]);
    assert_exit(&output, 1);
    assert_eq!(wire_error(&output)["reason"], "service_not_started");
    let status = super::json_line(&fixture.status());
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
    let failed = message(&output);
    assert!(
        failed.contains(&format!(
            "MINICODE_TEST_FAIL_SERVE_BUILD names this build, {} (fault test_failure)",
            b.id
        )) && failed.contains(&format!("; the previous build {} is serving again", a.id)),
        "{failed}"
    );
    assert_eq!(fixture.runtime_good(), Some(good));
    assert_eq!(current_build(&fixture), a.id);
    assert_eq!(starts(&fixture), (1, Value::Null));
    assert_eq!(fixture.answering().await, a.id);
}

#[tokio::test]
async fn a_failed_build_is_never_kept_as_the_last_good_one() {
    let fixture = ServiceFixture::new();
    let (a, b, c) = (
        fixture.payload("a"),
        fixture.payload("b"),
        fixture.payload("c"),
    );
    assert_exit(&fixture.install(&a, &[]), 0);
    let failed = fixture
        .daemon()
        .data(&format!("runtime/{}-{}-killed", b.id, target_name()));
    fixture.runtime_of(&b, &failed);
    fixture.claim_current(&b);

    let output = fixture.install(&c, &[]);
    assert_exit(&output, 0);
    let mut kept = vec![a.id.clone(), c.id.clone()];
    kept.sort();
    assert_eq!(fixture.runtime_builds(), kept);
    assert_eq!(
        ServiceFixture::build_of(&fixture.runtime_good().unwrap()),
        c.id
    );
    assert_eq!(current_build(&fixture), c.id);
    assert_eq!(fixture.answering().await, c.id);
}

#[tokio::test]
async fn a_failed_load_reloads_the_last_good_build() {
    let fixture = ServiceFixture::new();
    let a = fixture.payload("a");
    let b = fixture.payload("b");
    assert_exit(&fixture.install(&a, &[]), 0);
    fixture.fail_next_load();

    let output = fixture.install(&b, &[]);
    assert_exit(&output, 1);
    assert_eq!(wire_error(&output)["reason"], "service_tool_failed");
    let failed = message(&output);
    assert!(
        failed.contains(&format!("; the previous build {} is serving again", a.id)),
        "{failed}"
    );
    assert_eq!(current_build(&fixture), a.id);
    assert_eq!(fixture.answering().await, a.id);
}

#[test]
fn the_install_budget_is_its_phases_together() {
    assert_eq!(INSTALL_WITHIN, PRE_WITHIN + FORWARD_WITHIN + RECOVER_WITHIN);
    assert_eq!(INSTALL_WITHIN, Duration::from_secs(210));
}

#[test]
fn the_budget_the_desktop_waits_by_covers_each_verb_at_its_slowest() {
    let seconds = Duration::from_secs;
    let tool = seconds(budget::TOOL_SECONDS);
    assert_eq!(tool, minicode_platform::service::TOOL_WITHIN);
    assert_eq!(seconds(budget::PRE_SECONDS), PRE_WITHIN);
    assert_eq!(seconds(budget::FORWARD_SECONDS), FORWARD_WITHIN);
    assert_eq!(seconds(budget::RECOVER_SECONDS), RECOVER_WITHIN);
    assert_eq!(budget::SERVICE_INSTALL_WITHIN, INSTALL_WITHIN);
    let connect = seconds(budget::CONNECT_SECONDS);
    let daemon_stop = seconds(budget::DAEMON_STOP_SECONDS);
    let stop_daemon = connect + daemon_stop * 2;
    assert_eq!(seconds(budget::STOP_DAEMON_SECONDS), stop_daemon);
    let status = tool + connect;
    let unload = tool + daemon_stop;
    let stop = stop_daemon + unload;
    let start = tool + unload + tool * 2 + FORWARD_WITHIN;
    assert_eq!(budget::SERVICE_STATUS_WITHIN, status);
    assert_eq!(budget::SERVICE_STOP_WITHIN, stop + status);
    assert_eq!(budget::SERVICE_START_WITHIN, start + status);
    assert_eq!(budget::SERVICE_RESTART_WITHIN, stop + start + status);
}

#[test]
fn a_failed_command_names_the_service_state_it_left() {
    assert_eq!(
        left_behind(true, Some(false)),
        "the old daemon was stopped, the service registered as com.minicode.host / \
         minicode-host.service was unloaded"
    );
    assert_eq!(
        left_behind(false, Some(true)),
        "the service is loaded; the service manager retries this build until its restart cap"
    );
    assert_eq!(left_behind(false, None), "the service state is unknown");
}

#[tokio::test]
async fn an_older_build_is_refused_before_anything_changes() {
    let fixture = ServiceFixture::new();
    let (a, b, c) = (
        fixture.payload("a"),
        fixture.payload("b"),
        fixture.payload("c"),
    );
    assert_exit(&fixture.install(&a, &[]), 0);
    let newer = fixture
        .daemon()
        .data(&format!("runtime/{}-{}-installed", c.id, target_name()));
    fixture.runtime_of(&c, &newer);
    fixture.claim_current(&c);
    let before = fixture.calls().len();

    let output = fixture.install(&b, &[]);
    assert_exit(&output, 78);
    let error = wire_error(&output);
    assert_eq!(error["reason"], "older_build", "{error}");
    assert_eq!(error["current"]["installed"]["buildId"], c.id.as_str());
    assert_eq!(error["current"]["candidate"]["buildId"], b.id.as_str());
    assert_untouched(&fixture.calls()[before..]);
    assert_eq!(current_build(&fixture), c.id);
    assert_eq!(fixture.answering().await, a.id);
}

#[tokio::test]
async fn an_older_build_is_refused_while_a_newer_one_serves() {
    let fixture = ServiceFixture::new();
    let (a, b, c) = (
        fixture.payload("a"),
        fixture.payload("b"),
        fixture.payload("c"),
    );
    assert_exit(&fixture.install(&b, &[]), 0);
    let older = fixture
        .daemon()
        .data(&format!("runtime/{}-{}-named", a.id, target_name()));
    fixture.runtime_of(&a, &older);
    fixture.claim_current(&a);
    let before = fixture.calls().len();

    let output = fixture.install(&a, &[]);
    assert_exit(&output, 78);
    assert_eq!(wire_error(&output)["reason"], "older_build");
    assert_untouched(&fixture.calls()[before..]);
    assert_eq!(fixture.answering().await, b.id);
    assert_exit(&fixture.install(&c, &[]), 0);
    assert_eq!(fixture.answering().await, c.id);
}

#[tokio::test]
async fn an_unordered_build_needs_the_flag() {
    let fixture = ServiceFixture::new();
    let a = fixture.payload("a");
    let unstamped = fixture.payload_unstamped("u");
    assert_exit(&fixture.install(&a, &[]), 0);
    let before = fixture.calls().len();

    let output = fixture.install(&unstamped, &[]);
    assert_exit(&output, 78);
    assert_eq!(wire_error(&output)["reason"], "unordered_build");
    assert_untouched(&fixture.calls()[before..]);
    assert_eq!(fixture.answering().await, a.id);

    assert_exit(
        &fixture.install_with(&unstamped, &["--allow-unordered"], &[]),
        0,
    );
    assert_eq!(fixture.answering().await, unstamped.id);
}

#[tokio::test]
async fn a_healthy_equal_build_is_a_no_op() {
    let fixture = ServiceFixture::new();
    let a = fixture.payload("a");
    assert_exit(&fixture.install(&a, &[]), 0);
    let before = fixture.calls().len();

    let output = fixture.install(&a, &[("MINICODE_TEST_FREE_DISK_BYTES", "1")]);
    assert_exit(&output, 0);
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("nothing was changed"),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_untouched(&fixture.calls()[before..]);
    assert_eq!(current_build(&fixture), a.id);
    assert_eq!(fixture.answering().await, a.id);
}

#[tokio::test]
async fn an_equal_build_repairs_a_lost_registration() {
    let fixture = ServiceFixture::new();
    let a = fixture.payload("a");
    assert_exit(&fixture.install(&a, &[]), 0);
    fixture.forget_registration();
    let before = fixture.calls().len();

    assert_exit(&fixture.install(&a, &[]), 0);
    let loads: Vec<_> = fixture.calls()[before..]
        .iter()
        .filter(|call| {
            call.iter()
                .any(|word| word == "bootstrap" || word == "enable" || word == "start")
        })
        .cloned()
        .collect();
    assert!(!loads.is_empty(), "the service wasn't loaded again");
    assert_eq!(fixture.answering().await, a.id);
}

#[tokio::test]
async fn a_rollback_the_previous_build_cannot_open_names_the_backup() {
    let fixture = ServiceFixture::new();
    let a = fixture.payload("a");
    let b = fixture.payload("b");
    assert_exit(&fixture.install(&a, &[]), 0);

    let output = fixture.install(&b, &[("MINICODE_TEST_MIGRATE_THEN_FAIL_BUILD", &b.id)]);
    assert_exit(&output, 1);
    let error = wire_error(&output);
    assert_eq!(error["reason"], "rollback_blocked", "{error}");
    let message = error["message"].as_str().unwrap();
    assert!(
        message.contains(&format!("the previous build {} didn't start either", a.id))
            && message.contains("schema_newer")
            && message.contains("backup"),
        "{message}"
    );
}

#[tokio::test]
async fn an_install_removes_the_records_it_replaced() {
    let fixture = ServiceFixture::new();
    let (a, b) = (fixture.payload("a"), fixture.payload("b"));
    assert_exit(&fixture.install(&a, &[]), 0);
    let replaced = [
        "runtime-path",
        "desktop-failed-update.json",
        "desktop-lifecycle.lock",
    ];
    for name in replaced {
        std::fs::write(fixture.daemon().data(name), b"left by an older install\n").unwrap();
    }
    assert_exit(&fixture.install(&b, &[]), 0);
    for name in replaced {
        assert!(!fixture.daemon().data(name).exists(), "{name} was kept");
    }
    assert_eq!(fixture.answering().await, b.id);
}
