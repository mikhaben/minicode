use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use minicode_host::internals::logging::{
    EVENTS, FILE_NAME, FIRST_PARTY, Init, Limits, MAX_AGE, RECORD_BYTES, ROTATED_LOGS,
    RotatingFile, init, shutdown,
};
use serde_json::Value;
use tracing_subscriber::fmt::MakeWriter;

use crate::support::daemon::{Daemon, DaemonOptions};
use crate::support::logs::{Captured, of, parse, read_folder};
use crate::support::umask_022;

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn manual_clock(
    start: SystemTime,
) -> (
    Arc<Mutex<SystemTime>>,
    Arc<dyn Fn() -> SystemTime + Send + Sync>,
) {
    let now = Arc::new(Mutex::new(start));
    let reading = Arc::clone(&now);
    (now, Arc::new(move || *reading.lock().unwrap()))
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

const WEEK: Duration = MAX_AGE;

#[test]
fn repository_lookup_warnings_do_not_store_paths_as_project_identifiers() {
    let captured = Captured::install();
    tracing::warn!(target: "minicode_organization", event = "projects.repository_unavailable", path = "/synthetic/private/repository", project_id = "/synthetic/private/repository");
    let records = captured.of("projects.repository_unavailable");
    assert_eq!(records.len(), 1);
    assert!(records[0].get("path").is_none());
    assert!(records[0].get("project_id").is_none());
    assert!(!captured.text().contains("/synthetic/private/repository"));
}

#[test]
fn the_log_rotates_by_size_and_keeps_three_private_files() {
    umask_022();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let (_now, clock) = manual_clock(SystemTime::now());
    let limits = Limits {
        max_bytes: 64,
        rotated: ROTATED_LOGS,
        max_age: WEEK,
    };
    let log = RotatingFile::open(path.clone(), limits, clock).unwrap();
    for record in 0..20 {
        log.make_writer()
            .write_all(format!("record {record:02} {}\n", "x".repeat(20)).as_bytes())
            .unwrap();
    }

    let names = names(dir.path());
    assert_eq!(
        names,
        ["host.log", "host.log.1", "host.log.2", "host.log.3"]
    );
    let first = |name: &str| {
        let text = std::fs::read_to_string(dir.path().join(name)).unwrap();
        text.lines().next().unwrap()[..9].to_owned()
    };
    assert_eq!(first("host.log"), "record 18");
    assert_eq!(first("host.log.1"), "record 16");
    assert_eq!(first("host.log.3"), "record 12");
    for name in &names {
        let file = dir.path().join(name);
        assert!(std::fs::metadata(&file).unwrap().len() <= 64, "{name}");
        assert_eq!(mode(&file), 0o600, "{name}");
    }
}

#[test]
fn records_that_cannot_be_written_are_counted_and_reported_once_writes_recover() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let (_now, clock) = manual_clock(SystemTime::now());
    let limits = Limits {
        max_bytes: 32,
        rotated: ROTATED_LOGS,
        max_age: WEEK,
    };
    let log = RotatingFile::open(path.clone(), limits, clock).unwrap();
    log.make_writer().write_all(b"{\"first\":1}\n").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o400)).unwrap();
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
    for _ in 0..3 {
        log.make_writer()
            .write_all(b"{\"lost\":\"xxxxxxxxxxxxxxxxxxxxxxxx\"}\n")
            .unwrap();
    }
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let kept = br#"{"v":1,"mono_ms":42,"daemon_pid":7,"build":"b1","boot_id":"boot-1","environment_id":"env-1","kept":1}"#;
    log.make_writer()
        .write_all(&[kept.as_slice(), b"\n"].concat())
        .unwrap();

    let text = std::fs::read_to_string(dir.path().join("host.log")).unwrap();
    let lines: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 3, "{text}");
    assert_eq!(lines[0], serde_json::json!({ "first": 1 }));
    assert_eq!(
        (&lines[1]["event"], &lines[1]["level"], &lines[1]["dropped"]),
        (
            &Value::from("logging.dropped"),
            &Value::from("warn"),
            &Value::from(3)
        )
    );
    for field in [
        "v",
        "mono_ms",
        "daemon_pid",
        "build",
        "boot_id",
        "environment_id",
    ] {
        assert_eq!(lines[1][field], lines[2][field], "{field}");
    }
    assert!(lines[1]["component"].is_string() && lines[1]["at"].is_string());
    assert!(lines[1]["ts"].is_string());
    assert_eq!(lines[2]["kept"], 1);
    assert!(EVENTS.iter().any(|spec| spec.name == "logging.dropped"));
}

