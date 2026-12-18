use std::io::{BufRead, BufReader, Read};
use std::process::Stdio;

use minicode_kernel::error::BackendError;
use minicode_kernel::error::ErrorCode;
use serde_json::{Value, json};

use super::{assert_exit, json_line, stderr, stdout};
use crate::support::daemon::{DAEMON_WAIT, Daemon, DaemonOptions, wait_exit};
use crate::support::schema::{SchemaRef, assert_payload};

const SCHEMA: &str = include_str!("../../../schema/protocol.schema.json");

#[test]
fn api_schema_prints_the_checked_in_schema() {
    let daemon = Daemon::new(DaemonOptions::default());
    let output = daemon.command().args(["api", "schema"]).output().unwrap();
    assert_exit(&output, 0);
    assert_eq!(stdout(&output), SCHEMA);
}

const NOT_RUNNING: i32 = 69;

#[test]
fn api_call_prints_one_line_and_exits_by_outcome() {
    let mut daemon = Daemon::start(DaemonOptions::default());
    let endpoint = daemon.data("server/endpoint.json");
    let record = std::fs::read(&endpoint).unwrap();

    let ticket = daemon.cli(&["api", "call", "auth.ticket"]);
    assert_exit(&ticket, 0);
    let result = json_line(&ticket);
    assert_payload(SchemaRef::MethodResult("auth.ticket"), &result);

    let unknown = daemon.cli(&["api", "call", "no.such", "{}"]);
    assert_exit(&unknown, 1);
    assert_eq!(stdout(&unknown), "");
    let error: BackendError = serde_json::from_str(stderr(&unknown).trim()).unwrap();
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::NotFound, Some("unknown_method"))
    );

    let bad_params = daemon.cli(&["api", "call", "auth.ticket", "{oops"]);
    assert_exit(&bad_params, 2);

    let stop = daemon.cli(&["api", "call", "backend.stop"]);
    assert_exit(&stop, 0);
    assert_eq!(json_line(&stop), json!({}));
    assert!(daemon.wait_exited().success());

    assert!(!endpoint.exists());
    let no_endpoint = daemon.cli(&["api", "call", "auth.ticket"]);
    assert_exit(&no_endpoint, NOT_RUNNING);
    std::fs::write(&endpoint, record).unwrap();
    for args in [
        &["api", "call", "auth.ticket"][..],
        &["api", "sub", "backend.status"][..],
    ] {
        let not_running = daemon.cli(args);
        assert_exit(&not_running, NOT_RUNNING);
        assert!(
            stderr(&not_running).contains("not running"),
            "{}",
            stderr(&not_running)
        );
    }
}

#[test]
fn api_sub_ends_when_its_daemon_stops() {
    let mut daemon = Daemon::start(DaemonOptions::default());
    let mut sub = daemon
        .cli_command(&["api", "sub", "backend.status"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut first = String::new();
    BufReader::new(sub.stdout.take().unwrap())
        .read_line(&mut first)
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&first).unwrap()["t"], "snap");

    assert_exit(&daemon.cli(&["api", "call", "backend.stop"]), 0);
    assert!(daemon.wait_exited().success());
    let status = wait_exit(&mut sub, DAEMON_WAIT).expect("api sub ends with its daemon");
    assert_eq!(status.code(), Some(1));
    let mut message = String::new();
    sub.stderr
        .take()
        .unwrap()
        .read_to_string(&mut message)
        .unwrap();
    assert!(!message.trim().is_empty(), "api sub says why it ended");
}

#[test]
fn api_sub_reports_an_end_as_a_failure() {
    let daemon = Daemon::start(DaemonOptions::default());
    let output = daemon.cli(&["api", "sub", "no.such.topic"]);
    assert_exit(&output, 1);
    assert_eq!(stdout(&output), "");
    let end: Value = serde_json::from_str(stderr(&output).trim()).unwrap();
    assert_eq!(end["reason"], json!("not_found"));
    assert_eq!(end["error"]["code"], json!("not_found"));
}
