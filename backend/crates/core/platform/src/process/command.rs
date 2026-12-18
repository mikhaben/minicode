use minicode_kernel::LogCause;
use std::ffi::{OsStr, OsString};
use std::io;
use std::ops::ControlFlow;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{ChildStderr, ChildStdin, ChildStdout, Command};
use tokio_util::sync::CancellationToken;

use super::owned::GuardedCore;
use super::{CommandSpec, ExitInfo, ProcessError, SupervisedChild, startup, unix};
use minicode_kernel::error::BackendError;
use minicode_kernel::{EnvMap, GuardConfig, LimitExceeded};

const STDERR_BYTES: usize = 8 * 1024 * 1024;
const READ_BYTES: usize = 64 * 1024;
const EXIT_DRAIN_GRACE: Duration = Duration::from_millis(250);

type ChunkCallback = Box<dyn FnMut(&[u8]) -> ControlFlow<()> + Send>;

pub struct RunOptions {
    pub input: Option<Vec<u8>>,
    pub max_bytes: usize,
    pub env: EnvMap,
    pub cancel: CancellationToken,
    pub guard: Option<GuardConfig>,
    pub user_umask: u32,
    pub on_chunk: Option<ChunkCallback>,
}

#[derive(Debug)]
pub struct CommandOutput {
    pub stdout: Vec<u8>,
    pub stderr: String,
    pub code: Option<i32>,
    pub truncated: bool,
    pub stdout_bytes: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum CommandError {
    #[error("command executable missing: {0}")]
    Missing(io::Error),
    #[error("command cancelled")]
    Cancelled,
    #[error("command output exceeded its limit: {0}")]
    Limit(LimitExceeded),
    #[error("command I/O failed: {0}")]
    Io(io::Error),
    #[error("command refused: {0}")]
    Refused(BackendError),
}

impl LogCause for CommandError {
    fn cause(&self) -> std::borrow::Cow<'static, str> {
        match self {
            CommandError::Missing(_) => "command.missing".into(),
            CommandError::Cancelled => "command.cancelled".into(),
            CommandError::Limit(limit) => limit.cause(),
            CommandError::Io(error) => error.cause(),
            CommandError::Refused(error) => error.cause(),
        }
    }
}

enum Owner {
    Guarded {
        core: GuardedCore,
        stdin: Option<ChildStdin>,
        stdout: ChildStdout,
        stderr: ChildStderr,
    },
    Admitted(SupervisedChild),
    Direct(unix::DirectGroup),
}

struct Pipes<'a> {
    stdin: Option<ChildStdin>,
    stdout: &'a mut ChildStdout,
    stderr: &'a mut ChildStderr,
    direct: Option<(u32, &'a mut unix::DirectGroupSignal)>,
}

impl Owner {
    fn pipes(&mut self) -> io::Result<Pipes<'_>> {
        match self {
            Self::Guarded {
                stdin,
                stdout,
                stderr,
                ..
            } => Ok(Pipes {
                stdin: stdin.take(),
                stdout,
                stderr,
                direct: None,
            }),
            Self::Admitted(child) => Ok(Pipes {
                stdin: child.stdin.take(),
                stdout: &mut child.stdout,
                stderr: &mut child.stderr,
                direct: None,
            }),
            Self::Direct(owner) => {
                let direct = owner.child.id().map(|pid| (pid, &mut owner.group));
                Ok(Pipes {
                    stdin: owner.child.stdin.take(),
                    stdout: owner
                        .child
                        .stdout
                        .as_mut()
                        .ok_or_else(|| io::Error::other("missing command stdout"))?,
                    stderr: owner
                        .child
                        .stderr
                        .as_mut()
                        .ok_or_else(|| io::Error::other("missing command stderr"))?,
                    direct,
                })
            }
        }
    }

    async fn wait(&mut self) -> io::Result<ExitInfo> {
        match self {
            Self::Guarded { core, .. } => core.wait_checked().await,
            Self::Admitted(child) => child.wait_checked().await,
            Self::Direct(child) => child.wait().await.map(unix::exit_info),
        }
    }

    async fn terminate(&mut self) -> io::Result<ExitInfo> {
        match self {
            Self::Guarded { core, .. } => core.terminate_checked(std::future::pending()).await,
            Self::Admitted(child) => child.terminate_checked().await,
            Self::Direct(child) => child.terminate().await.map(unix::exit_info),
        }
    }
}

fn process_io(error: ProcessError) -> CommandError {
    match error {
        ProcessError::Spawn { source, .. } | ProcessError::Os { source, .. } => {
            CommandError::Io(source)
        }
        error @ ProcessError::MissingCwd { .. } => {
            CommandError::Io(io::Error::new(io::ErrorKind::NotFound, error.to_string()))
        }
        ProcessError::Refused(error) => CommandError::Refused(error),
    }
}

