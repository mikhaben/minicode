use minicode_kernel::LogCause;
use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use tokio::process::{ChildStderr, ChildStdin, ChildStdout};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use minicode_kernel::error::BackendError;
use minicode_kernel::{EnvMap, GuardConfig, ProcessIdentity};
use owned::{Control, GuardedCore, Liveness, Outcome};

pub mod binaries;
pub mod command;
pub mod git;
mod guard;
#[allow(
    unsafe_code,
    reason = "holder pipe inheritance, signal inspection and execvp are libc calls"
)]
pub mod held;
mod login_env;
mod owned;
mod probe;
#[allow(
    unsafe_code,
    reason = "the relay takes ownership of the three descriptors it was started with"
)]
pub mod relay;
pub mod repository;
mod startup;
mod tty;
#[allow(
    unsafe_code,
    reason = "process sessions, inherited descriptors and the controlling terminal are libc calls"
)]
mod unix;

pub use binaries::{BinaryError, BinaryQuery, binary_version, resolve_binary};
pub use guard::{enter_guard, run_guard};
pub use login_env::{
    LoginCancelled, LoginEnvironment, PasswdEntry, binary_dir_first, gui_environment, install_dirs,
    passwd_entry,
};
pub use probe::{ProbeError, ProbeOutput, run_probe};
pub use tty::{SupervisedTty, spawn_on_tty};

pub const TTY_MODE: &str = "--tty";

pub const KILL_GRACE: Duration = Duration::from_secs(3);

pub const TRACK_INTERVAL: Duration = Duration::from_millis(100);

const GUARD_FD_ENV: &str = "MINICODE_GUARD_FD";

pub const HARNESS_UMASK_ENV: &str = "MINICODE_HARNESS_UMASK";

pub const GUARD_VARIABLES: [&str; 4] = [
    GUARD_FD_ENV,
    startup::DONE_FD_ENV,
    startup::STATUS_FD_ENV,
    HARNESS_UMASK_ENV,
];

static USER_UMASK: OnceLock<u32> = OnceLock::new();

pub fn enter_private_umask(passed: Option<&str>) {
    #[allow(
        clippy::useless_conversion,
        reason = "RawMode is u16 on macOS and u32 on Linux"
    )]
    let inherited =
        u32::from(rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o077)).as_raw_mode());
    let user = passed
        .and_then(|text| u32::from_str_radix(text, 8).ok())
        .filter(|mask| *mask <= 0o777)
        .unwrap_or(inherited);
    let _ = USER_UMASK.set(user);
}

pub fn user_umask() -> Option<u32> {
    USER_UMASK.get().copied()
}

pub const HARNESS_NOFILE_ENV: &str = "MINICODE_HARNESS_NOFILE";

static USER_NOFILE: OnceLock<u64> = OnceLock::new();

pub fn raise_nofile_limit() {
    use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
    let Some(target) = crate::NOFILE_SOFT_TARGET else {
        return;
    };
    let limit = getrlimit(Resource::Nofile);
    let Some(current) = limit.current else {
        return;
    };
    let target = limit.maximum.map_or(target, |hard| target.min(hard));
    if current >= target {
        return;
    }
    let raised = Rlimit {
        current: Some(target),
        maximum: limit.maximum,
    };
    match setrlimit(Resource::Nofile, raised) {
        Ok(()) => {
            let _ = USER_NOFILE.set(current);
            tracing::info!(
                event = "daemon.nofile_limit",
                subsystem = "daemon",
                outcome = "raised",
                previous = current,
                target,
                "raised the soft open-file limit"
            );
        }
        Err(error) => tracing::warn!(
            event = "daemon.nofile_limit",
            subsystem = "daemon",
            outcome = "failed",
            error_kind = %io::Error::from(error).cause(),
            "cannot raise the soft open-file limit: nofile_soft={target}, kept {current}"
        ),
    }
}

pub(crate) fn user_nofile() -> Option<u64> {
    USER_NOFILE.get().copied()
}

pub fn group_args(pgid: u32) -> Option<Vec<OsString>> {
    crate::process_args(pgid).or_else(|| {
        let first = crate::group_members(pgid)
            .ok()?
            .into_iter()
            .find(|pid| *pid != pgid)?;
        crate::process_args(first)
    })
}

pub fn new_session(command: &mut std::process::Command) {
    unix::new_session(command);
}

#[derive(Debug, Clone)]
pub struct CommandSpec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: EnvMap,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExitInfo {
    pub code: Option<i32>,
    pub signal: Option<i32>,
}

