use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use bytes::Bytes;
use minicode_platform::pty::{InputRefused, PtyEvents, PtyHandle, PtyPair, PtySize, PtySlave};
use rustix::process::{Pid, Signal, WaitOptions};
use rustix::termios::OptionalActions;

use crate::support::sandbox::Sandbox;

const SIZE: PtySize = PtySize { cols: 80, rows: 24 };
const MIB: usize = 1024 * 1024;
const WAIT: Duration = Duration::from_secs(10);
const PAUSE: &str = "pty.actor.before_controls";
const PROBE: &str = "MINICODE_PTY_PROBE";

#[test]
fn input_written_while_the_reader_is_stopped_arrives_whole_and_in_order() {
    let _serial = serial();
    let sandbox = Sandbox::new();
    let PtyPair { master, slave } = minicode_platform::pty::open(SIZE).unwrap();
    let recorder = Recorder::new();
    let pty = master.start("partial", recorder.events()).unwrap();
    let mut cat = spawn_on(&slave, &sandbox, "/bin/cat", &[]);
    stop(&cat);

    let input = numbered(3 * MIB);
    for chunk in input.chunks(64 * 1024) {
        pty.write(Bytes::copy_from_slice(chunk)).unwrap();
    }
    assert!(
        pty.pending_input_bytes() > 0,
        "the kernel took all of the input"
    );

    signal(&cat, Signal::CONT);
    let seen = recorder.wait_until("cat echoed every byte", |seen| {
        seen.output.len() >= input.len()
    });
    assert_same(&seen.output, &input);
    drop(seen);
    assert_eq!(pty.pending_input_bytes(), 0);

    end(&mut cat, &pty);
}

#[test]
fn a_write_past_the_budget_is_refused_whole() {
    if !in_probe() {
        return run_paused("a_write_past_the_budget_is_refused_whole");
    }
    let root = test_root();
    let sandbox = Sandbox::new();
    let PtyPair { master, slave } = minicode_platform::pty::open(SIZE).unwrap();
    let recorder = Recorder::new();
    let pty = master.start("admission", recorder.events()).unwrap();
    wait_for_pause(&root);
    let mut cat = spawn_on(&slave, &sandbox, "/bin/cat", &[]);
    stop(&cat);

    let first = numbered(3 * MIB);
    pty.write(Bytes::from(first.clone())).unwrap();
    let refused = pty.write(Bytes::from(vec![0xFF; 2 * MIB])).unwrap_err();
    let InputRefused::Full(limit) = refused else {
        panic!("expected Full, got {refused:?}");
    };
    assert_eq!(
        (limit.name, limit.limit, limit.actual),
        ("terminal_input_pending_bytes", 4_194_304, 5_242_880)
    );
    assert_eq!(
        refused.to_string(),
        "terminal_input_pending_bytes=4194304, asked for 5242880"
    );
    assert_eq!(pty.pending_input_bytes(), 3 * MIB);

    let sentinel = b"\xFE-end";
    pty.write(Bytes::from_static(sentinel)).unwrap();
    release_pause(&root);
    signal(&cat, Signal::CONT);
    let seen = recorder.wait_until("cat echoed the sentinel", |seen| {
        seen.output.ends_with(sentinel)
    });
    let mut expected = first;
    expected.extend_from_slice(sentinel);
    assert_same(&seen.output, &expected);
    drop(seen);

    end(&mut cat, &pty);
}

