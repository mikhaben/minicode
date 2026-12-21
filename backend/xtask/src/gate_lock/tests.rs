use std::path::Path;
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier};

use super::{GateLock, acquire, lock_path, takeover_claim};

const POLL: Duration = Duration::from_millis(5);

fn scratch() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gate.lock");
    (dir, path)
}

fn take(
    gate: &str,
    path: &Path,
    worktree: &str,
    holder_env: Option<&str>,
) -> (GateLock, Vec<String>) {
    let mut lines = Vec::new();
    let lock = acquire(
        gate,
        path,
        Path::new(worktree),
        holder_env,
        POLL,
        &mut |line| {
            lines.push(line.to_owned());
        },
    )
    .unwrap();
    (lock, lines)
}

fn recorded_pid(path: &Path) -> u64 {
    let record: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    record["pid"].as_u64().unwrap()
}

#[test]
fn the_lock_is_minicode_gate_lock_else_in_tmpdir_else_in_tmp_the_same_rule_as_the_node_gate() {
    let tmpdir = || Some("/var/folders/xy/T/".into());
    assert_eq!(lock_path(None, None), Path::new("/tmp/minicode-gate.lock"));
    assert_eq!(
        lock_path(None, Some("".into())),
        Path::new("/tmp/minicode-gate.lock")
    );
    assert_eq!(
        lock_path(None, tmpdir()),
        Path::new("/var/folders/xy/T/minicode-gate.lock")
    );
    assert_eq!(
        lock_path(Some("".into()), tmpdir()),
        Path::new("/var/folders/xy/T/minicode-gate.lock")
    );
    assert_eq!(
        lock_path(Some("/elsewhere/gate.lock".into()), tmpdir()),
        Path::new("/elsewhere/gate.lock")
    );
}

#[test]
fn a_second_gate_waits_for_the_running_one_names_it_and_takes_the_lock_once_released() {
    let (_dir, path) = scratch();
    let (holder, _) = take("native", &path, "/holder/worktree", None);
    let (sent, received) = mpsc::channel();
    let waiter = std::thread::spawn({
        let path = path.clone();
        move || {
            acquire(
                "backend",
                &path,
                Path::new("/waiter/worktree"),
                None,
                POLL,
                &mut |line| {
                    sent.send(line.to_owned()).unwrap();
                },
            )
            .unwrap()
        }
    });
    let line = received.recv().unwrap();
    let pid = std::process::id();
    assert!(
        line.starts_with(&format!(
            "backend gate: waiting for the native gate in /holder/worktree (pid {pid}, since 20"
        )),
        "{line}"
    );
    assert!(line.contains(&path.display().to_string()), "{line}");
    drop(holder);
    let lock = waiter.join().unwrap();
    assert!(received.try_recv().is_err());
    let record = std::fs::read_to_string(&path).unwrap();
    assert!(record.contains("\"gate\":\"backend\""), "{record}");
    drop(lock);
    assert!(!path.exists());
}

