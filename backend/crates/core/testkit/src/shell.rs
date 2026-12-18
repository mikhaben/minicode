use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use tokio::signal::unix::{Signal, SignalKind, signal};
use tokio::sync::mpsc;

use minicode_kernel::testing;

pub const LOG_ENV: &str = "MINICODE_FAKE_SHELL_LOG";

pub const PS_TABLE_ENV: &str = "MINICODE_FAKE_PS_TABLE";

const LIFETIME: Duration = Duration::from_secs(30);

const READ_BYTES: usize = 64 * 1024;

const DRAIN_STEP_BYTES: usize = 256 * 1024;

pub fn run() -> i32 {
    if !testing::test_mode() {
        eprintln!("fake-shell runs only in test mode");
        return 2;
    }
    let stdin = std::io::stdin();
    if let Ok(mut termios) = rustix::termios::tcgetattr(&stdin) {
        termios.make_raw();
        let _ = rustix::termios::tcsetattr(&stdin, rustix::termios::OptionalActions::Now, &termios);
    }
    std::thread::spawn(|| {
        std::thread::sleep(LIFETIME);
        std::process::exit(0)
    });
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("fake-shell: runtime: {error}");
            return 2;
        }
    };
    runtime.block_on(shell())
}

pub fn job() -> i32 {
    std::thread::sleep(LIFETIME);
    0
}

pub fn spew() -> i32 {
    if !testing::test_mode() {
        eprintln!("the fake spew job runs only in test mode");
        return 2;
    }
    std::thread::spawn(|| {
        std::thread::sleep(LIFETIME);
        std::process::exit(0)
    });
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("fake spew: runtime: {error}");
            return 2;
        }
    };
    runtime.block_on(async {
        let _hangup = signal(SignalKind::hangup());
        let chunk = vec![b's'; READ_BYTES];
        let mut stdout = std::io::stdout().lock();
        while stdout
            .write_all(&chunk)
            .and_then(|()| stdout.flush())
            .is_ok()
        {}
        0
    })
}

pub fn ps(args: &[OsString]) -> i32 {
    if !testing::test_mode() {
        eprintln!("the fake ps runs only in test mode");
        return 2;
    }
    let words: Vec<String> = args
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let ["-o", "args=", "-p", pid] = words[..] else {
        eprintln!("usage: ps -o args= -p <pid>");
        return 2;
    };
    let table = std::env::var_os(PS_TABLE_ENV)
        .inspect(|path| {
            if let Err(error) = testing::require_contained(Path::new(path)) {
                fail(&error.to_string());
            }
        })
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default();
    let found = table.lines().rev().find_map(|line| {
        line.split_once(' ')
            .filter(|(listed, _)| *listed == pid)
            .map(|(_, label)| label.to_owned())
    });
    match found {
        Some(label) => {
            let mut stdout = std::io::stdout().lock();
            let _ = writeln!(stdout, "{label}");
            0
        }
        None => 1,
    }
}

fn log(line: &str) {
    if let Some(path) = std::env::var_os(LOG_ENV) {
        append(Path::new(&path), line);
    }
}

fn append(path: &Path, record: &str) {
    if let Err(error) = testing::require_contained(path) {
        fail(&error.to_string());
    }
    let line = format!("{record}\n");
    let written = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut file| file.write(line.as_bytes()));
    match written {
        Ok(count) if count == line.len() => {}
        Ok(count) => fail(&format!(
            "wrote {count} of {} bytes of {record:?} to {}",
            line.len(),
            path.display()
        )),
        Err(error) => fail(&format!(
            "cannot append {record:?} to {}: {error}",
            path.display()
        )),
    }
}

#[allow(
    clippy::zombie_processes,
    reason = "the job outlives the shell on purpose, as a background job does"
)]
fn spew_in_background() {
    use std::os::unix::process::CommandExt;
    let started = std::env::current_exe().and_then(|exe| {
        std::process::Command::new(exe)
            .args(["proc", "spew"])
            .process_group(0)
            .spawn()
    });
    match started {
        Ok(job) => log(&format!("spew {}", job.id())),
        Err(error) => fail(&format!("cannot start the spew job: {error}")),
    }
}

