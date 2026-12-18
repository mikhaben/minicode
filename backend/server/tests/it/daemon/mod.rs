mod api;
mod bridge;
mod cli;
mod compose;
mod conn;
mod fault;
mod lifecycle;
mod logging;
mod logs;
mod maintenance;
mod privacy;
mod service;
#[cfg(target_os = "macos")]
mod write_audit;

use std::path::Path;
use std::process::Output;

use serde_json::Value;

pub fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[track_caller]
pub fn assert_exit(output: &Output, expected: i32) {
    assert_eq!(
        output.status.code(),
        Some(expected),
        "stdout: {}\nstderr: {}",
        stdout(output),
        stderr(output)
    );
}

#[track_caller]
pub fn json_line(output: &Output) -> Value {
    let text = stdout(output);
    let mut lines = text.lines();
    let line = lines
        .next()
        .unwrap_or_else(|| panic!("no output; stderr: {}", stderr(output)));
    assert_eq!(lines.next(), None, "more than one line: {text}");
    serde_json::from_str(line).unwrap_or_else(|error| panic!("not JSON ({error}): {line}"))
}

pub fn read_json(path: &Path) -> Value {
    let text = std::fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
    serde_json::from_str(&text).unwrap()
}