impl std::fmt::Display for ExitInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (self.code, self.signal) {
            (Some(code), _) => write!(f, "exit code {code}"),
            (None, Some(signal)) => write!(f, "signal {signal}"),
            (None, None) => f.write_str("an unknown status"),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ProcessError {
    #[error("cannot start {program}: {source}", program = program.display())]
    Spawn { program: PathBuf, source: io::Error },
    #[error("cannot start in {cwd}: the folder no longer exists", cwd = cwd.display())]
    MissingCwd { cwd: PathBuf },
    #[error("{what}: {source}")]
    Os {
        what: &'static str,
        source: io::Error,
    },
    #[error(transparent)]
    Refused(BackendError),
}

pub struct SupervisedChild {
    pub stdin: Option<ChildStdin>,
    pub stdout: ChildStdout,
    pub stderr: ChildStderr,
    handle: SupervisedHandle,
}

pub struct SupervisedHandle {
    identity: ProcessIdentity,
    controls: mpsc::UnboundedSender<Control>,
    outcome: owned::Done,
    liveness: Liveness,
}

pub fn spawn(spec: CommandSpec, guard: &GuardConfig) -> Result<SupervisedChild, ProcessError> {
    spawn_owned(&spec, guard, None, None)
}

static LAUNCHES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub(super) fn spawn_owned(
    spec: &CommandSpec,
    guard: &GuardConfig,
    status: Option<&io::PipeWriter>,
    mask: Option<u32>,
) -> Result<SupervisedChild, ProcessError> {
    let (receipt, done) = startup::channel().map_err(|source| ProcessError::Os {
        what: "guard completion pipe",
        source,
    })?;
    let retention = guard
        .admission
        .as_ref()
        .map(|admission| admission.admit(&spec.env, &spec.cwd))
        .transpose()
        .map_err(ProcessError::Refused)?;
    let unix::Launched {
        mut child,
        identity,
        parent,
    } = unix::launch_with_status(spec, guard, None, status, Some(&done), mask)?;
    drop(done);
    let launch_id = format!(
        "l{}",
        LAUNCHES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
    );
    let program = spec
        .program
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if status.is_none() {
        tracing::info!(
            event = "process.spawned",
            outcome = "ok",
            launch_id = launch_id.as_str(),
            pid = identity.pid,
            pgid = identity.pgid,
            program = program.as_str()
        );
    } else {
        tracing::debug!(
            event = "process.spawned",
            outcome = "ok",
            launch_id = launch_id.as_str(),
            pid = identity.pid,
            pgid = identity.pgid,
            program = program.as_str()
        );
    }
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let core = GuardedCore::new(child, identity.clone(), parent, receipt);
    let liveness = core.liveness();
    let (controls, outcome) = owned::start(core, retention, launch_id, status.is_none());
    let (Some(stdout), Some(stderr)) = (stdout, stderr) else {
        liveness.close();
        return Err(ProcessError::Os {
            what: "guard stdio",
            source: io::Error::other("missing right after spawn"),
        });
    };
    Ok(SupervisedChild {
        stdin,
        stdout,
        stderr,
        handle: SupervisedHandle {
            identity,
            controls,
            outcome,
            liveness,
        },
    })
}

impl SupervisedChild {
    pub fn into_parts(
        self,
    ) -> (
        Option<ChildStdin>,
        ChildStdout,
        ChildStderr,
        SupervisedHandle,
    ) {
        (self.stdin, self.stdout, self.stderr, self.handle)
    }

    pub fn identity(&self) -> &ProcessIdentity {
        self.handle.identity()
    }

    pub async fn wait(&mut self) -> ExitInfo {
        self.handle.wait().await
    }

    pub async fn kill(&mut self) -> ExitInfo {
        self.handle.kill().await
    }

    pub async fn terminate(&mut self) -> ExitInfo {
        self.handle.terminate().await
    }

    pub async fn wait_checked(&mut self) -> io::Result<ExitInfo> {
        self.handle.wait_checked().await
    }

    pub async fn terminate_checked(&mut self) -> io::Result<ExitInfo> {
        self.handle.terminate_checked().await
    }

    pub(crate) async fn kill_checked(&mut self) -> io::Result<ExitInfo> {
        self.handle.kill_checked().await
    }
}

impl SupervisedHandle {
    pub fn identity(&self) -> &ProcessIdentity {
        &self.identity
    }

    pub async fn wait(&mut self) -> ExitInfo {
        owned::completion(&mut self.outcome)
            .await
            .map(|outcome| outcome.exit)
            .unwrap_or_default()
    }

