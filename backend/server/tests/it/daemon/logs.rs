use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::Stdio;
use std::sync::mpsc;
use std::time::Duration;

use minicode_platform::fs::ensure_private_dir;
use serde_json::{Value, json};

use super::{assert_exit, stderr, stdout};
use crate::support::daemon::{DAEMON_WAIT, Daemon, DaemonOptions, wait_exit};

fn record(ts: jiff::Timestamp, event: &str, component: &str, extra: Value) -> String {
    let mut record = json!({
        "v": 1,
        "ts": ts.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string(),
        "mono_ms": 1,
        "level": "info",
        "component": component,
        "event": event,
        "at": "x.rs:1",
        "daemon_pid": 1,
    });
    for (key, value) in extra.as_object().unwrap() {
        record[key] = value.clone();
    }
    format!("{record}\n")
}

fn logs_dir(daemon: &Daemon) -> std::path::PathBuf {
    ensure_private_dir(&daemon.data_dir()).unwrap();
    let logs = daemon.data("logs");
    ensure_private_dir(&logs).unwrap();
    logs
}

fn append(path: &Path, text: &str) {
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
}

#[test]
fn logs_prints_the_kept_records_oldest_first_without_a_daemon() {
    let daemon = Daemon::new(DaemonOptions::default());
    let logs = logs_dir(&daemon);
    let now = jiff::Timestamp::now();
    let hour = jiff::SignedDuration::from_hours(1);
    std::fs::write(
        logs.join("host.log.1"),
        [
            record(
                now - hour * 24 * 8,
                "test.too_old",
                "minicode_host",
                json!({}),
            ),
            "not a record\n".to_owned(),
            record(
                now - hour,
                "turn.settled",
                "minicode_sessions::core",
                json!({"session_id": "s-1", "outcome": "settled"}),
            ),
        ]
        .concat(),
    )
    .unwrap();
    let partial = record(now, "test.partial", "minicode_host", json!({}));
    std::fs::write(
        logs.join("host.log"),
        [
            record(
                now,
                "connection.ended",
                "minicode_host::transport::connection",
                json!({"connection_id": "c1", "reason": "unresponsive"}),
            ),
            partial[..partial.len() / 2].to_owned(),
        ]
        .concat(),
    )
    .unwrap();

    let output = daemon.cli(&["logs"]);
    assert_exit(&output, 0);
    let text = stdout(&output);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert!(lines[0].contains(" INFO  turn.settled"), "{text}");
    assert!(lines[0].contains("session_id=s-1") && lines[0].contains("outcome=settled"));
    assert!(lines[1].contains("connection.ended") && lines[1].contains("reason=unresponsive"));
    assert!(!lines[1].contains("daemon_pid="), "{text}");

    let json = stdout(&daemon.cli(&["logs", "--json"]));
    let records: Vec<Value> = json
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(records[0]["event"], "turn.settled");
    assert_eq!(records[1]["connection_id"], "c1");

    let only = |args: &[&str]| -> Vec<String> {
        let output = daemon.cli(args);
        assert_exit(&output, 0);
        stdout(&output)
            .lines()
            .map(|line| line.split_whitespace().nth(2).unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        only(&["logs", "--component", "transport"]),
        ["connection.ended"]
    );
    assert_eq!(
        only(&["logs", "--component", "minicode_sessions"]),
        ["turn.settled"]
    );
    assert_eq!(only(&["logs", "--session", "s-1"]), ["turn.settled"]);
    assert_eq!(only(&["logs", "--since", "30m"]), ["connection.ended"]);
    let since = (now - hour * 2).to_string();
    assert_eq!(only(&["logs", "--since", &since]).len(), 2);
    let invalid = daemon.cli(&["logs", "--since", "yesterday"]);
    assert_exit(&invalid, 2);
    assert!(stderr(&invalid).contains("--since"), "{}", stderr(&invalid));
}

#[test]
fn logs_follow_reads_on_across_a_rotation() {
    let daemon = Daemon::new(DaemonOptions::default());
    let logs = logs_dir(&daemon);
    let active = logs.join("host.log");
    let now = jiff::Timestamp::now();
    let line = |n: u64| record(now, "test.follow", "minicode_host", json!({ "n": n }));
    append(&active, &line(1));
    let mut child = daemon
        .cli_command(&["logs", "--follow", "--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let (lines, read) = mpsc::channel();
    let out = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines() {
            let Ok(line) = line else { return };
            if lines.send(line).is_err() {
                return;
            }
        }
    });
    let next = || -> u64 {
        let line = read
            .recv_timeout(DAEMON_WAIT)
            .expect("logs --follow printed nothing");
        serde_json::from_str::<Value>(&line).unwrap()["n"]
            .as_u64()
            .unwrap()
    };
    assert_eq!(next(), 1);
    append(&active, &line(2));
    assert_eq!(next(), 2);
    append(&active, &line(3));
    std::fs::rename(&active, logs.join("host.log.1")).unwrap();
    append(&active, &line(4));
    assert_eq!(next(), 3);
    assert_eq!(next(), 4);
    let five = line(5);
    append(&active, &five[..10]);
    append(&active, &five[10..]);
    assert_eq!(next(), 5);
    assert!(read.recv_timeout(Duration::from_millis(0)).is_err());
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn service_log_keeps_only_the_latest_starts_early_output() {
    let daemon = Daemon::new(DaemonOptions::default());
    let logs = logs_dir(&daemon);
    let service_log = logs.join("service.log");
    append(&service_log, "an earlier start's output\n");
    let stderr_file = || {
        std::fs::OpenOptions::new()
            .append(true)
            .open(&service_log)
            .unwrap()
    };
    let mut first = daemon
        .cli_command(&["serve"])
        .stdout(Stdio::null())
        .stderr(stderr_file())
        .spawn()
        .unwrap();
    let endpoint = daemon.data("server/endpoint.json");
    crate::support::daemon::wait_for_file(&endpoint);
    assert_eq!(std::fs::read_to_string(&service_log).unwrap(), "");

    let mut second = daemon
        .cli_command(&["serve"])
        .stdout(Stdio::null())
        .stderr(stderr_file())
        .spawn()
        .unwrap();
    let status = wait_exit(&mut second, DAEMON_WAIT).unwrap();
    assert_eq!(status.code(), Some(78));
    let text = std::fs::read_to_string(&service_log).unwrap();
    assert!(!text.contains("an earlier start"), "{text}");
    assert_eq!(text.lines().count(), 1, "{text}");

    rustix::process::kill_process(
        rustix::process::Pid::from_child(&first),
        rustix::process::Signal::TERM,
    )
    .unwrap();
    assert!(wait_exit(&mut first, DAEMON_WAIT).unwrap().success());
}
