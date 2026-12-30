use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, ExitStatus};

use super::relay::CommandOutput;

pub const HELD_ARG: &str = "__held";
pub const JOB_ID_ENV: &str = "MINICODE_JOB_ID";
const RELEASE_BYTE: u8 = b'G';

pub struct HeldChild {
    child: Child,
    release: Option<io::PipeWriter>,
    pid: u32,
    started_at: String,
}

impl HeldChild {
    pub fn spawn(cli_exe: &Path, job_id: &str, command: &[OsString]) -> io::Result<HeldChild> {
        HeldChild::spawn_with_output(cli_exe, job_id, command, None)
    }

    pub fn spawn_with_output(
        cli_exe: &Path,
        job_id: &str,
        command: &[OsString],
        output: Option<CommandOutput>,
    ) -> io::Result<HeldChild> {
        let (reader, writer) = io::pipe()?;
        let reader_fd = reader.as_raw_fd();
        let mut cmd = Command::new(cli_exe);
        cmd.arg(HELD_ARG)
            .arg(reader_fd.to_string())
            .arg("--")
            .args(command)
            .env(JOB_ID_ENV, job_id);
        if let Some(output) = output {
            cmd.stdout(output.stdout).stderr(output.stderr);
        }
        unsafe {
            cmd.pre_exec(move || {
                let flags = libc::fcntl(reader_fd, libc::F_GETFD);
                if flags == -1 {
                    return Err(io::Error::last_os_error());
                }
                if libc::fcntl(reader_fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = cmd.spawn()?;
        drop(reader);
        let pid = child.id();
        let started_at = super::try_started_at(pid)?.unwrap_or_else(|| format!("pid-{pid}"));
        Ok(HeldChild {
            child,
            release: Some(writer),
            pid,
            started_at,
        })
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn started_at(&self) -> &str {
        &self.started_at
    }

    pub fn release(&mut self) -> io::Result<()> {
        if let Some(mut writer) = self.release.take() {
            writer.write_all(&[RELEASE_BYTE])?;
            writer.flush()?;
        }
        Ok(())
    }

    pub fn abort(&mut self) {
        let _ = self.release.take();
        let _ = self.child.wait();
    }

    pub fn signal(&self, sig: i32) {
        let Ok(pid) = libc::pid_t::try_from(self.pid) else {
            return;
        };
        if pid > 0 {
            let _ = unsafe { libc::kill(pid, sig) };
        }
    }

    pub fn into_child(mut self) -> Child {
        let _ = self.release.take();
        self.child
    }

    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        self.child.wait()
    }
}

pub fn send_pid_signal(pid: libc::pid_t, sig: i32) {
    if pid > 0 {
        let _ = unsafe { libc::kill(pid, sig) };
    }
}

pub fn send_group_signal(pgid: libc::pid_t, sig: i32) {
    if pgid > 0 {
        let _ = unsafe { libc::kill(-pgid, sig) };
    }
}

pub struct ChildTree {
    tree: super::unix::Tree,
}

impl ChildTree {
    pub fn capture(root_pid: u32) -> ChildTree {
        ChildTree {
            tree: super::unix::Tree::capture(root_pid, root_pid),
        }
    }

    pub fn signal(&mut self, sig: i32) {
        self.tree.track();
        self.tree.signal_all(sig);
    }

    pub fn refresh(&mut self) {
        self.tree.track();
    }

    pub fn is_empty(&mut self) -> bool {
        self.tree.track();
        self.tree.is_empty()
    }

    pub fn kill(&mut self) {
        self.tree.kill_each(None);
    }
}

pub fn sighup_is_ignored() -> bool {
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::sigaction(libc::SIGHUP, std::ptr::null(), &raw mut action) };
    rc == 0 && action.sa_sigaction == libc::SIG_IGN
}

pub fn exec_direct(command: &[OsString]) -> u8 {
    let Some((program, args)) = command.split_first() else {
        let _ = writeln!(io::stderr(), "minicode: missing command");
        return 2;
    };
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let error = Command::new(program).args(args).exec();
    let _ = writeln!(
        io::stderr(),
        "minicode: {}: {error}",
        Path::new(program).display()
    );
    if error.kind() == io::ErrorKind::NotFound {
        127
    } else {
        126
    }
}

pub fn run_held(args: &[OsString]) -> u8 {
    let Some(fd_arg) = args.first().and_then(|arg| arg.to_str()) else {
        return 125;
    };
    let Ok(raw_fd) = fd_arg.parse::<i32>() else {
        return 125;
    };
    if raw_fd < 0 {
        return 125;
    }
    let command = match args.get(1).and_then(|arg| arg.to_str()) {
        Some("--") => &args[2..],
        _ => return 125,
    };
    let owned = unsafe { OwnedFd::from_raw_fd(raw_fd) };
    let mut file = std::fs::File::from(owned);
    let mut byte = [0_u8; 1];
    match file.read(&mut byte) {
        Ok(1) if byte[0] == RELEASE_BYTE => {
            drop(file);
            exec_direct(command)
        }
        _ => 0,
    }
}
