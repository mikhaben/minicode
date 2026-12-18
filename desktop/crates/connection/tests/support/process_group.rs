use std::io::{BufRead, BufReader, Read};
use std::os::unix::process::CommandExt;
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

pub const STOP_GRACE: Duration = Duration::from_secs(5);
pub const KILL_WAIT: Duration = Duration::from_secs(2);
pub const POLL: Duration = Duration::from_millis(20);
const ORPHAN_POLL: Duration = Duration::from_millis(200);
const EX_SOFTWARE: i32 = 70;

pub struct ProcessGroup {
    leader: Child,
    lifeline: Option<ChildStdin>,
    settle: Duration,
}

pub struct Output {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl ProcessGroup {
    pub fn spawn(command: &mut Command) -> std::io::Result<ProcessGroup> {
        exit_when_orphaned();
        let mut leader = command.stdin(Stdio::piped()).process_group(0).spawn()?;
        let lifeline = leader.stdin.take();
        Ok(ProcessGroup {
            leader,
            lifeline,
            settle: Duration::ZERO,
        })
    }

    pub fn with_settle(mut self, settle: Duration) -> ProcessGroup {
        self.settle = settle;
        self
    }

    pub fn lifeline(&mut self) -> &mut ChildStdin {
        self.lifeline
            .as_mut()
            .expect("the lifeline stays open until the process group stops")
    }

    pub fn lines(&mut self, prefix: &'static str) -> Receiver<String> {
        let stdout = self.stdout();
        let (sender, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                match line.strip_prefix(prefix) {
                    Some(said) => {
                        if sender.send(said.to_owned()).is_err() {
                            return;
                        }
                    }
                    None => eprintln!("{line}"),
                }
            }
        });
        lines
    }

    pub fn line(&mut self, lines: &Receiver<String>, wait: Duration) -> Result<String, String> {
        let deadline = Instant::now() + wait;
        loop {
            match lines.recv_timeout(POLL) {
                Ok(line) => return Ok(line),
                Err(RecvTimeoutError::Disconnected) => std::thread::sleep(POLL),
                Err(RecvTimeoutError::Timeout) => {}
            }
            if let Some(status) = self.leader_exited() {
                return Err(format!("exited ({status})"));
            }
            if Instant::now() >= deadline {
                return Err(format!("said nothing within {wait:?}"));
            }
        }
    }

    pub fn output_within(command: &mut Command, wait: Duration) -> Result<Output, String> {
        let mut group = ProcessGroup::spawn(command.stdout(Stdio::piped()).stderr(Stdio::piped()))
            .map_err(|error| format!("cannot start {command:?}: {error}"))?;
        let collect = |pipe: Option<Box<dyn Read + Send>>| {
            std::thread::spawn(move || {
                let mut bytes = Vec::new();
                if let Some(mut pipe) = pipe {
                    let _ = pipe.read_to_end(&mut bytes);
                }
                bytes
            })
        };
        let stdout = collect(group.leader.stdout.take().map(|pipe| Box::new(pipe) as _));
        let stderr = collect(group.leader.stderr.take().map(|pipe| Box::new(pipe) as _));
        let deadline = Instant::now() + wait;
        let status = loop {
            if let Some(status) = group.leader_exited() {
                break status;
            }
            if Instant::now() >= deadline {
                group.stop()?;
                return Err(format!("{command:?} did not finish within {wait:?}"));
            }
            std::thread::sleep(POLL);
        };
        group.stop()?;
        Ok(Output {
            status,
            stdout: stdout.join().unwrap_or_default(),
            stderr: stderr.join().unwrap_or_default(),
        })
    }

    pub fn id(&self) -> u32 {
        self.leader.id()
    }

    pub fn stdout(&mut self) -> ChildStdout {
        self.leader
            .stdout
            .take()
            .expect("the process group's leader was spawned with a piped stdout")
    }

    pub fn leader_exited(&mut self) -> Option<ExitStatus> {
        self.leader.try_wait().ok().flatten()
    }

    fn gone_within(&mut self, wait: Duration) -> bool {
        let deadline = Instant::now() + wait;
        loop {
            if self.leader_exited().is_some() && !alive(self.id()) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(POLL);
        }
    }

    pub fn stop(&mut self) -> Result<(), String> {
        drop(self.lifeline.take());
        if self.gone_within(self.settle) {
            return Ok(());
        }
        signal(self.id(), "TERM");
        if self.gone_within(STOP_GRACE) {
            return Ok(());
        }
        signal(self.id(), "KILL");
        if self.gone_within(KILL_WAIT) {
            return Ok(());
        }
        Err(format!(
            "process group {} still runs after closing its stdin, settle={:?}, SIGTERM, STOP_GRACE={STOP_GRACE:?}, then SIGKILL, KILL_WAIT={KILL_WAIT:?}; left:\n{}",
            self.id(),
            self.settle,
            members(self.id())
        ))
    }
}

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        if let Err(left) = self.stop() {
            if std::thread::panicking() {
                eprintln!("{left}");
            } else {
                panic!("{left}");
            }
        }
    }
}

fn exit_when_orphaned() {
    static WATCH: OnceLock<()> = OnceLock::new();
    WATCH.get_or_init(|| {
        let runner = std::os::unix::process::parent_id();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(ORPHAN_POLL);
                if std::os::unix::process::parent_id() != runner {
                    eprintln!(
                        "the test runner (pid {runner}) is gone, so this test process {} exits; its mock servers see their stdin close and stop",
                        std::process::id()
                    );
                    std::process::exit(EX_SOFTWARE);
                }
            }
        });
    });
}

pub fn alive(group: u32) -> bool {
    Command::new("kill")
        .args(["-0", "--", &format!("-{group}")])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

pub fn signal(group: u32, name: &str) {
    let _ = Command::new("kill")
        .args([&format!("-{name}"), "--", &format!("-{group}")])
        .stderr(Stdio::null())
        .status();
}

pub fn members(group: u32) -> String {
    let table = Command::new("ps")
        .args(["-axo", "pid=,ppid=,pgid=,command="])
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        .unwrap_or_else(|error| format!("ps failed: {error}"));
    table
        .lines()
        .filter(|line| line.split_whitespace().nth(2) == Some(group.to_string().as_str()))
        .collect::<Vec<_>>()
        .join("\n")
}