#[test]
fn records_older_than_the_age_limit_rotate_out_and_are_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let start = SystemTime::now();
    let (now, clock) = manual_clock(start);
    let limits = Limits {
        max_bytes: 1 << 20,
        rotated: ROTATED_LOGS,
        max_age: WEEK,
    };
    let log = RotatingFile::open(path.clone(), limits, Arc::clone(&clock)).unwrap();
    log.make_writer().write_all(b"{\"old\":1}\n").unwrap();
    *now.lock().unwrap() = start + WEEK - Duration::from_secs(1);
    log.make_writer().write_all(b"{\"young\":1}\n").unwrap();
    assert_eq!(names(dir.path()), ["host.log"], "rotated before a week");
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(start + WEEK - Duration::from_secs(1))
        .unwrap();

    *now.lock().unwrap() = start + WEEK;
    log.make_writer().write_all(b"{\"new\":1}\n").unwrap();
    assert_eq!(names(dir.path()), ["host.log", "host.log.1"]);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"new\":1}\n");

    let rotated = dir.path().join("host.log.1");
    std::fs::File::options()
        .write(true)
        .open(&rotated)
        .unwrap()
        .set_modified(start + WEEK - Duration::from_secs(1))
        .unwrap();
    log.maintain();
    assert!(rotated.exists());
    *now.lock().unwrap() = start + WEEK * 2;
    log.maintain();
    assert!(!rotated.exists(), "{:?}", names(dir.path()));
    assert!(!dir.path().join("host.log.2").exists());

    drop(log);
    std::fs::write(&rotated, "{}\n").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&rotated)
        .unwrap()
        .set_modified(start)
        .unwrap();
    let _log = RotatingFile::open(path, limits, clock).unwrap();
    assert!(!rotated.exists());
}

#[test]
fn writing_goes_on_after_failed_writes_and_rotations() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let (_now, clock) = manual_clock(SystemTime::now());
    let limits = Limits {
        max_bytes: 16,
        rotated: 1,
        max_age: WEEK,
    };
    let log = RotatingFile::open(path.clone(), limits, clock).unwrap();
    log.make_writer().write_all(b"0123456789\n").unwrap();
    std::fs::create_dir(dir.path().join("host.log.1")).unwrap();
    std::fs::write(dir.path().join("host.log.1/keep"), "").unwrap();
    log.make_writer().write_all(b"0123456789\n").unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "0123456789\n0123456789\n"
    );

    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    log.make_writer().write_all(b"0123456789\n").unwrap();
    std::fs::remove_dir(&path).unwrap();
    std::fs::remove_dir_all(dir.path().join("host.log.1")).unwrap();
    log.make_writer().write_all(b"0123456789\n").unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text}");
    let marker: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(
        (&marker["event"], &marker["level"], &marker["dropped"]),
        (
            &Value::from("logging.dropped"),
            &Value::from("warn"),
            &Value::from(1)
        ),
        "{text}"
    );
    assert_eq!(lines[1], "0123456789");
}

fn workspace_targets() -> Vec<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut targets = vec!["minicode_host".to_owned()];
    for layer in std::fs::read_dir(root.join("crates")).unwrap() {
        for member in std::fs::read_dir(layer.unwrap().path()).unwrap() {
            let manifest = member.unwrap().path().join("Cargo.toml");
            let text = std::fs::read_to_string(manifest).unwrap();
            let name = text
                .lines()
                .find_map(|line| line.strip_prefix("name = \""))
                .unwrap()
                .trim_end_matches('"');
            targets.push(name.replace('-', "_"));
        }
    }
    targets.sort();
    targets
}

macro_rules! from_each {
    ($($target:literal),* $(,)?) => {{
        $( tracing::info!(target: $target, event = "test.baseline", outcome = "ok"); )*
        vec![$($target.to_owned()),*]
    }};
}