#[test]
fn a_lock_whose_holder_is_dead_is_taken_over_and_the_takeover_is_printed() {
    let (_dir, path) = scratch();
    let mut gone = Command::new("true").spawn().unwrap();
    let dead = gone.id();
    gone.wait().unwrap();
    std::fs::write(
        &path,
        format!(r#"{{"gate":"check","worktree":"/gone/worktree","pid":{dead},"since":"2026-12-06T08:00:00.000Z"}}"#),
    )
    .unwrap();
    let (lock, lines) = take("backend", &path, "/taker/worktree", None);
    assert_eq!(
        lines,
        [format!(
            "backend gate: took over the gate lock {} from the check gate in /gone/worktree (pid {dead}, since 2026-12-06T08:00:00.000Z), which is no longer running",
            path.display()
        )]
    );
    assert_eq!(recorded_pid(&path), u64::from(std::process::id()));
    drop(lock);
    assert!(!path.exists());
}

#[test]
fn a_gate_started_under_the_lock_holder_runs_at_once_and_leaves_the_lock_to_it() {
    let (_dir, path) = scratch();
    let (holder, _) = take("native", &path, "/holder/worktree", None);
    let pid = std::process::id().to_string();
    let (nested, lines) = take("backend", &path, "/nested/worktree", Some(&pid));
    assert_eq!(nested.holder(), std::process::id());
    assert!(
        lines[0].starts_with("backend gate: runs under the native gate in /holder/worktree"),
        "{}",
        lines[0]
    );
    drop(nested);
    assert!(path.exists());
    drop(holder);
    assert!(!path.exists());
}

#[test]
fn a_lock_file_that_is_not_a_gate_record_fails_with_its_path() {
    let (_dir, path) = scratch();
    std::fs::write(&path, "garbage").unwrap();
    let err = acquire("backend", &path, Path::new("/w"), None, POLL, &mut |_| {})
        .err()
        .unwrap();
    assert!(
        err.to_string().starts_with(&format!(
            "gate lock {} does not hold a gate record",
            path.display()
        )),
        "{err}"
    );
}

fn dead_pid() -> u32 {
    let mut gone = Command::new("true").spawn().unwrap();
    let pid = gone.id();
    gone.wait().unwrap();
    pid
}

fn dead_record(path: &Path) -> String {
    let text = format!(
        r#"{{"gate":"native","worktree":"/gone/worktree","pid":{},"since":"2026-12-06T08:00:00.000Z"}}"#,
        dead_pid()
    );
    std::fs::write(path, &text).unwrap();
    text
}

enum Event {
    Log(usize, String),
    Held(usize),
    Released(usize),
}

#[test]
fn several_gates_taking_over_one_dead_holder_leave_exactly_one_holder_and_the_others_wait_for_it() {
    const TAKERS: usize = 4;
    let (_dir, path) = scratch();
    dead_record(&path);
    let start = Arc::new(Barrier::new(TAKERS));
    let holders = Arc::new(AtomicUsize::new(0));
    let (events, received) = mpsc::channel();
    let mut releases = Vec::new();
    let threads: Vec<_> = (0..TAKERS)
        .map(|index| {
            let (release, released) = mpsc::channel::<()>();
            releases.push(release);
            let (path, start, holders, events) =
                (path.clone(), start.clone(), holders.clone(), events.clone());
            std::thread::spawn(move || {
                start.wait();
                let worktree = format!("/taker/{index}");
                let log_events = events.clone();
                let lock = acquire(
                    "backend",
                    &path,
                    Path::new(&worktree),
                    None,
                    POLL,
                    &mut |line| {
                        log_events.send(Event::Log(index, line.to_owned())).unwrap();
                    },
                )
                .unwrap();
                assert_eq!(
                    holders.fetch_add(1, Ordering::SeqCst),
                    0,
                    "two holders at once"
                );
                events.send(Event::Held(index)).unwrap();
                released.recv().unwrap();
                holders.fetch_sub(1, Ordering::SeqCst);
                drop(lock);
                events.send(Event::Released(index)).unwrap();
            })
        })
        .collect();
    let mut logs: Vec<Vec<String>> = vec![Vec::new(); TAKERS];
    let mut remaining: Vec<usize> = (0..TAKERS).collect();
    while !remaining.is_empty() {
        let mut holder = None;
        loop {
            let waiting_for = |logs: &[Vec<String>], other: usize, holder: usize| {
                logs[other].iter().any(|line| {
                    line.starts_with(&format!(
                        "backend gate: waiting for the backend gate in /taker/{holder} ("
                    ))
                })
            };
            if let Some(holder) = holder
                && remaining
                    .iter()
                    .filter(|&&other| other != holder)
                    .all(|&other| waiting_for(&logs, other, holder))
            {
                break;
            }
            match received.recv().unwrap() {
                Event::Log(index, line) => logs[index].push(line),
                Event::Held(index) => {
                    assert!(
                        holder.is_none(),
                        "taker {index} holds beside taker {holder:?}"
                    );
                    holder = Some(index);
                }
                Event::Released(index) => panic!("taker {index} released before it was asked to"),
            }
        }
        let holder = holder.unwrap();
        let record = std::fs::read_to_string(&path).unwrap();
        assert!(record.contains(&format!("/taker/{holder}")), "{record}");
        releases[holder].send(()).unwrap();
        loop {
            match received.recv().unwrap() {
                Event::Released(index) if index == holder => break,
                Event::Log(index, line) => logs[index].push(line),
                Event::Held(index) => panic!("taker {index} holds while taker {holder} still does"),
                Event::Released(index) => panic!("taker {index} released out of turn"),
            }
        }
        remaining.retain(|&index| index != holder);
    }
    for thread in threads {
        thread.join().unwrap();
    }
    let takeovers: Vec<_> = logs
        .iter()
        .flatten()
        .filter(|line| line.contains("took over"))
        .collect();
    assert_eq!(takeovers.len(), 1, "{takeovers:?}");
    assert!(!path.exists());
    assert_eq!(
        std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
        0
    );
}

#[test]
fn a_takeover_another_live_gate_has_claimed_is_left_to_it_and_the_waiting_gate_names_it_again_as_holder()
 {
    let (_dir, path) = scratch();
    let dead = dead_record(&path);
    let claim = takeover_claim(&path, &dead);
    let claimed = format!(
        r#"{{"gate":"check","worktree":"/claimer","pid":{},"since":"2026-12-06T09:00:00.000Z"}}"#,
        std::process::id()
    );
    std::fs::write(&claim, &claimed).unwrap();
    let (sent, received) = mpsc::channel();
    let waiter = std::thread::spawn({
        let path = path.clone();
        move || {
            acquire(
                "backend",
                &path,
                Path::new("/waiter"),
                None,
                POLL,
                &mut |line| {
                    sent.send(line.to_owned()).unwrap();
                },
            )
            .unwrap()
        }
    });
    let line = received.recv().unwrap();
    assert!(
        line.starts_with(&format!(
            "backend gate: waiting for the check gate in /claimer (pid {}, since 2026-12-06T09:00:00.000Z), which is taking over the gate lock",
            std::process::id()
        )),
        "{line}"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), dead);
    std::fs::write(&path, &claimed).unwrap();
    std::fs::remove_file(&claim).unwrap();
    let holder_line = received.recv().unwrap();
    assert!(
        holder_line.starts_with(&format!(
            "backend gate: waiting for the check gate in /claimer (pid {}, since 2026-12-06T09:00:00.000Z) to finish",
            std::process::id()
        )),
        "{holder_line}"
    );
    std::fs::remove_file(&path).unwrap();
    let lock = waiter.join().unwrap();
    assert!(std::fs::read_to_string(&path).unwrap().contains("/waiter"));
    drop(lock);
}