#[test]
fn a_burst_of_resizes_applies_only_the_last() {
    if !in_probe() {
        return run_paused("a_burst_of_resizes_applies_only_the_last");
    }
    let root = test_root();
    let PtyPair { master, slave } = minicode_platform::pty::open(SIZE).unwrap();
    let recorder = Recorder::new();
    let pty = master.start("resize", recorder.events()).unwrap();
    wait_for_pause(&root);

    let before = pty.resizes_applied();
    for i in 0..100 {
        drop(pty.resize(PtySize {
            cols: 100 + i,
            rows: 30 + i % 20,
        }));
    }
    assert_eq!(
        pty.size(),
        PtySize {
            cols: 199,
            rows: 49
        }
    );
    release_pause(&root);
    let deadline = Instant::now() + WAIT;
    while pty.resizes_applied() == before {
        assert!(Instant::now() < deadline, "no resize was applied");
        std::thread::sleep(Duration::from_millis(10));
    }

    let stty = Command::new("/bin/stty")
        .arg("size")
        .env_clear()
        .stdin(Stdio::from(slave.open_fd().unwrap()))
        .output()
        .unwrap();
    assert!(stty.status.success(), "{stty:?}");
    assert_eq!(String::from_utf8_lossy(&stty.stdout), "49 199\n");
    assert_eq!(pty.resizes_applied(), before + 1);
    pty.shutdown();
}

#[test]
fn closed_comes_once_after_the_last_output() {
    let _serial = serial();
    let sandbox = Sandbox::new();
    let PtyPair { master, slave } = minicode_platform::pty::open(SIZE).unwrap();
    let recorder = Recorder::new();
    let pty = master.start("exit", recorder.events()).unwrap();
    let mut sh = spawn_on(&slave, &sandbox, "/bin/sh", &["-c", "printf done; exit 0"]);
    drop(slave);
    assert!(sh.wait().unwrap().success());

    let seen = recorder.wait_until("closed", |seen| !seen.closed.is_empty());
    assert_eq!(seen.closed, [None]);
    assert!(
        seen.output.windows(4).any(|window| window == b"done"),
        "output before closed: {:?}",
        String::from_utf8_lossy(&seen.output)
    );
    assert!(!seen.output_after_closed);
    drop(seen);

    assert_eq!(
        pty.write(Bytes::from_static(b"x")),
        Err(InputRefused::Closed)
    );
    pty.shutdown();
    assert_eq!(recorder.seen().closed.len(), 1);
}

#[test]
fn no_foreground_group_is_none() {
    let _serial = serial();
    let PtyPair { master, slave } = minicode_platform::pty::open(SIZE).unwrap();
    let pty = master
        .start("foreground", Recorder::new().events())
        .unwrap();
    assert_eq!(pty.foreground_pgid(), None);
    pty.shutdown();
    assert_eq!(pty.foreground_pgid(), None);
    drop(slave);
}

#[test]
fn opening_and_shutting_down_ptys_leaks_no_descriptor() {
    let _serial = serial();
    let cycle = || {
        let PtyPair { master, slave } = minicode_platform::pty::open(SIZE).unwrap();
        drop(slave.open_fd().unwrap());
        let recorder = Recorder::new();
        let pty = master.start("fds", recorder.events()).unwrap();
        pty.shutdown();
        assert_eq!(recorder.seen().closed, [None]);
    };
    cycle();
    let before = open_descriptors();
    for _ in 0..50 {
        cycle();
    }
    assert_eq!(open_descriptors(), before);
}

#[test]
fn an_exited_pty_holds_no_descriptor_while_its_handle_lives() {
    let _serial = serial();
    let sandbox = Sandbox::new();
    let before = open_descriptors();
    let PtyPair { master, slave } = minicode_platform::pty::open(SIZE).unwrap();
    let recorder = Recorder::new();
    let pty = master.start("exited", recorder.events()).unwrap();
    let mut sh = spawn_on(&slave, &sandbox, "/bin/sh", &["-c", "exit 0"]);
    drop(slave);
    assert!(sh.wait().unwrap().success());
    drop(recorder.wait_until("closed", |seen| !seen.closed.is_empty()));
    assert_eq!(open_descriptors(), before);
    pty.shutdown();
}

fn serial() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
struct Seen {
    output: Vec<u8>,
    closed: Vec<Option<String>>,
    output_after_closed: bool,
}