#[test]
fn every_first_party_target_logs_at_info_from_boot_and_a_panic_keeps_only_its_location() {
    umask_022();
    let mut listed: Vec<String> = FIRST_PARTY.iter().map(|name| (*name).to_owned()).collect();
    listed.sort();
    assert_eq!(listed, workspace_targets());

    let dir = tempfile::tempdir().unwrap();
    init(Init {
        logs_dir: dir.path(),
        build: "test-build",
        boot_id: "boot-1",
        quiet_stderr: true,
    })
    .unwrap();
    let mut emitted = from_each!(
        "minicode_host",
        "minicode_kernel",
        "minicode_protocol",
        "minicode_platform",
        "minicode_runtime",
        "minicode_client",
        "minicode_display",
        "minicode_harness",
        "minicode_integrations",
        "minicode_transcript",
        "minicode_sessions",
        "minicode_testkit",
        "minicode_monitor",
        "minicode_workspace",
        "minicode_git",
        "minicode_terminal",
        "minicode_accounts",
        "minicode_context",
        "minicode_forges",
        "minicode_notifications",
        "minicode_push",
        "minicode_remote",
        "minicode_artifacts",
        "minicode_automations",
        "minicode_inbox",
        "minicode_jobs",
        "minicode_naming",
        "minicode_remote_agents",
        "minicode_agents",
        "minicode_minibot",
        "minicode_organization",
        "minicode_plugins",
    );
    emitted.sort();
    assert_eq!(emitted, listed);
    tracing::debug!(target: "minicode_sessions", event = "test.debug", outcome = "ok");
    tracing::error!(target: "hyper", event = "test.dependency", outcome = "ok");
    let panicked = std::panic::catch_unwind(|| panic!("boom-sentinel in a test"));
    assert!(panicked.is_err());
    shutdown();

    let path = dir.path().join(FILE_NAME);
    assert_eq!(mode(&path), 0o600);
    let records = parse(&std::fs::read_to_string(&path).unwrap());
    let mut components: Vec<String> = of(&records, "test.baseline")
        .iter()
        .map(|record| record["component"].as_str().unwrap().to_owned())
        .collect();
    components.sort();
    assert_eq!(components, listed);
    let first = &of(&records, "test.baseline")[0];
    for key in [
        "v",
        "ts",
        "mono_ms",
        "level",
        "at",
        "daemon_pid",
        "build",
        "boot_id",
    ] {
        assert!(first.get(key).is_some(), "{key} missing: {first}");
    }
    assert_eq!(first["build"], "test-build");
    assert_eq!(first["boot_id"], "boot-1");
    assert!(of(&records, "test.debug").is_empty());
    assert!(of(&records, "test.dependency").is_empty());
    assert_eq!(of(&records, "logging.started").len(), 1);
    let panic = &of(&records, "daemon.panic")[0];
    assert!(
        panic["location"]
            .as_str()
            .unwrap()
            .contains("daemon/logging.rs"),
        "{panic}"
    );
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(!text.contains("boom-sentinel"), "{text}");
}

#[test]
fn the_privacy_filter_keeps_ids_and_drops_text() {
    let captured = Captured::install();
    let secret = "SENTINEL-sk-ant-0123456789";
    tracing::warn!(
        target: "minicode_sessions::core",
        event = "test.generic",
        outcome = "error",
        session = "s-1",
        path = "/Users/someone/project",
        error = secret,
        reason = "two words",
        count = 3u64,
        "cannot prune {secret}"
    );
    tracing::info!(
        target: "minicode_host::transport::connection",
        event = "connection.opened",
        outcome = "ok",
        connection_id = "c7",
        client_id = "desktop-1",
        prompt = secret,
    );
    tracing::info!(target: "tokio_tungstenite", event = "frame", body = secret);
    let records = captured.records();
    assert!(!captured.text().contains("SENTINEL"), "{}", captured.text());
    assert!(!captured.text().contains("/Users/someone"));
    let prune = &of(&records, "test.generic")[0];
    assert_eq!(prune["session"], "s-1");
    assert_eq!(prune["count"], 3);
    assert_eq!(prune["outcome"], "error");
    assert_eq!(prune["elided"], 3, "{prune}");
    assert!(prune.get("message").is_none());
    let opened = &of(&records, "connection.opened")[0];
    assert_eq!(
        (
            opened["connection_id"].as_str(),
            opened["client_id"].as_str()
        ),
        (Some("c7"), Some("desktop-1"))
    );
    assert_eq!(opened["elided"], 1);
    assert!(of(&records, "frame").is_empty());
}