#[test]
fn a_takeover_claimed_by_a_gate_that_died_before_finishing_fails_with_both_files_to_delete() {
    let (_dir, path) = scratch();
    let dead = dead_record(&path);
    let claim = takeover_claim(&path, &dead);
    let gone = dead_pid();
    std::fs::write(
        &claim,
        format!(r#"{{"gate":"check","worktree":"/claimer","pid":{gone},"since":"2026-12-06T09:00:00.000Z"}}"#),
    )
    .unwrap();
    let err = acquire("backend", &path, Path::new("/w"), None, POLL, &mut |_| {})
        .err()
        .unwrap()
        .to_string();
    assert!(
        err.contains(&format!("pid {gone} claimed the takeover")),
        "{err}"
    );
    assert!(
        err.ends_with(&format!(
            "delete {} and {} once no gate is running",
            claim.display(),
            path.display()
        )),
        "{err}"
    );
}

#[test]
fn release_removes_only_this_process_s_own_record() {
    let (_dir, path) = scratch();
    let (lock, _) = take("backend", &path, "/mine", None);
    let other =
        r#"{"gate":"native","worktree":"/other","pid":1,"since":"2026-12-06T09:00:00.000Z"}"#;
    std::fs::write(&path, other).unwrap();
    drop(lock);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), other);
}
