use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use minicode_platform::process::{CommandSpec, ExitInfo, SupervisedTty, TTY_MODE};

use crate::support::sandbox::Sandbox;
use crate::support::{GONE_WITHIN, alive, fake_exe, gone_within, guard_exe, kill, parse_pids};

const WAIT: Duration = Duration::from_secs(10);

struct Terminal {
    master: std::fs::File,
    output: Arc<(Mutex<Vec<u8>>, Condvar)>,
}

impl Terminal {
    fn open() -> (Terminal, OwnedFd) {
        use rustix::fs::{Mode, OFlags};
        use rustix::io::FdFlags;
        use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};

        let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        rustix::io::fcntl_setfd(&master, FdFlags::CLOEXEC).unwrap();
        grantpt(&master).unwrap();
        unlockpt(&master).unwrap();
        let slave = rustix::fs::open(
            ptsname(&master, Vec::new()).unwrap().as_c_str(),
            OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .unwrap();
        let master = std::fs::File::from(master);
        let output = Arc::new((Mutex::new(Vec::new()), Condvar::new()));
        let mut reader = master.try_clone().unwrap();
        let sink = output.clone();
        std::thread::spawn(move || {
            let mut buffer = [0u8; 4096];
            while let Ok(read @ 1..) = reader.read(&mut buffer) {
                let (seen, changed) = &*sink;
                seen.lock().unwrap().extend_from_slice(&buffer[..read]);
                changed.notify_all();
            }
        });
        (Terminal { master, output }, slave)
    }

    fn write(&self, text: &str) {
        (&self.master).write_all(text.as_bytes()).unwrap();
    }

    fn line_from(&self, marker: &str) -> String {
        let (seen, changed) = &*self.output;
        let deadline = Instant::now() + WAIT;
        let mut seen = seen.lock().unwrap();
        loop {
            let text = String::from_utf8_lossy(&seen);
            let complete = text.rsplit_once('\n').map_or("", |(lines, _)| lines);
            if let Some(found) = complete
                .split(['\r', '\n'])
                .find_map(|line| line.find(marker).map(|at| &line[at..]))
            {
                return found.to_owned();
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "no line with {marker:?} in {text:?}");
            seen = changed.wait_timeout(seen, left).unwrap().0;
        }
    }

    fn ready(&self) {
        self.write("echo \"rea\"\"dy\"\n");
        self.line_from("ready");
    }

    fn foreground(&self) -> u32 {
        rustix::termios::tcgetpgrp(&self.master)
            .unwrap()
            .as_raw_nonzero()
            .get()
            .unsigned_abs()
    }