#[test]
fn an_oversize_record_becomes_a_summary() {
    let captured = Captured::install();
    let v = "a".repeat(128);
    let v = v.as_str();
    tracing::info!(
        target: "minicode_host",
        event = "test.wide",
        subsystem = v, outcome = v, reason = v, code = v, kind = v, state = v, phase = v,
        scope = v, level = v, via = v, method = v, topic = v, harness = v, module = v, job = v,
        actor = v, session = v, session_id = v, run = v, run_id = v, turn_id = v,
        command_id = v, client = v, client_id = v, client_kind = v, connection_id = v,
        device = v, device_id = v, env = v,
    );
    let summary = &captured.of("test.wide")[0];
    assert_eq!(summary["outcome"], "oversize");
    assert_eq!(summary["record_bytes"], RECORD_BYTES as u64);
    assert!(summary["asked_for"].as_u64().unwrap() > RECORD_BYTES as u64);
    assert!(summary.get("session").is_none());
    for line in captured.text().lines() {
        assert!(line.len() < RECORD_BYTES, "{}", line.len());
    }
}

#[test]
fn the_catalog_names_each_event_once() {
    let mut names: Vec<&str> = EVENTS.iter().map(|spec| spec.name).collect();
    names.sort_unstable();
    let count = names.len();
    names.dedup();
    assert_eq!(names.len(), count);
    for spec in EVENTS {
        assert!(spec.name.contains('.'), "{}", spec.name);
        for field in spec.fields {
            assert!(
                field
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                "{}: {field}",
                spec.name
            );
        }
    }
}

#[test]
fn every_emitted_event_is_cataloged() {
    fn sources(dir: &Path, found: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, found);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                found.push(path);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    sources(&root.join("crates"), &mut files);
    sources(&root.join("server/src"), &mut files);
    let mut seen = 0;
    let mut missing = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for (index, _) in text.match_indices("event = \"") {
            let name = text[index + 9..].split('"').next().unwrap();
            seen += 1;
            if !name.contains('.') || !EVENTS.iter().any(|spec| spec.name == name) {
                missing.push(format!("{name} in {}", file.display()));
            }
        }
    }
    assert!(seen > 100, "only {seen} event names found");
    assert!(missing.is_empty(), "uncataloged or undotted: {missing:#?}");
}

#[test]
fn every_warning_names_its_event() {
    fn sources(dir: &Path, found: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, found);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                found.push(path);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    sources(&root.join("crates"), &mut files);
    sources(&root.join("server/src"), &mut files);
    let mut unnamed = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        let code = text.split("#[cfg(test)]").next().unwrap_or_default();
        for name in ["info!(", "warn!(", "error!("] {
            for (start, _) in code.match_indices(name) {
                let preceding = code[..start].chars().next_back();
                if preceding.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                let mut depth = 1;
                let body: String = code[start + name.len()..]
                    .chars()
                    .take_while(|c| {
                        depth += match c {
                            '(' => 1,
                            ')' => -1,
                            _ => 0,
                        };
                        depth > 0
                    })
                    .collect();
                if !body.contains("event") {
                    let line = code[..start].lines().count() + 1;
                    unnamed.push(format!("{}:{line}", file.display()));
                }
            }
        }
    }
    assert!(unnamed.is_empty(), "calls without an event: {unnamed:#?}");
}

fn stopped_records(mut daemon: Daemon) -> Vec<Value> {
    daemon.stop();
    read_folder(&daemon.data("logs"))
}

#[test]
fn minicode_log_cannot_enable_dependencies_and_an_invalid_one_is_reported() {
    let daemon = Daemon::start(DaemonOptions {
        env: vec![(
            "MINICODE_LOG".to_owned(),
            "trace,hyper=trace,tungstenite=trace,tokio_tungstenite[ws]=trace,axum=trace".to_owned(),
        )],
    });
    let records = stopped_records(daemon);
    assert!(!of(&records, "daemon.serving").is_empty());
    for record in &records {
        let component = record["component"].as_str().unwrap();
        assert!(component.starts_with("minicode_"), "{record}");
    }
    let ignored = &of(&records, "logging.filter_ignored")[0];
    assert_eq!(ignored["directives"], 4, "{ignored}");

    let daemon = Daemon::start(DaemonOptions {
        env: vec![("MINICODE_LOG".to_owned(), "minicode_host=[".to_owned())],
    });
    let records = stopped_records(daemon);
    let invalid = &of(&records, "logging.filter_invalid")[0];
    assert_eq!(invalid["requested_bytes"], "minicode_host=[".len());
    assert!(!of(&records, "daemon.serving").is_empty());
}

