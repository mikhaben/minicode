use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process, test_kill_process};

use super::{forward_signals, run, run_steps};
use crate::gate_lock::acquire;

const HOLDER_LOCK_ENV: &str = "XTASK_SIGNAL_TEST_LOCK";
const POLL: Duration = Duration::from_millis(5);

#[test]
#[ignore = "the lock holder that a_signalled_gate_stops_its_step_and_releases_the_lock_before_the_next_gate_proceeds starts and signals"]
fn signalled_lock_holder() {
    let Some(path) = std::env::var_os(HOLDER_LOCK_ENV) else {
        return;
    };
    let lock = acquire(
        "backend",
        Path::new(&path),
        Path::new("/holder"),
        None,
        POLL,
        &mut |_| {},
    )
    .unwrap();
    forward_signals().unwrap();
    let passed = run_steps(&[("step", &|| {
        run(Command::new("sh").args(["-c", "echo step $$; exec sleep 600"]))
    })])
    .unwrap();
    drop(lock);
    std::process::exit(if passed { 0 } else { 1 });
}

#[test]
fn a_signalled_gate_stops_its_step_and_releases_the_lock_before_the_next_gate_proceeds() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gate.lock");
    let mut holder = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "steps::tests::signalled_lock_holder",
            "--ignored",
            "--nocapture",
            "--test-threads",
            "1",
        ])
        .env(HOLDER_LOCK_ENV, &path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut output = BufReader::new(holder.stdout.take().unwrap()).lines();
    let step = loop {
        let line = output
            .next()
            .expect("the holder ended before its step started")
            .unwrap();
        if let Some(pid) = line.strip_prefix("step ") {
            break Pid::from_raw(pid.parse().unwrap()).unwrap();
        }
    };
    assert!(path.exists());
    let holder_pid = Pid::from_raw(i32::try_from(holder.id()).unwrap()).unwrap();
    kill_process(holder_pid, Signal::TERM).unwrap();
    let status = holder.wait().unwrap();
    let step_outlived_its_gate = test_kill_process(step).is_ok();
    if step_outlived_its_gate {
        let _ = kill_process(step, Signal::KILL);
    }
    assert!(!step_outlived_its_gate, "the step outlived its gate");
    let rest: Vec<String> = output.map(Result::unwrap).collect();
    assert_eq!(status.code(), Some(1), "{status:?} {rest:?}");
    assert!(
        rest.iter()
            .any(|line| line == "xtask check: stopped by SIGTERM during step"),
        "{rest:?}"
    );
    assert!(!path.exists());
    let mut lines = Vec::new();
    let next = acquire(
        "check",
        &path,
        Path::new("/next"),
        None,
        POLL,
        &mut |line| {
            lines.push(line.to_owned());
        },
    )
    .unwrap();
    assert!(lines.is_empty(), "{lines:?}");
    drop(next);
}