    fn foreground_named(&self, name: &str) -> u32 {
        let deadline = Instant::now() + WAIT;
        loop {
            let group = self.foreground();
            if ps(group, "comm").ends_with(name) {
                return group;
            }
            assert!(
                Instant::now() < deadline,
                "the foreground group {group} never became {name:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn child_named(parent: u32, name: &str) -> u32 {
    let deadline = Instant::now() + WAIT;
    loop {
        let output = std::process::Command::new("/bin/ps")
            .args(["-A", "-o", "pid=,ppid=,comm="])
            .output()
            .unwrap();
        let found = String::from_utf8_lossy(&output.stdout)
            .lines()
            .find_map(|line| {
                let mut fields = line.split_whitespace();
                let pid = fields.next()?.parse().ok()?;
                let ppid: u32 = fields.next()?.parse().ok()?;
                (ppid == parent && fields.next()?.ends_with(name)).then_some(pid)
            });
        if let Some(pid) = found {
            return pid;
        }
        assert!(Instant::now() < deadline, "{parent} never started {name:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn ps(pid: u32, field: &str) -> String {
    let output = std::process::Command::new("/bin/ps")
        .args(["-o", &format!("{field}="), "-p", &pid.to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn on_tty(slave: OwnedFd, sandbox: &Sandbox, program: &str, args: &[&str]) -> SupervisedTty {
    on_tty_with(slave, sandbox, program, args, &[])
}

fn on_tty_with(
    slave: OwnedFd,
    sandbox: &Sandbox,
    program: &str,
    args: &[&str],
    extra: &[(&str, &str)],
) -> SupervisedTty {
    let mut env = sandbox.env();
    env.0.insert(OsString::from("PS1"), OsString::from("$ "));
    for (key, value) in extra {
        env.0.insert(OsString::from(key), OsString::from(value));
    }
    let spec = CommandSpec {
        program: PathBuf::from(program),
        args: args.iter().map(OsString::from).collect(),
        cwd: sandbox.home().to_owned(),
        env,
    };
    minicode_platform::process::spawn_on_tty(spec, &crate::support::guard(), slave).unwrap()
}

fn shell(sandbox: &Sandbox) -> (Terminal, SupervisedTty) {
    shell_with(sandbox, &[])
}

fn shell_with(sandbox: &Sandbox, extra: &[(&str, &str)]) -> (Terminal, SupervisedTty) {
    let (terminal, slave) = Terminal::open();
    let shell = on_tty_with(slave, sandbox, "/bin/sh", &["-i"], extra);
    terminal.ready();
    (terminal, shell)
}

struct Answerer {
    ask: PathBuf,
    answer: PathBuf,
}

impl Answerer {
    fn new(sandbox: &Sandbox) -> Answerer {
        let answerer = Answerer {
            ask: sandbox.root().join("ask"),
            answer: sandbox.root().join("answer"),
        };
        for fifo in [&answerer.ask, &answerer.answer] {
            let status = std::process::Command::new("/usr/bin/mkfifo")
                .arg(fifo)
                .status()
                .unwrap();
            assert!(status.success(), "mkfifo {}: {status}", fifo.display());
        }
        answerer
    }

    fn command(&self) -> String {
        format!(
            "/bin/sh -c 'trap \"\" HUP; echo ar\"\"med; read _ < {}; echo alive > {}'",
            self.ask.display(),
            self.answer.display()
        )
    }

    fn answers(&self) -> bool {
        let (ask, answer) = (self.ask.clone(), self.answer.clone());
        let (sent, received) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let reply = std::fs::write(&ask, b"\n").and_then(|()| std::fs::read_to_string(&answer));
            let _ = sent.send(reply);
        });
        matches!(received.recv_timeout(WAIT), Ok(Ok(text)) if text == "alive\n")
    }
}

fn code(code: i32) -> ExitInfo {
    ExitInfo {
        code: Some(code),
        signal: None,
    }
}

#[tokio::test]
async fn a_shell_on_the_terminal_has_job_control() {
    let sandbox = Sandbox::new();
    let (terminal, mut shell) = shell(&sandbox);
    let guard = shell.identity().pid;
    terminal.write("/bin/sleep 30\n");
    let job = terminal.foreground_named("sleep");
    assert_ne!(job, shell.identity().pgid);
    terminal.write("\x03");
    assert!(gone_within(job, Duration::from_secs(2)), "^C left {job}");
    assert!(alive(guard), "the guard stopped on a keyboard interrupt");
    shell.hang_up().await;
}

#[tokio::test]
async fn hang_up_delivers_the_hangup_first_and_reports_the_shells_status() {
    let sandbox = Sandbox::new();
    let hup = sandbox.root().join("hup");
    let (terminal, mut shell) = shell(&sandbox);
    terminal.write(&format!(
        "trap 'echo hup > {}; exit 7' HUP\n/bin/sleep 300\n",
        hup.display()
    ));
    terminal.foreground_named("sleep");
    assert_eq!(shell.hang_up().await, code(7));
    assert_eq!(std::fs::read_to_string(&hup).unwrap().trim(), "hup");
}

#[tokio::test]
async fn hang_up_kills_a_setsid_descendant_that_ignores_hup_and_term() {
    let sandbox = Sandbox::new();
    let (terminal, mut shell) = shell(&sandbox);
    terminal.write(&format!(
        "{} proc tree --setsid --ignore-term --ignore-hup\n",
        fake_exe().display()
    ));
    let (tree, grandchild) = parse_pids(&terminal.line_from("pids "));
    shell.hang_up().await;
    let survivors: Vec<u32> = [tree, grandchild]
        .into_iter()
        .filter(|pid| !gone_within(*pid, GONE_WITHIN))
        .collect();
    kill(&survivors);
    assert!(survivors.is_empty(), "{survivors:?} survived the close");
}

#[test]
fn guard_on_a_terminal_stops_the_tree_when_its_parent_is_sigkilled() {
    use std::os::unix::process::ExitStatusExt;

    let sandbox = Sandbox::new();
    let output = sandbox
        .command(fake_exe())
        .args(["proc", "parent"])
        .arg(guard_exe())
        .arg("--tty")
        .output()
        .unwrap();
    assert_eq!(output.status.signal(), Some(9), "{output:?}");
    let (tree, grandchild) = parse_pids(String::from_utf8(output.stdout).unwrap().trim());
    let survivors: Vec<u32> = [tree, grandchild]
        .into_iter()
        .filter(|pid| !gone_within(*pid, GONE_WITHIN))
        .collect();
    kill(&survivors);
    assert!(survivors.is_empty(), "{survivors:?} survived the parent");
}

#[tokio::test]
async fn a_keyboard_interrupt_ends_only_the_program_and_the_guard_reports_it() {
    let sandbox = Sandbox::new();
    let (terminal, slave) = Terminal::open();
    let mut sleeper = on_tty(slave, &sandbox, "/bin/sleep", &["30"]);
    child_named(sleeper.identity().pid, "sleep");
    terminal.write("\x03");
    let exit = tokio::time::timeout(Duration::from_secs(2), sleeper.wait())
        .await
        .expect("^C didn't end the program");
    assert_eq!(exit, code(128 + libc::SIGINT));
}

#[tokio::test]
async fn a_keystroke_and_a_close_during_the_guards_start_are_handled() {
    let sandbox = Sandbox::new();
    let (terminal, slave) = Terminal::open();
    let mut sleeper = on_tty(slave, &sandbox, "/bin/sleep", &["30"]);
    terminal.write("\x03");
    let exit = sleeper.hang_up().await;
    assert!(
        [code(128 + libc::SIGHUP), code(128 + libc::SIGINT)].contains(&exit),
        "{exit:?}"
    );
}

#[tokio::test]
async fn a_guard_killed_from_outside_takes_its_group_down() {
    let sandbox = Sandbox::new();
    let (_terminal, slave) = Terminal::open();
    let mut sleeper = on_tty(slave, &sandbox, "/bin/sleep", &["30"]);
    let guard = sleeper.identity().pid;
    let program = child_named(guard, "sleep");
    kill(&[guard]);
    let exit = tokio::time::timeout(WAIT, sleeper.wait())
        .await
        .expect("wait never saw the guard's death");
    assert_eq!(exit.signal, Some(libc::SIGKILL), "{exit:?}");
    let survived = !gone_within(program, GONE_WITHIN);
    kill(&[program]);
    assert!(!survived, "the program outlived its killed guard");
}

#[test]
fn tty_mode_without_a_controlled_terminal_is_a_misuse() {
    use std::process::Stdio;

    let sandbox = Sandbox::new();
    let output = sandbox
        .command(guard_exe())
        .args(["guard", TTY_MODE, "--", "/bin/true"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(
            "tty mode needs the guard to control its terminal; the guard is started only by \
             platform::process::spawn_on_tty"
        ),
        "{stderr}"
    );
}

#[tokio::test]
async fn a_plain_exit_keeps_background_jobs() {
    let sandbox = Sandbox::new();
    let pause = sandbox.root().join("pause");
    let (terminal, mut shell) = shell_with(
        &sandbox,
        &[(
            "MINICODE_TEST_PAUSE",
            "guard.track.before,guard.track.after",
        )],
    );
    let job = Answerer::new(&sandbox);
    crate::support::wait_for_file(&pause.join("guard.track.before.reached"));
    terminal.write(&format!("{} &\n", job.command()));
    terminal.line_from("armed");
    std::fs::write(pause.join("guard.track.before.release"), b"").unwrap();
    crate::support::wait_for_file(&pause.join("guard.track.after.reached"));
    std::fs::write(pause.join("guard.track.after.release"), b"").unwrap();
    terminal.write("exit 3\n");
    let exit = tokio::time::timeout(WAIT, shell.wait()).await.unwrap();
    assert_eq!(exit, code(3));
    assert!(job.answers(), "a plain exit killed a background job");
}

#[tokio::test]
async fn a_plain_exit_keeps_a_job_in_the_guards_group() {
    let sandbox = Sandbox::new();
    let (terminal, slave) = Terminal::open();
    let job = Answerer::new(&sandbox);
    let script = format!("{} & read _; exit 3", job.command());
    let mut program = on_tty(slave, &sandbox, "/bin/sh", &["-c", &script]);
    terminal.line_from("armed");
    terminal.write("\n");
    let exit = tokio::time::timeout(WAIT, program.wait()).await.unwrap();
    assert_eq!(exit, code(3));
    assert!(
        job.answers(),
        "the job in the guard's group died with a plain exit"
    );
}

#[tokio::test]
async fn the_status_after_a_forced_kill_is_the_shells() {
    let sandbox = Sandbox::new();
    let (terminal, mut shell) = shell(&sandbox);
    terminal.write("trap '' HUP TERM\n/bin/sleep 300\n");
    terminal.foreground_named("sleep");
    let started = Instant::now();
    let exit = shell.hang_up().await;
    assert!(
        started.elapsed() < GONE_WITHIN,
        "hang_up took {:?}",
        started.elapsed()
    );
    assert_eq!(exit, code(128 + libc::SIGKILL));
}