fn target_error(error: io::Error, cwd: &Path) -> CommandError {
    if error.raw_os_error() == Some(libc::ENOENT) {
        match validate_cwd(cwd) {
            Ok(()) => CommandError::Missing(error),
            Err(error) => CommandError::Io(error),
        }
    } else {
        CommandError::Io(error)
    }
}

fn validate_cwd(cwd: &Path) -> io::Result<()> {
    if std::fs::metadata(cwd)?.is_dir() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "command cwd is not a directory",
        ))
    }
}

fn command_spec(program: &OsStr, cwd: &Path, args: &[OsString], env: &EnvMap) -> CommandSpec {
    CommandSpec {
        program: program.into(),
        args: args.to_vec(),
        cwd: cwd.to_owned(),
        env: env.clone(),
    }
}

pub async fn run_command(
    program: &OsStr,
    cwd: &Path,
    args: &[OsString],
    o: &mut RunOptions,
) -> Result<CommandOutput, CommandError> {
    if o.cancel.is_cancelled() {
        return Err(CommandError::Cancelled);
    }
    if o.user_umask > 0o777 {
        return Err(CommandError::Io(io::Error::new(
            io::ErrorKind::InvalidInput,
            "user_umask must be within 0777",
        )));
    }
    validate_cwd(cwd).map_err(CommandError::Io)?;
    if o.cancel.is_cancelled() {
        return Err(CommandError::Cancelled);
    }
    let admitted = o.guard.as_ref().filter(|guard| guard.admission.is_some());
    let (mut owner, status) = if let Some(guard) = admitted {
        let (reader, writer) = startup::channel().map_err(CommandError::Io)?;
        let spec = command_spec(program, cwd, args, &o.env);
        let child = super::spawn_owned(&spec, guard, Some(&writer), Some(o.user_umask))
            .map_err(process_io)?;
        drop(writer);
        (Owner::Admitted(child), Some(reader))
    } else if let Some(guard) = &o.guard {
        let (reader, writer) = startup::channel().map_err(CommandError::Io)?;
        let (receipt, done) = startup::channel().map_err(CommandError::Io)?;
        let spec = command_spec(program, cwd, args, &o.env);
        let launched = unix::launch_with_status(
            &spec,
            guard,
            None,
            Some(&writer),
            Some(&done),
            Some(o.user_umask),
        )
        .map_err(process_io)?;
        drop(writer);
        drop(done);
        let mut child = launched.child;
        let stdin = child.stdin.take();
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| CommandError::Io(io::Error::other("missing guard stdout")))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| CommandError::Io(io::Error::other("missing guard stderr")))?;
        (
            Owner::Guarded {
                core: GuardedCore::new(child, launched.identity, launched.parent, receipt),
                stdin,
                stdout,
                stderr,
            },
            Some(reader),
        )
    } else {
        let mut command = Command::new(program);
        command
            .args(args)
            .current_dir(cwd)
            .env_clear()
            .envs(&o.env.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        unix::direct_command(&mut command, o.user_umask);
        let child = unix::retry_text_file_busy(|| command.spawn())
            .await
            .map_err(|error| target_error(error, cwd))?;
        (
            Owner::Direct(unix::DirectGroup::new(child).map_err(CommandError::Io)?),
            None,
        )
    };
    if let Some(mut status) = status {
        let started = tokio::select! {
            biased;
            () = o.cancel.cancelled() => Err(CommandError::Cancelled),
            status = startup::receive(&mut status) => match status {
                Ok(None) => Ok(()),
                Ok(Some(error)) => Err(target_error(error, cwd)),
                Err(error) => Err(CommandError::Io(error)),
            },
        };
        if let Err(error) = started {
            owner.terminate().await.map_err(CommandError::Io)?;
            return Err(error);
        }
    }
    let mut stdout = Vec::new();
    let mut stdout_bytes = 0;
    let mut stderr = Vec::new();
    let io = match owner.pipes() {
        Ok(Pipes {
            stdin,
            stdout: out,
            stderr: err,
            direct,
        }) => {
            let drained = drain(
                stdin,
                out,
                err,
                &mut stdout,
                &mut stdout_bytes,
                &mut stderr,
                o,
            );
            match direct {
                Some((pid, group)) => drain_direct(drained, pid, group).await,
                None => drained.await,
            }
        }
        Err(error) => Err(CommandError::Io(error)),
    };
    let (truncated, exit) = match io {
        Ok(false) => {
            let exit = tokio::select! {
                biased;
                () = o.cancel.cancelled() => Err(CommandError::Cancelled),
                exit = owner.wait() => exit.map_err(CommandError::Io),
            };
            match exit {
                Ok(exit) => (false, exit),
                Err(error) => {
                    owner.terminate().await.map_err(CommandError::Io)?;
                    return Err(error);
                }
            }
        }
        Ok(true) => (true, owner.terminate().await.map_err(CommandError::Io)?),
        Err(error) => {
            owner.terminate().await.map_err(CommandError::Io)?;
            return Err(error);
        }
    };
    Ok(CommandOutput {
        stdout,
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
        code: exit.code,
        truncated,
        stdout_bytes,
    })
}