    pub async fn kill(&mut self) -> ExitInfo {
        let _ = self.controls.send(Control::Kill);
        self.wait().await
    }

    pub async fn terminate(&mut self) -> ExitInfo {
        let _ = self.controls.send(Control::Terminate);
        self.wait().await
    }

    pub async fn wait_checked(&mut self) -> io::Result<ExitInfo> {
        match owned::completion(&mut self.outcome).await {
            Some(Outcome {
                exit,
                failure: None,
            }) => Ok(exit),
            Some(Outcome {
                failure: Some(failure),
                ..
            }) => Err(io::Error::new(failure.kind(), failure)),
            None => Err(io::Error::other(
                "the process's owner ended before its exit was checked",
            )),
        }
    }

    pub(crate) async fn terminate_checked(&mut self) -> io::Result<ExitInfo> {
        let _ = self.controls.send(Control::Terminate);
        self.wait_checked().await
    }

    pub async fn kill_checked(&mut self) -> io::Result<ExitInfo> {
        let _ = self.controls.send(Control::Kill);
        self.wait_checked().await
    }
}

impl Drop for SupervisedHandle {
    fn drop(&mut self) {
        self.liveness.close();
    }
}

pub fn kill_if_same(identity: &ProcessIdentity) -> Result<bool, ProcessError> {
    unix::kill_if_same(identity)
}

pub fn is_group_alive(identity: &ProcessIdentity) -> io::Result<bool> {
    match unix::started_at(identity.pid)? {
        Some(started) if started == identity.started_at => Ok(true),
        Some(_) => Ok(false),
        None => {
            if identity.pgid <= 1 {
                return Ok(false);
            }
            Ok(!crate::group_members(identity.pgid)?.is_empty())
        }
    }
}

pub fn kill_group_if_same(identity: &ProcessIdentity) -> Result<bool, ProcessError> {
    if unix::kill_if_same(identity)? {
        return Ok(true);
    }
    if identity.pgid <= 1 {
        return Ok(false);
    }
    let leader_present = unix::started_at(identity.pid)
        .map_err(|source| ProcessError::Os {
            what: "process identity",
            source,
        })?
        .is_some();
    if leader_present {
        return Ok(false);
    }
    let members = crate::group_members(identity.pgid).map_err(|source| ProcessError::Os {
        what: "process group",
        source,
    })?;
    if members.is_empty() {
        return Ok(false);
    }
    crate::send_group(identity.pgid, crate::SIGKILL);
    Ok(true)
}

pub fn started_at(pid: u32) -> Option<String> {
    try_started_at(pid).ok().flatten()
}

pub fn try_started_at(pid: u32) -> io::Result<Option<String>> {
    unix::started_at(pid)
}

pub fn processes_in(folder: &std::path::Path) -> io::Result<Vec<(u32, String)>> {
    let root = crate::fs::paths::canonical_path(folder);
    let own = std::process::id();
    let mut found: Vec<(u32, String)> = crate::working_in(&root)?
        .into_iter()
        .filter(|(pid, parent, _)| *pid != own && *parent != own)
        .map(|(pid, _, name)| (pid, name))
        .collect();
    found.sort_unstable();
    Ok(found)
}

pub async fn within_deadline<T>(
    run: impl std::future::Future<Output = T>,
    cancel: &CancellationToken,
    limit: Duration,
) -> (T, bool) {
    let mut run = std::pin::pin!(run);
    tokio::select! {
        output = &mut run => (output, false),
        () = tokio::time::sleep(limit) => {
            cancel.cancel();
            (run.await, true)
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_run_past_its_limit_is_cancelled_then_awaited() {
        let cancel = CancellationToken::new();
        let stopped = Arc::new(AtomicBool::new(false));
        let run = {
            let cancel = cancel.clone();
            let stopped = Arc::clone(&stopped);
            async move {
                cancel.cancelled().await;
                stopped.store(true, Ordering::SeqCst);
                "stopped"
            }
        };
        let (output, fired) = within_deadline(run, &cancel, Duration::from_secs(5)).await;
        assert_eq!((output, fired), ("stopped", true));
        assert!(stopped.load(Ordering::SeqCst));
    }

    #[tokio::test(start_paused = true)]
    async fn a_run_that_ends_first_leaves_its_token_alone() {
        let cancel = CancellationToken::new();
        let run = async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            7
        };
        let (output, fired) = within_deadline(run, &cancel, Duration::from_secs(5)).await;
        assert_eq!((output, fired), (7, false));
        assert!(!cancel.is_cancelled());
    }
}
