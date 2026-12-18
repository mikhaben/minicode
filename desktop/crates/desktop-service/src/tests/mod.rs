#![allow(clippy::unwrap_used, reason = "synthetic fixture assertions")]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use super::*;

struct Cli;
impl ServiceTools for Cli {
    fn process(
        &self,
        config: &HostConfig,
        args: &[&str],
    ) -> Result<std::process::Output, HostError> {
        daemon::cli(config, args)
    }
    fn helper_identity(&self, _: &Path) -> Result<HelperIdentity, HostError> {
        panic!("the dev namespace never compares helper identities")
    }
}

struct Fixture {
    root: PathBuf,
    config: HostConfig,
}

impl Fixture {
    fn new(body: &str) -> Self {
        let root = std::env::temp_dir().join(format!("mc-shell-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("home")).unwrap();
        let bin = root.join("minicode-host");
        std::fs::write(&bin, format!(
            "#!/bin/sh\nset -eu\nroot=$(dirname \"$0\")\ndata=$4\nshift 4\nprintf '%s\\n' \"$*\" >> \"$root/calls\"\n{body}\n"
        )).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o700)).unwrap();
        let config = namespace::from_env(true, &root.join("home"), |key| match key {
            "MINICODE_HOST_BIN" => Some(bin.clone().into_os_string()),
            _ => None,
        })
        .unwrap();
        Self { root, config }
    }

    fn lifecycle(&self) -> Lifecycle {
        Lifecycle::new(
            self.config.clone(),
            LifecyclePaths::new(
                self.config.namespace,
                self.config.data_dir.clone(),
                self.root.join("host-intent.json"),
            ),
            Arc::new(Cli),
        )
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(self.root.join("calls")).unwrap_or_default()
    }