async fn drain_direct(
    drained: impl Future<Output = Result<bool, CommandError>>,
    pid: u32,
    group: &mut unix::DirectGroupSignal,
) -> Result<bool, CommandError> {
    tokio::pin!(drained);
    tokio::select! {
        biased;
        result = &mut drained => return result,
        exited = unix::watch_unreaped(pid) => {
            if exited.is_err() {
                return drained.await;
            }
        }
    }
    if let Ok(result) = tokio::time::timeout(EXIT_DRAIN_GRACE, &mut drained).await {
        return result;
    }
    group.terminate().await.map_err(CommandError::Io)?;
    match tokio::time::timeout(EXIT_DRAIN_GRACE, &mut drained).await {
        Ok(result) => result,
        Err(_) => {
            tracing::warn!(
                event = "process.command",
                subsystem = "process",
                outcome = "truncated",
                pid,
                "a process outside the command's group still holds its output; reading stopped"
            );
            Ok(true)
        }
    }
}

#[derive(Debug)]
enum Stop {
    Truncated,
    Error(CommandError),
}

async fn drain(
    stdin: Option<ChildStdin>,
    stdout: &mut ChildStdout,
    stderr: &mut ChildStderr,
    out: &mut Vec<u8>,
    observed: &mut u64,
    err: &mut Vec<u8>,
    o: &mut RunOptions,
) -> Result<bool, CommandError> {
    let result = tokio::select! {
        biased;
        () = o.cancel.cancelled() => return Err(CommandError::Cancelled),
        result = async {
            tokio::try_join!(
                write_input(stdin, o.input.as_deref()),
                read_stdout(stdout, out, observed, o.max_bytes, &mut o.on_chunk),
                read_stderr(stderr, err)
            )
        } => result,
    };
    if o.cancel.is_cancelled() {
        return Err(CommandError::Cancelled);
    }
    match result {
        Ok(_) => Ok(false),
        Err(Stop::Truncated) => Ok(true),
        Err(Stop::Error(error)) => Err(error),
    }
}

async fn write_input(stdin: Option<ChildStdin>, input: Option<&[u8]>) -> Result<(), Stop> {
    let Some(mut stdin) = stdin else {
        return Ok(());
    };
    if let Some(input) = input
        && let Err(error) = stdin.write_all(input).await
        && error.kind() != io::ErrorKind::BrokenPipe
    {
        return Err(Stop::Error(CommandError::Io(error)));
    }
    Ok(())
}

async fn read_stdout(
    stream: &mut ChildStdout,
    out: &mut Vec<u8>,
    observed: &mut u64,
    max: usize,
    callback: &mut Option<ChunkCallback>,
) -> Result<(), Stop> {
    let mut chunk = vec![0; READ_BYTES];
    loop {
        let read = stream
            .read(&mut chunk)
            .await
            .map_err(|error| Stop::Error(CommandError::Io(error)))?;
        if read == 0 {
            return Ok(());
        }
        *observed = observed.saturating_add(read as u64);
        let accepted = read.min(max.saturating_sub(out.len()));
        out.extend_from_slice(&chunk[..accepted]);
        if accepted > 0
            && let Some(callback) = callback
            && callback(&chunk[..accepted]).is_break()
        {
            return Err(Stop::Truncated);
        }
        if accepted < read {
            return Err(Stop::Truncated);
        }
    }
}

async fn read_stderr(stream: &mut ChildStderr, out: &mut Vec<u8>) -> Result<(), Stop> {
    let mut chunk = vec![0; READ_BYTES];
    loop {
        let read = stream
            .read(&mut chunk)
            .await
            .map_err(|error| Stop::Error(CommandError::Io(error)))?;
        if read == 0 {
            return Ok(());
        }
        let actual = out.len().saturating_add(read);
        if actual > STDERR_BYTES {
            return Err(Stop::Error(CommandError::Limit(LimitExceeded {
                name: "command_stderr_bytes",
                limit: STDERR_BYTES as u64,
                actual: actual as u64,
            })));
        }
        out.extend_from_slice(&chunk[..read]);
    }
}