struct Recorder {
    seen: Mutex<Seen>,
    changed: Condvar,
}

impl Recorder {
    fn new() -> Arc<Recorder> {
        Arc::new(Recorder {
            seen: Mutex::new(Seen::default()),
            changed: Condvar::new(),
        })
    }

    fn events(self: &Arc<Recorder>) -> PtyEvents {
        let output = Arc::clone(self);
        let closed = Arc::clone(self);
        PtyEvents {
            output: Box::new(move |bytes| {
                let mut seen = output.seen();
                let after_closed = !seen.closed.is_empty();
                seen.output_after_closed |= after_closed;
                seen.output.extend_from_slice(bytes);
                output.changed.notify_all();
            }),
            closed: Box::new(move |error| {
                closed
                    .seen()
                    .closed
                    .push(error.map(|error| error.to_string()));
                closed.changed.notify_all();
            }),
        }
    }

    fn seen(&self) -> MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait_until(&self, what: &str, done: impl Fn(&Seen) -> bool) -> MutexGuard<'_, Seen> {
        let deadline = Instant::now() + WAIT;
        let mut seen = self.seen();
        while !done(&seen) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(
                !left.is_zero(),
                "timed out waiting until {what}: {} output bytes, closed {:?}",
                seen.output.len(),
                seen.closed
            );
            seen = self
                .changed
                .wait_timeout(seen, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        seen
    }
}

fn spawn_on(slave: &PtySlave, sandbox: &Sandbox, program: &str, args: &[&str]) -> Child {
    let tty = slave.open_fd().unwrap();
    let mut termios = rustix::termios::tcgetattr(&tty).unwrap();
    termios.make_raw();
    rustix::termios::tcsetattr(&tty, OptionalActions::Now, &termios).unwrap();
    sandbox
        .command(program)
        .args(args)
        .stdin(Stdio::from(tty.try_clone().unwrap()))
        .stdout(Stdio::from(tty.try_clone().unwrap()))
        .stderr(Stdio::from(tty))
        .spawn()
        .unwrap()
}

fn signal(child: &Child, signal: Signal) {
    rustix::process::kill_process(Pid::from_child(child), signal).unwrap();
}

fn stop(child: &Child) {
    signal(child, Signal::STOP);
    let pid = Pid::from_child(child);
    loop {
        let status = rustix::process::waitpid(Some(pid), WaitOptions::UNTRACED).unwrap();
        if status.is_some_and(|(_, status)| status.stopped()) {
            return;
        }
    }
}

fn end(child: &mut Child, pty: &PtyHandle) {
    child.kill().unwrap();
    child.wait().unwrap();
    pty.shutdown();
}

fn numbered(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i % 251) as u8).collect()
}

fn assert_same(actual: &[u8], expected: &[u8]) {
    let first_difference = actual.iter().zip(expected).position(|(a, e)| a != e);
    assert!(
        actual.len() == expected.len() && first_difference.is_none(),
        "output differs: {} bytes against {} expected, first difference at {first_difference:?}",
        actual.len(),
        expected.len()
    );
}

fn open_descriptors() -> usize {
    fs::read_dir("/dev/fd").unwrap().count()
}

fn in_probe() -> bool {
    std::env::var_os(PROBE).is_some()
}

fn run_paused(test: &str) {
    let _serial = serial();
    crate::support::pause::run_alone(module_path!(), PROBE, test, PAUSE);
}

fn test_root() -> PathBuf {
    PathBuf::from(std::env::var_os("MINICODE_TEST_ROOT").unwrap())
}

fn wait_for_pause(root: &Path) {
    let reached = root.join("pause").join(format!("{PAUSE}.reached"));
    let deadline = Instant::now() + WAIT;
    while !reached.exists() {
        assert!(Instant::now() < deadline, "the actor never reached {PAUSE}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn release_pause(root: &Path) {
    fs::write(root.join("pause").join(format!("{PAUSE}.release")), b"").unwrap();
}