fn fail(message: &str) -> ! {
    eprintln!("fake-shell: {message}");
    std::process::exit(2)
}

fn write(bytes: &[u8]) {
    let mut stdout = std::io::stdout().lock();
    let _ = stdout.write_all(bytes);
    let _ = stdout.flush();
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hold {
    Reading,
    Next,
    Armed,
    Held,
}

struct Shell {
    hup: Signal,
    term: Signal,
    usr1: Signal,
    permits: std::sync::mpsc::Sender<()>,
    line: Vec<u8>,
    consumed: usize,
    ignore: bool,
    hold: Hold,
    drain: Option<Drain>,
}

struct Drain {
    since: std::time::Instant,
    bytes: usize,
    reads: usize,
    logged: usize,
}

impl Drain {
    fn record(&mut self, read: usize) {
        self.bytes += read;
        self.reads += 1;
        if self.bytes >= self.logged + DRAIN_STEP_BYTES {
            self.logged = self.bytes - self.bytes % DRAIN_STEP_BYTES;
            log(&format!("drain {}", self.figures()));
        }
    }

    fn figures(&self) -> String {
        format!(
            "{} {} {}",
            self.bytes,
            self.reads,
            self.since.elapsed().as_millis()
        )
    }
}

const EOF_SIGNAL_WAIT: std::time::Duration = std::time::Duration::from_millis(500);

async fn shell() -> i32 {
    let signals = (
        signal(SignalKind::hangup()),
        signal(SignalKind::terminate()),
        signal(SignalKind::user_defined1()),
    );
    let (Ok(hup), Ok(term), Ok(usr1)) = signals else {
        eprintln!("fake-shell: cannot handle signals");
        return 2;
    };
    let (chunks_tx, mut chunks) = mpsc::unbounded_channel();
    let (permits, permitted) = std::sync::mpsc::channel();
    std::thread::spawn(move || read_terminal(&chunks_tx, &permitted));
    log(&format!(
        "started {} {}",
        std::process::id(),
        rustix::process::getpgrp().as_raw_pid()
    ));
    let mut shell = Shell {
        hup,
        term,
        usr1,
        permits,
        line: Vec::new(),
        consumed: 0,
        ignore: false,
        hold: Hold::Reading,
        drain: None,
    };
    let mut eof = false;
    loop {
        tokio::select! {
            biased;
            _ = shell.hup.recv() => {
                if let Some(code) = shell.signal("HUP", 1) {
                    return code;
                }
            }
            _ = shell.term.recv() => {
                if let Some(code) = shell.signal("TERM", 15) {
                    return code;
                }
            }
            _ = shell.usr1.recv() => shell.resume(),
            chunk = chunks.recv(), if !eof => match chunk {
                Some(chunk) => {
                    if let Some(code) = shell.input(&chunk).await {
                        return code;
                    }
                }
                None => {
                    log("eof");
                    if !shell.ignore {
                        return match tokio::time::timeout(EOF_SIGNAL_WAIT, shell.hup.recv()).await {
                            Ok(_) => shell.signal("HUP", 1).unwrap_or(0),
                            Err(_) => 0,
                        };
                    }
                    eof = true;
                }
            },
        }
    }
}

fn read_terminal(chunks: &mpsc::UnboundedSender<Vec<u8>>, permits: &std::sync::mpsc::Receiver<()>) {
    let mut stdin = std::io::stdin().lock();
    let mut buffer = vec![0; READ_BYTES];
    loop {
        match stdin.read(&mut buffer) {
            Ok(0) => return,
            Ok(read) => {
                if chunks.send(buffer[..read].to_vec()).is_err() || permits.recv().is_err() {
                    return;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

impl Shell {
    fn signal(&self, name: &str, number: i32) -> Option<i32> {
        log(&format!("signal {name}"));
        (!self.ignore).then_some(128 + number)
    }

    fn resume(&mut self) {
        if self.hold == Hold::Held {
            self.hold = Hold::Reading;
            log("resumed");
            self.drain = Some(Drain {
                since: std::time::Instant::now(),
                bytes: 0,
                reads: 0,
                logged: 0,
            });
            let _ = self.permits.send(());
        }
    }

    async fn input(&mut self, chunk: &[u8]) -> Option<i32> {
        if self.hold == Hold::Armed {
            self.hold = Hold::Held;
            log(&format!("held {}", chunk.len()));
        }
        if let Some(drain) = &mut self.drain {
            drain.record(chunk.len());
        }
        for byte in chunk {
            if matches!(byte, b'\n' | b'\r') {
                let line = std::mem::take(&mut self.line);
                let start = self.consumed;
                self.consumed += line.len() + 1;
                if !line.is_empty()
                    && let Some(code) = self.command(&line, start).await
                {
                    return Some(code);
                }
            } else {
                self.line.push(*byte);
            }
        }
        match self.hold {
            Hold::Reading => {
                let _ = self.permits.send(());
            }
            Hold::Next => {
                self.hold = Hold::Armed;
                let _ = self.permits.send(());
            }
            Hold::Armed | Hold::Held => {}
        }
        None
    }

    async fn command(&mut self, line: &[u8], start: usize) -> Option<i32> {
        let text = String::from_utf8_lossy(line).into_owned();
        let (word, rest) = text.split_once(' ').unwrap_or((text.as_str(), ""));
        match word {
            "echo" => write(format!("{rest}\n").as_bytes()),
            "size" => match rustix::termios::tcgetwinsize(std::io::stdin()) {
                Ok(size) => write(format!("{}x{}\n", size.ws_col, size.ws_row).as_bytes()),
                Err(error) => log(&format!("size failed: {error}")),
            },
            "query" => {
                let query: &[u8] = match rest {
                    "cpr" => b"\x1b[6n",
                    "da" => b"\x1b[c",
                    "color" => b"\x1b]11;?\x07",
                    _ => b"",
                };
                write(&[b"<".as_slice(), query, b">\n".as_slice()].concat());
            }
            "flood" => {
                let count: usize = rest.parse().unwrap_or(0);
                let pattern: Vec<u8> = (0..count).map(|i| b'a' + (i % 26) as u8).collect();
                write(&pattern);
                log(&format!("flood-end {count}"));
            }
            "count" => {
                if let Some(drain) = &self.drain {
                    log(&format!("drain-count {start} {}", drain.figures()));
                }
                write(format!("count {start}\n").as_bytes());
            }
            "hold" => {
                self.hold = Hold::Next;
                log("holding");
            }
            "ignore-hup-term" => {
                self.ignore = true;
                log("ignoring");
            }
            "run" => return self.job(rest).await,
            "spew" => spew_in_background(),
            "exit" => {
                let code = rest.parse().unwrap_or(0);
                log(&format!("exit {code}"));
                return Some(code);
            }
            _ => log(&format!("unknown {}", text.len())),
        }
        None
    }

    async fn job(&mut self, label: &str) -> Option<i32> {
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(error) => {
                log(&format!("job failed: {error}"));
                return None;
            }
        };
        let program = label.split_whitespace().next().unwrap_or(label);
        let mut child = match tokio::process::Command::new(exe)
            .arg0(program)
            .args(["proc", "fg-job"])
            .process_group(0)
            .spawn()
        {
            Ok(child) => child,
            Err(error) => {
                log(&format!("job failed: {error}"));
                return None;
            }
        };
        let pid = child.id()?;
        if let Some(path) = std::env::var_os(PS_TABLE_ENV) {
            append(Path::new(&path), &format!("{pid} {label}"));
        }
        if let Some(group) = i32::try_from(pid)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
        {
            let _ = rustix::termios::tcsetpgrp(std::io::stdin(), group);
        }
        log(&format!("job {pid}"));
        loop {
            tokio::select! {
                biased;
                _ = self.hup.recv() => {
                    if let Some(code) = self.signal("HUP", 1) {
                        return Some(code);
                    }
                }
                _ = self.term.recv() => {
                    if let Some(code) = self.signal("TERM", 15) {
                        return Some(code);
                    }
                }
                _ = child.wait() => {
                    log("job-end");
                    return None;
                }
            }
        }
    }
}
