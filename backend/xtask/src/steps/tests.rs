use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

use rustix::process::{Pid, Signal, kill_process, test_kill_process};

use super::{forward_signals, run, run_steps};

const SIGNALLED_GATE_ENV: &str = "XTASK_SIGNALLED_GATE";

#[test]
#[ignore = "the gate that a_signalled_gate_stops_its_step starts and signals"]
fn signalled_gate() {
    if std::env::var_os(SIGNALLED_GATE_ENV).is_none() {
        return;
    }
    forward_signals().unwrap();
    let passed = run_steps(&[("step", &|| {
        run(Command::new("sh").args(["-c", "echo step $$; exec sleep 600"]))
    })])
    .unwrap();
    std::process::exit(if passed { 0 } else { 1 });
}

#[test]
fn a_signalled_gate_stops_its_step() {
    let mut gate = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "steps::tests::signalled_gate",
            "--ignored",
            "--nocapture",
            "--test-threads",
            "1",
        ])
        .env(SIGNALLED_GATE_ENV, "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut output = BufReader::new(gate.stdout.take().unwrap()).lines();
    let step = loop {
        let line = output
            .next()
            .expect("the gate ended before its step started")
            .unwrap();
        if let Some(pid) = line.strip_prefix("step ") {
            break Pid::from_raw(pid.parse().unwrap()).unwrap();
        }
    };
    let gate_pid = Pid::from_raw(i32::try_from(gate.id()).unwrap()).unwrap();
    kill_process(gate_pid, Signal::TERM).unwrap();
    let status = gate.wait().unwrap();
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
}