    fn endpoint(&self) {
        std::fs::create_dir_all(self.config.data_dir.join("server")).unwrap();
        std::fs::write(
            self.config.data_dir.join("server/endpoint.json"),
            r#"{"namespace":"dev","port":43210,"build":"test"}"#,
        )
        .unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

const TICKET: &str =
    "printf '%s\\n' '{\"ticket\":\"fake-single-use\",\"expiresAt\":1791536369767}'";
const IDLE: &str = "echo '{\"running\":false,\"namespace\":\"dev\"}'";
const HELD: &str = "echo '{\"running\":false,\"namespace\":\"dev\",\"stopRequested\":true}'";

fn script(cases: &[(&str, &str)]) -> String {
    let arms: String = cases
        .iter()
        .map(|(args, body)| format!("'{args}') {body} ;;\n"))
        .collect();
    format!("case \"$*\" in\n{arms}*) exit 99 ;;\nesac")
}

#[test]
fn resolves_namespace_binary_and_data_dir_without_owner_paths() {
    let fixture = Fixture::new("exit 99");
    assert_eq!(fixture.config.namespace, namespace::Namespace::Dev);
    assert_eq!(fixture.config.bin, fixture.root.join("minicode-host"));
    assert_eq!(
        fixture.config.data_dir,
        fixture.root.join("home/.minicode/dev")
    );
    assert!(fixture.calls().is_empty());
}

#[test]
fn a_dev_connect_starts_once_when_no_daemon_answers_and_mints_again() {
    let fixture = Fixture::new(&script(&[
        ("status", IDLE),
        (
            "start",
            "mkdir -p \"$data/server\"; printf '%s' '{\"namespace\":\"dev\",\"port\":43210,\"build\":\"test\"}' > \"$data/server/endpoint.json\"",
        ),
        (
            "api call auth.ticket",
            &format!("if [ ! -f \"$data/server/endpoint.json\" ]; then exit 69; fi; {TICKET}"),
        ),
    ]));
    let info = fixture
        .lifecycle()
        .connect(LocalPolicy::InstallOnConnect, &mut |_| {})
        .unwrap();
    assert_eq!(info.url, "ws://127.0.0.1:43210/ws");
    assert_eq!(info.ticket, "fake-single-use");
    assert_eq!(
        fixture.calls(),
        "status\napi call auth.ticket\nstart\napi call auth.ticket\n"
    );
}

#[test]
fn a_dev_connect_on_a_held_stop_refuses_without_starting() {
    let fixture = Fixture::new(&script(&[("status", HELD)]));
    let error = fixture
        .lifecycle()
        .connect(LocalPolicy::InstallOnConnect, &mut |_| {})
        .unwrap_err();
    assert_eq!(error.reason, "stopped");
    assert_eq!(fixture.calls(), "status\n");
}

#[test]
fn a_dev_start_failure_keeps_the_cli_message_and_is_not_retried() {
    let fixture = Fixture::new(&script(&[
        ("status", IDLE),
        ("api call auth.ticket", "exit 69"),
        ("start", "echo 'port already in use' >&2; exit 78"),
    ]));
    let error = fixture
        .lifecycle()
        .connect(LocalPolicy::InstallOnConnect, &mut |_| {})
        .unwrap_err();
    assert_eq!(error.reason, "start_failed");
    assert!(error.message.contains("port already in use"));
    assert_eq!(fixture.calls(), "status\napi call auth.ticket\nstart\n");
}

#[test]
fn a_ticket_refusal_or_bad_result_never_starts_the_daemon() {
    for body in [
        "echo permission-denied >&2; exit 1",
        "echo '{\"ticket\":\"\",\"expiresAt\":1791536369767}'",
        "echo '{\"ticket\":\"fake-single-use\",\"expiresAt\":\"2026-10-09T10:00:00Z\"}'",
    ] {
        let fixture = Fixture::new(&script(&[("status", IDLE), ("api call auth.ticket", body)]));
        fixture.endpoint();
        let error = fixture
            .lifecycle()
            .connect(LocalPolicy::InstallOnConnect, &mut |_| {})
            .unwrap_err();
        assert_eq!(error.reason, "unavailable", "{body}");
        assert_eq!(fixture.calls(), "status\napi call auth.ticket\n", "{body}");
    }
}

#[test]
fn dev_actions_hold_and_clear_the_stop_through_the_daemon_binary() {
    let fixture = Fixture::new(&script(&[
        ("status", IDLE),
        ("stop --hold", "exit 0"),
        ("start --clear-stop", "exit 0"),
        ("stop", "exit 0"),
        ("start", "exit 0"),
    ]));
    let lifecycle = fixture.lifecycle();
    lifecycle.stop().unwrap();
    lifecycle.start().unwrap();
    lifecycle.restart().unwrap();
    assert_eq!(lifecycle.update(true).unwrap(), UpdateOutcome::Same);
    assert_eq!(
        fixture.calls(),
        "stop --hold\nstatus\nstart --clear-stop\nstatus\nstop\nstart\nstatus\n"
    );
}

#[test]
fn a_dev_status_reads_running_booting_held_and_failed_without_starting() {
    let fixture = Fixture::new("test \"$*\" = status || exit 99\ncat \"$root/line\"");
    let read = |line: &str| {
        std::fs::write(fixture.root.join("line"), line).unwrap();
        fixture.lifecycle().status(true).unwrap()
    };
    let running =
        read(r#"{"running":true,"pid":7,"namespace":"dev","build":"dev","protocol":6,"port":1}"#);
    assert_eq!(running.state, State::Running);
    assert_eq!(running.running_build.unwrap().build_id, "dev");
    assert_eq!(
        read(r#"{"running":true,"namespace":"dev","pid":7}"#).state,
        State::Starting
    );
    let held = read(r#"{"running":false,"namespace":"dev","stopRequested":true}"#);
    assert_eq!((held.state, held.stop_requested), (State::Stopped, true));
    let failed = read(
        r#"{"running":false,"namespace":"dev","fault":{"reason":"schema_newer","message":"synthetic fault"}}"#,
    );
    assert_eq!(failed.state, State::Failed);
    assert_eq!(failed.fault_message(), Some("synthetic fault"));
    assert_eq!(
        read(r#"{"running":false,"namespace":"dev"}"#).state,
        State::Stopped
    );
    assert_eq!(fixture.calls(), "status\n".repeat(5));
}

#[test]
fn every_backend_status_fixture_parses_to_its_state() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../backend/server/tests/fixtures/service-status");
    let mut seen = Vec::new();
    for entry in std::fs::read_dir(&folder).unwrap() {
        let path = entry.unwrap().path();
        let status = ServiceStatus::parse(&std::fs::read(&path).unwrap())
            .unwrap_or_else(|error| panic!("{}: {}", path.display(), error.message));
        let stem = path.file_stem().unwrap().to_str().unwrap().to_owned();
        assert_eq!(status.state.as_str(), stem, "{}", path.display());
        assert_eq!(
            status.overdue.is_some(),
            status.state == State::Starting,
            "{}",
            path.display()
        );
        seen.push(stem);
    }
    seen.sort();
    assert_eq!(
        seen,
        ["failed", "not_installed", "running", "starting", "stopped"]
    );
}

#[test]
fn a_status_with_fields_this_app_does_not_know_still_parses() {
    let status = ServiceStatus::parse(
        br#"{"namespace":"prod","state":"stopped","installed":true,"stopRequested":false,"futureField":{"x":1},"notes":["kept"]}"#,
    )
    .unwrap();
    assert_eq!(status.state, State::Stopped);
    assert_eq!(status.notes, ["kept"]);
}

#[test]
fn the_retired_intent_lies_in_the_minicode_app_data_folder_on_macos_and_linux() {
    assert_eq!(
        paths::retired_intent(Path::new("/synthetic/home/Library/Application Support")),
        Path::new(
            "/synthetic/home/Library/Application Support/com.minicode.desktop/host-intent.json"
        )
    );
    assert_eq!(
        paths::retired_intent(Path::new("/synthetic/xdg-data")),
        Path::new("/synthetic/xdg-data/com.minicode.desktop/host-intent.json")
    );
}