#[test]
fn every_logged_error_type_keeps_a_typed_cause_and_never_its_text() {
    use minicode_kernel::LogCause;
    use minicode_kernel::error::{BackendError, ErrorCode};

    const SECRET: &str = "CAUSE-SENTINEL";
    let captured = Captured::install();
    let path = std::path::PathBuf::from(format!("/Users/someone/{SECRET}"));
    let causes: Vec<(&str, Box<dyn LogCause>, &str)> = vec![
        (
            "minicode_kernel",
            Box::new(
                BackendError::new(ErrorCode::Unavailable, SECRET).with_reason("tailscale_failed"),
            ),
            "unavailable/tailscale_failed",
        ),
        (
            "minicode_platform",
            Box::new(std::io::Error::from_raw_os_error(13)),
            "io.PermissionDenied.13",
        ),
        (
            "minicode_platform",
            Box::new(minicode_platform::store::StoreError::Decode {
                what: SECRET.into(),
            }),
            "store.decode",
        ),
        (
            "minicode_runtime",
            Box::new(serde_json::from_str::<serde_json::Value>(SECRET).unwrap_err()),
            "json.syntax",
        ),
        (
            "minicode_harness",
            Box::new(minicode_harness::api::HarnessError::Spawn {
                message: SECRET.into(),
            }),
            "harness.Spawn",
        ),
        (
            "minicode_sessions",
            Box::new(minicode_sessions::errors::SessionError::SessionNotFound(
                SECRET.into(),
            )),
            "session.SessionNotFound",
        ),
        (
            "minicode_accounts",
            Box::new(minicode_platform::fs::LockError::Io {
                path: path.clone(),
                source: std::io::Error::from(std::io::ErrorKind::NotFound),
            }),
            "io.NotFound",
        ),
        (
            "minicode_git",
            Box::new(minicode_git::checkpoints::CheckpointError::Corrupt(
                SECRET.into(),
            )),
            "checkpoint.Corrupt",
        ),
        (
            "minicode_forges",
            Box::new(minicode_forges::ForgeError::Unreachable(BackendError::new(
                ErrorCode::Unavailable,
                SECRET,
            ))),
            "forge.Unreachable/unavailable",
        ),
        (
            "minicode_client",
            Box::new(minicode_client::CallError::Protocol(SECRET.into())),
            "protocol",
        ),
    ];
    for (target, error, expected) in &causes {
        assert_eq!(error.cause(), *expected, "{target}");
        match *target {
            "minicode_kernel" => {
                tracing::warn!(target: "minicode_kernel", event = "test.cause", error_kind = %error.cause(), "failed: {SECRET}")
            }
            "minicode_platform" => {
                tracing::warn!(target: "minicode_platform", event = "test.cause", error_kind = %error.cause(), "failed: {SECRET}")
            }
            "minicode_runtime" => {
                tracing::warn!(target: "minicode_runtime", event = "test.cause", error_kind = %error.cause(), "failed: {SECRET}")
            }
            "minicode_harness" => {
                tracing::warn!(target: "minicode_harness", event = "test.cause", error_kind = %error.cause(), "failed: {SECRET}")
            }
            "minicode_sessions" => {
                tracing::warn!(target: "minicode_sessions", event = "test.cause", error_kind = %error.cause(), "failed: {SECRET}")
            }
            "minicode_accounts" => {
                tracing::warn!(target: "minicode_accounts", event = "test.cause", error_kind = %error.cause(), "failed: {SECRET}")
            }
            "minicode_git" => {
                tracing::warn!(target: "minicode_git", event = "test.cause", error_kind = %error.cause(), "failed: {SECRET}")
            }
            "minicode_forges" => {
                tracing::warn!(target: "minicode_forges", event = "test.cause", error_kind = %error.cause(), "failed: {SECRET}")
            }
            _ => {
                tracing::warn!(target: "minicode_client", event = "test.cause", error_kind = %error.cause(), "failed: {SECRET}")
            }
        }
    }
    let records = captured.of("test.cause");
    assert_eq!(records.len(), causes.len());
    for (record, (_, _, expected)) in records.iter().zip(&causes) {
        assert_eq!(record["error_kind"], *expected, "{record}");
    }
    assert!(!captured.text().contains(SECRET), "{}", captured.text());
}
