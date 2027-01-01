use minicode_kernel::LogCause;
use std::ffi::OsString;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{ChildStderr, ChildStdin, ChildStdout};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::askpass::{Answers, Askpass, AskpassRun, ENV_PREFIX, Password, PromptRoute};
use super::upload::remote_error;
use minicode_client::{Client, ClientOptions, ConnectError, Endpoint};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{EnvMap, GuardConfig, LimitExceeded, testing};
use minicode_platform::fs::{check_private, ensure_private_dir, is_socket};
use minicode_platform::payload::{HOST_DATA_DIR, HOST_FILE};
use minicode_platform::process::{
    CommandSpec, ExitInfo, GUARD_VARIABLES, LoginEnvironment, SupervisedHandle, spawn,
};
use minicode_protocol::remote::SshTarget;
use minicode_protocol::{
    BRIDGE_READY_LINE, ByeReason, ClientKind, EDITOR_PREFLIGHT_FEATURE, GATEWAY_STREAM,
};
use minicode_runtime::{BINARY_FEATURE, TERMINAL_FEATURE};
pub(crate) mod lan;
#[cfg(test)]
mod lan_tests;
#[cfg(test)]
mod limit_tests;

pub(crate) const COMMAND_WITHIN: Duration = Duration::from_secs(300);

pub(crate) const SSH_OUTPUT_BYTES: u64 = 64 * 1024;

const SSH_TARGET_BYTES: u64 = 255;

const READ_CHUNK: usize = 64 * 1024;

fn bridge_command() -> String {
    format!("{HOST_DATA_DIR}/bin/{HOST_FILE} bridge")
}

const OPTIONS: [&str; 9] = [
    "ConnectTimeout=15",
    "ConnectionAttempts=1",
    "ServerAliveInterval=15",
    "ServerAliveCountMax=3",
    "Compression=yes",
    "ForwardAgent=no",
    "ForwardX11=no",
    "PermitLocalCommand=no",
    "ClearAllForwardings=yes",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Prompting {
    Nobody,
    Client,
    Held,
}

impl Prompting {
    fn of(answers: Option<&Answers>) -> Prompting {
        match answers {
            None => Prompting::Nobody,
            Some(Answers::Client(_)) => Prompting::Client,
            Some(Answers::Held(_)) => Prompting::Held,
        }
    }

    fn password_prompts(self) -> &'static str {
        match self {
            Prompting::Held => "NumberOfPasswordPrompts=1",
            Prompting::Nobody | Prompting::Client => "NumberOfPasswordPrompts=3",
        }
    }
}

const CONTROL_PATH_BYTES: u64 = 104 - 1 - 17;

const MASTER_POLL: Duration = Duration::from_millis(50);

#[derive(Clone, Copy)]
enum Mux<'a> {
    Alone,
    Config,
    Local(&'a lan::LocalHost),
    Master(&'a Path),
    Through(&'a Path),
}

pub(crate) fn validate_target(target: &str, port: Option<u16>) -> Result<SshTarget, BackendError> {
    let target = target.trim();
    let bytes = u64::try_from(target.len()).unwrap_or(u64::MAX);
    if bytes > SSH_TARGET_BYTES {
        return Err(BackendError::limit(
            LimitExceeded {
                name: "ssh_target_bytes",
                limit: SSH_TARGET_BYTES,
                actual: bytes,
            },
            "The SSH target is too long:",
        ));
    }
    let allowed = |c: char| c.is_ascii_alphanumeric() || "._@:[]-".contains(c);
    let invalid = target.is_empty()
        || target.starts_with('-')
        || !target.chars().all(allowed)
        || target.matches('@').count() > 1
        || target.starts_with('@')
        || target.ends_with('@')
        || port == Some(0);
    if invalid {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            "Enter an SSH hostname or alias and a valid port",
        )
        .with_reason("invalid_target"));
    }
    Ok(SshTarget {
        target: target.to_owned(),
        port,
    })
}

#[derive(Default)]
pub(crate) struct SshConnection {
    login: tokio::sync::Mutex<Option<LoginRead>>,
}

struct LoginRead {
    env: EnvMap,
    agent: Option<OsString>,
}

pub(crate) enum Input {
    Empty,
    Spool(tokio::fs::File),
}

#[derive(Debug)]
pub(crate) struct CommandRun {
    pub stdout: Vec<u8>,
    pub exit: ExitInfo,
    pub stderr: String,
}

#[derive(Debug)]
pub(crate) enum SshFailure {
    Cancelled,
    TimedOut,
    Spawn(String),
    Io(String),
    Output(LimitExceeded),
    NotReady { discarded: String },
    Connect(ConnectError),
    Unconfirmed(String),
}

#[derive(Debug)]
pub(crate) struct SshError {
    pub failure: SshFailure,
    pub stderr: String,
    pub cleanup: Option<String>,
    pub prompt: Option<Box<BackendError>>,
}

impl SshError {
    fn new(failure: SshFailure) -> SshError {
        SshError {
            failure,
            stderr: String::new(),
            cleanup: None,
            prompt: None,
        }
    }

    pub(crate) fn to_backend(&self, what: &str) -> BackendError {
        if let Some(prompt) = &self.prompt {
            return (**prompt).clone();
        }
        let cleanup = self
            .cleanup
            .as_deref()
            .map(|cleanup| format!("; its process tree couldn't be confirmed gone: {cleanup}"))
            .unwrap_or_default();
        let stderr = if self.stderr.is_empty() {
            String::new()
        } else {
            format!(" ({})", self.stderr)
        };
        if let SshFailure::NotReady { .. } = &self.failure
            && let Some(remote) = remote_error(&self.stderr)
        {
            return remote;
        }
        let (code, reason, message) = match &self.failure {
            SshFailure::Output(limit) => {
                return BackendError::limit(
                    *limit,
                    &format!("{what} printed too much{stderr}{cleanup}:"),
                );
            }
            SshFailure::Cancelled => (
                ErrorCode::Cancelled,
                "ssh_cancelled",
                format!("{what} was cancelled"),
            ),
            SshFailure::TimedOut => (
                ErrorCode::Timeout,
                "ssh_timeout",
                format!(
                    "{what} did not finish within ssh_command_ms={}; check the host network and \
                     retry",
                    COMMAND_WITHIN.as_millis()
                ),
            ),
            SshFailure::Spawn(why) => (
                ErrorCode::Unavailable,
                "ssh_unavailable",
                format!("cannot start ssh for {what}: {why}"),
            ),
            SshFailure::Io(why) => (
                ErrorCode::Unavailable,
                "ssh_failed",
                format!("{what} failed: {why}"),
            ),
            SshFailure::NotReady { discarded } => (
                ErrorCode::Unavailable,
                refusal(&self.stderr).unwrap_or("bridge_not_ready"),
                format!(
                    "{what} ended before the remote bridge was ready; it printed {discarded:?}"
                ),
            ),
            SshFailure::Connect(
                why @ ConnectError::Refused {
                    reason: ByeReason::ProtocolMismatch,
                    ..
                },
            ) => (
                ErrorCode::Unsupported,
                "protocol_mismatch",
                format!("{what} opened but the remote daemon refused it: {why}"),
            ),
            SshFailure::Connect(why) => (
                ErrorCode::Unavailable,
                "bridge_handshake",
                format!("{what} opened but its handshake failed: {why}"),
            ),
            SshFailure::Unconfirmed(why) => (
                ErrorCode::Unavailable,
                "ssh_unconfirmed",
                format!("{what}'s process tree couldn't be confirmed gone: {why}"),
            ),
        };
        let mut error = BackendError::new(code, format!("{message}{stderr}{cleanup}"));
        error.reason = Some(reason.to_owned());
        error
    }
}

#[derive(Clone)]
pub struct SshRunner {
    guard: GuardConfig,
    login: Arc<LoginEnvironment>,
    askpass: Askpass,
}

pub(crate) struct Master {
    path: PathBuf,
    askpass: Option<AskpassRun>,
    stdin: Option<ChildStdin>,
    stdout: ChildStdout,
    handle: SupervisedHandle,
    drain: Option<JoinHandle<()>>,
}

impl Master {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) async fn stop(mut self) -> Result<(), String> {
        if let Some(askpass) = &self.askpass {
            askpass.revoke();
        }
        drop(self.stdin.take());
        let cleanup = self.handle.kill_checked().await;
        drop(self.stdout);
        join_drain(self.drain.take(), cleanup.is_ok()).await;
        if let Some(mut askpass) = self.askpass.take() {
            askpass.remove_files();
        }
        if cleanup.is_ok()
            && let Err(error) = std::fs::remove_file(&self.path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(
                error_kind = %error.cause(),
                event = "remote.ssh_master_socket",
                subsystem = "remote",
                outcome = "error",
                "cannot remove the SSH master's socket {}: {error}",
                self.path.display()
            );
        }
        cleanup.map(drop).map_err(|error| error.to_string())
    }
}

pub(crate) struct OpenedBridge {
    pub client: Client,
    pub owner: BridgeOwner,
}

pub(crate) struct BridgeOwner {
    askpass: Option<AskpassRun>,
    handle: SupervisedHandle,
    drain: Option<JoinHandle<()>>,
    tail: Arc<Mutex<Tail>>,
    printed: watch::Receiver<()>,
}

impl BridgeOwner {
    pub(crate) async fn close(mut self) -> Result<(), String> {
        if let Some(askpass) = &self.askpass {
            askpass.revoke();
        }
        let cleanup = self.handle.kill_checked().await;
        join_drain(self.drain.take(), cleanup.is_ok()).await;
        if let Some(mut askpass) = self.askpass.take() {
            askpass.remove_files();
        }
        cleanup.map(drop).map_err(|error| error.to_string())
    }

    pub(crate) fn stderr(&self) -> String {
        lock(&self.tail).text()
    }

    pub(crate) fn accepted(&self) -> Option<Password> {
        self.askpass.as_ref().and_then(AskpassRun::accepted)
    }

    pub(crate) fn printed(&self) -> watch::Receiver<()> {
        self.printed.clone()
    }
}

impl SshRunner {
    pub fn new(guard: GuardConfig, login: Arc<LoginEnvironment>, askpass: Askpass) -> SshRunner {
        SshRunner {
            guard,
            login,
            askpass,
        }
    }

    pub(crate) fn askpass(&self) -> &Askpass {
        &self.askpass
    }

    async fn environment(
        &self,
        connection: &SshConnection,
        cancel: &CancellationToken,
    ) -> Result<EnvMap, SshError> {
        let mut login = connection.login.lock().await;
        let read = match login.take() {
            Some(read)
                if read
                    .agent
                    .as_ref()
                    .is_none_or(|socket| is_socket(Path::new(socket))) =>
            {
                read
            }
            _ => {
                let (env, socket) = self
                    .login
                    .refresh_with_ssh_agent(cancel)
                    .await
                    .map_err(|_| SshError::new(SshFailure::Cancelled))?;
                let agent = socket.filter(|socket| is_socket(Path::new(socket)));
                LoginRead { env, agent }
            }
        };
        let mut env = read.env.clone();
        env.0.retain(|key, _| {
            let key = key.to_string_lossy();
            !key.starts_with(ENV_PREFIX) && !GUARD_VARIABLES.iter().any(|name| *name == key)
        });
        env.0.insert("LC_ALL".into(), "C".into());
        if let Some(socket) = &read.agent {
            env.0.insert("SSH_AUTH_SOCK".into(), socket.clone());
        }
        *login = Some(read);
        Ok(env)
    }

    async fn start(
        &self,
        connection: &SshConnection,
        target: &SshTarget,
        mux: Mux<'_>,
        command: Option<&str>,
        answers: Option<Answers>,
        cancel: &CancellationToken,
    ) -> Result<Started, SshError> {
        let mut env = self.environment(connection, cancel).await?;
        let prompting = Prompting::of(answers.as_ref());
        let askpass = match answers {
            Some(answers) => Some(
                self.askpass
                    .register(answers)
                    .map_err(|error| SshError::new(SshFailure::Spawn(error.message)))?,
            ),
            None => None,
        };
        if let Some(askpass) = &askpass {
            env.0.extend(askpass.environment());
        }
        let program = testing::external_tool("ssh")
            .map_err(|error| SshError::new(SshFailure::Spawn(error.message)))?;
        let spec = CommandSpec {
            program,
            args: ssh_args(target, prompting, mux, command),
            cwd: PathBuf::from("/"),
            env,
        };
        let child = spawn(spec, &self.guard)
            .map_err(|error| SshError::new(SshFailure::Spawn(error.to_string())))?;
        let (stdin, stdout, stderr, handle) = child.into_parts();
        let tail = Arc::new(Mutex::new(Tail::default()));
        let (printing, printed) = watch::channel(());
        let drain = tokio::spawn(drain(stderr, Arc::clone(&tail), printing));
        Ok(Started {
            askpass,
            stdin,
            stdout,
            handle,
            drain: Some(drain),
            tail,
            printed,
        })
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "one run's target, command, input and context, each used once"
    )]
    pub(crate) async fn run(
        &self,
        connection: &SshConnection,
        target: &SshTarget,
        via: Option<&Path>,
        command: &str,
        input: Input,
        prompts: Option<&PromptRoute>,
        cancel: &CancellationToken,
    ) -> Result<CommandRun, SshError> {
        let started = self
            .start(
                connection,
                target,
                via.map_or(Mux::Alone, Mux::Through),
                Some(command),
                prompts.cloned().map(Answers::Client),
                cancel,
            )
            .await?;
        started.run(input, cancel).await
    }

    pub(crate) fn control_path(&self) -> Result<PathBuf, BackendError> {
        let run_dir = self.askpass.run_dir();
        let unusable = |message: String| {
            BackendError::new(ErrorCode::Unavailable, message).with_reason("ssh_master_unusable")
        };
        ensure_private_dir(run_dir)
            .map_err(|error| unusable(format!("cannot create {}: {error}", run_dir.display())))?;
        check_private(run_dir).map_err(|error| unusable(error.to_string()))?;
        let id = uuid::Uuid::new_v4().simple().to_string();
        let path = run_dir.join(format!("ssh-{}", &id[..12]));
        let bytes = u64::try_from(path.as_os_str().len()).unwrap_or(u64::MAX);
        if bytes > CONTROL_PATH_BYTES {
            return Err(BackendError::limit(
                LimitExceeded {
                    name: "ssh_control_path_bytes",
                    limit: CONTROL_PATH_BYTES,
                    actual: bytes,
                },
                &format!(
                    "the SSH master's socket path {} is too long for a Unix socket:",
                    path.display()
                ),
            ));
        }
        Ok(path)
    }

    pub(crate) async fn start_master(
        &self,
        connection: &SshConnection,
        target: &SshTarget,
        path: &Path,
        answers: Option<Answers>,
        cancel: &CancellationToken,
    ) -> Result<Master, SshError> {
        let Started {
            askpass,
            stdin,
            stdout,
            mut handle,
            drain,
            tail,
            printed: _,
        } = self
            .start(connection, target, Mux::Master(path), None, answers, cancel)
            .await?;
        let deadline = tokio::time::Instant::now() + COMMAND_WITHIN;
        let ready = loop {
            if is_socket(path) {
                break Ok(());
            }
            tokio::select! {
                biased;
                () = cancel.cancelled() => break Err(SshFailure::Cancelled),
                () = tokio::time::sleep_until(deadline) => break Err(SshFailure::TimedOut),
                exit = handle.wait_checked() => break Err(match exit {
                    Ok(exit) => SshFailure::Io(format!(
                        "ssh exited with {exit} before its shared connection was ready"
                    )),
                    Err(error) => SshFailure::Unconfirmed(error.to_string()),
                }),
                () = tokio::time::sleep(MASTER_POLL) => {}
            }
        };
        match ready {
            Ok(()) => Ok(Master {
                path: path.to_owned(),
                askpass,
                stdin,
                stdout,
                handle,
                drain,
            }),
            Err(failure) => {
                drop(stdin);
                Err(fail(askpass, handle, drain, &tail, failure).await)
            }
        }
    }

    pub(crate) async fn spawn_bridge(
        &self,
        connection: &SshConnection,
        target: &SshTarget,
        answers: Option<Answers>,
        cancel: &CancellationToken,
    ) -> Result<OpenedBridge, SshError> {
        let started = self
            .start(
                connection,
                target,
                Mux::Alone,
                Some(&bridge_command()),
                answers,
                cancel,
            )
            .await?;
        started.open(cancel).await
    }
}

struct Started {
    askpass: Option<AskpassRun>,
    stdin: Option<ChildStdin>,
    stdout: ChildStdout,
    handle: SupervisedHandle,
    drain: Option<JoinHandle<()>>,
    tail: Arc<Mutex<Tail>>,
    printed: watch::Receiver<()>,
}

impl Started {
    async fn run(self, input: Input, cancel: &CancellationToken) -> Result<CommandRun, SshError> {
        let Started {
            askpass,
            stdin,
            mut stdout,
            mut handle,
            drain,
            tail,
            printed: _,
        } = self;
        let deadline = tokio::time::Instant::now() + COMMAND_WITHIN;
        let outcome = {
            let work = async {
                let ((), printed) =
                    tokio::try_join!(write_input(stdin, input), read_stdout(&mut stdout))?;
                let exit = handle
                    .wait_checked()
                    .await
                    .map_err(|error| SshFailure::Unconfirmed(error.to_string()))?;
                Ok::<_, SshFailure>((printed, exit))
            };
            tokio::select! {
                biased;
                () = cancel.cancelled() => Err(SshFailure::Cancelled),
                () = tokio::time::sleep_until(deadline) => Err(SshFailure::TimedOut),
                done = work => done,
            }
        };
        finish(askpass, handle, drain, tail, outcome)
            .await
            .map(|(printed, exit, stderr)| CommandRun {
                stdout: printed,
                exit,
                stderr,
            })
    }

    async fn open(self, cancel: &CancellationToken) -> Result<OpenedBridge, SshError> {
        let Started {
            askpass,
            stdin,
            mut stdout,
            mut handle,
            drain,
            tail,
            printed,
        } = self;
        let deadline = tokio::time::Instant::now() + COMMAND_WITHIN;
        let ready = tokio::select! {
            biased;
            () = cancel.cancelled() => Err(SshFailure::Cancelled),
            () = tokio::time::sleep_until(deadline) => Err(SshFailure::TimedOut),
            ready = read_to_ready(&mut stdout) => ready,
        };
        let rest = match ready {
            Ok(rest) => rest,
            Err(failure) => return Err(stop(askpass, &mut handle, drain, &tail, failure).await),
        };
        let Some(stdin) = stdin else {
            let failure = SshFailure::Io("ssh has no stdin".to_owned());
            return Err(stop(askpass, &mut handle, drain, &tail, failure).await);
        };
        let reader = Cursor::new(rest).chain(stdout);
        let stream = tokio::io::join(reader, stdin);
        let options = ClientOptions {
            id: uuid::Uuid::new_v4().to_string(),
            kind: ClientKind::Bridge,
            name: "minicode-host bridge".to_owned(),
            app: None,
            device: None,
            version: None,
            stamp: None,
            grant: None,
            features: vec![
                BINARY_FEATURE.to_owned(),
                TERMINAL_FEATURE.to_owned(),
                GATEWAY_STREAM.to_owned(),
                EDITOR_PREFLIGHT_FEATURE.to_owned(),
            ],
            observer: None,
        };
        let connected = tokio::select! {
            biased;
            () = cancel.cancelled() => Err(SshFailure::Cancelled),
            connected = Client::connect_link(Endpoint::Io(Box::new(stream)), options) => {
                connected.map_err(SshFailure::Connect)
            }
        };
        match connected {
            Ok(client) => Ok(OpenedBridge {
                client,
                owner: BridgeOwner {
                    askpass,
                    handle,
                    drain,
                    tail,
                    printed,
                },
            }),
            Err(failure) => Err(stop(askpass, &mut handle, drain, &tail, failure).await),
        }
    }
}

async fn finish(
    askpass: Option<AskpassRun>,
    handle: SupervisedHandle,
    drain: Option<JoinHandle<()>>,
    tail: Arc<Mutex<Tail>>,
    outcome: Result<(Vec<u8>, ExitInfo), SshFailure>,
) -> Result<(Vec<u8>, ExitInfo, String), SshError> {
    match outcome {
        Ok((printed, exit)) => {
            if let Some(askpass) = &askpass {
                askpass.revoke();
            }
            join_drain(drain, true).await;
            let prompt = askpass.as_ref().and_then(AskpassRun::failure);
            drop(askpass);
            let stderr = lock(&tail).text();
            if let Some(prompt) = prompt
                && exit.code != Some(0)
            {
                return Err(SshError {
                    failure: SshFailure::Io(format!("ssh exited with {exit}")),
                    stderr,
                    cleanup: None,
                    prompt: Some(Box::new(prompt)),
                });
            }
            Ok((printed, exit, stderr))
        }
        Err(failure) => Err(fail(askpass, handle, drain, &tail, failure).await),
    }
}

async fn fail(
    askpass: Option<AskpassRun>,
    mut handle: SupervisedHandle,
    drain: Option<JoinHandle<()>>,
    tail: &Arc<Mutex<Tail>>,
    failure: SshFailure,
) -> SshError {
    if let SshFailure::Unconfirmed(_) = failure {
        let prompt = askpass.as_ref().and_then(AskpassRun::failure).map(Box::new);
        if let Some(askpass) = &askpass {
            askpass.revoke();
        }
        join_drain(drain, false).await;
        drop(askpass);
        return SshError {
            failure,
            stderr: lock(tail).text(),
            cleanup: None,
            prompt,
        };
    }
    stop(askpass, &mut handle, drain, tail, failure).await
}

async fn stop(
    askpass: Option<AskpassRun>,
    handle: &mut SupervisedHandle,
    drain: Option<JoinHandle<()>>,
    tail: &Arc<Mutex<Tail>>,
    failure: SshFailure,
) -> SshError {
    let prompt = askpass.as_ref().and_then(AskpassRun::failure).map(Box::new);
    if let Some(askpass) = &askpass {
        askpass.revoke();
    }
    let cleanup = handle.kill_checked().await;
    join_drain(drain, cleanup.is_ok()).await;
    drop(askpass);
    SshError {
        failure,
        stderr: lock(tail).text(),
        cleanup: cleanup.err().map(|error| error.to_string()),
        prompt,
    }
}

async fn join_drain(drain: Option<JoinHandle<()>>, confirmed: bool) {
    let Some(drain) = drain else {
        return;
    };
    if !confirmed {
        drain.abort();
    }
    let _ = drain.await;
}

fn refusal(stderr: &str) -> Option<&'static str> {
    let stderr = stderr.to_ascii_lowercase();
    if stderr.contains("host key verification failed")
        || stderr.contains("remote host identification has changed")
    {
        return Some("ssh_host_key_refused");
    }
    let login = ["(publickey", "(keyboard-interactive", "(password"];
    if stderr.contains("permission denied") && login.iter().any(|method| stderr.contains(method)) {
        return Some("ssh_auth_refused");
    }
    None
}

fn ssh_args(
    target: &SshTarget,
    prompting: Prompting,
    mux: Mux<'_>,
    command: Option<&str>,
) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec!["-T".into()];
    let sharing: &[&str] = match mux {
        Mux::Alone => &["ControlMaster=no", "ControlPath=none"],
        Mux::Config => {
            args.push("-G".into());
            &["ControlMaster=no", "ControlPath=none"]
        }
        Mux::Local(host) => {
            args.extend(host.ssh_options());
            &["ControlMaster=no", "ControlPath=none"]
        }
        Mux::Master(path) => {
            args.extend(["-M".into(), "-N".into(), "-S".into(), control_arg(path)]);
            &["ControlMaster=yes", "ControlPersist=no"]
        }
        Mux::Through(path) => {
            args.extend(["-S".into(), control_arg(path)]);
            &["ControlMaster=no"]
        }
    };
    let batch = if prompting == Prompting::Nobody {
        "BatchMode=yes"
    } else {
        "BatchMode=no"
    };
    let options = OPTIONS.iter().chain(sharing).copied();
    for option in options.chain([batch, prompting.password_prompts()]) {
        args.push("-o".into());
        args.push(option.into());
    }
    if let Some(port) = target.port {
        args.push("-p".into());
        args.push(port.to_string().into());
    }
    args.push("--".into());
    args.push(target.target.clone().into());
    if let Some(command) = command {
        args.push(command.into());
    }
    args
}

fn control_arg(path: &Path) -> OsString {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    let mut escaped = Vec::with_capacity(path.as_os_str().len());
    for &byte in path.as_os_str().as_bytes() {
        if byte == b'%' {
            escaped.push(b'%');
        }
        escaped.push(byte);
    }
    OsString::from_vec(escaped)
}

async fn write_input(stdin: Option<ChildStdin>, input: Input) -> Result<(), SshFailure> {
    let Some(mut stdin) = stdin else {
        return Ok(());
    };
    let written = match input {
        Input::Empty => Ok(0),
        Input::Spool(mut spool) => tokio::io::copy(&mut spool, &mut stdin).await,
    };
    let closed = match written {
        Ok(_) => stdin.shutdown().await,
        Err(error) => Err(error),
    };
    match closed {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        Err(error) => Err(SshFailure::Io(format!("cannot write to ssh: {error}"))),
    }
}

async fn read_stdout(stdout: &mut ChildStdout) -> Result<Vec<u8>, SshFailure> {
    let mut printed = Vec::new();
    let mut chunk = vec![0; READ_CHUNK];
    loop {
        let read = stdout
            .read(&mut chunk)
            .await
            .map_err(|error| SshFailure::Io(format!("cannot read ssh's output: {error}")))?;
        if read == 0 {
            return Ok(printed);
        }
        printed.extend_from_slice(&chunk[..read]);
        let actual = u64::try_from(printed.len()).unwrap_or(u64::MAX);
        if actual > SSH_OUTPUT_BYTES {
            return Err(SshFailure::Output(LimitExceeded {
                name: "ssh_output_bytes",
                limit: SSH_OUTPUT_BYTES,
                actual,
            }));
        }
    }
}

async fn read_to_ready(stdout: &mut ChildStdout) -> Result<Vec<u8>, SshFailure> {
    let mut seen: Vec<u8> = Vec::new();
    let mut chunk = vec![0; READ_CHUNK];
    loop {
        if let Some(end) = ready_end(&seen) {
            return Ok(seen.split_off(end));
        }
        let before = ready_start_bound(&seen);
        let actual = u64::try_from(before).unwrap_or(u64::MAX);
        if actual > SSH_OUTPUT_BYTES {
            return Err(SshFailure::Output(LimitExceeded {
                name: "ssh_output_bytes",
                limit: SSH_OUTPUT_BYTES,
                actual,
            }));
        }
        let read = stdout
            .read(&mut chunk)
            .await
            .map_err(|error| SshFailure::Io(format!("cannot read the bridge: {error}")))?;
        if read == 0 {
            return Err(SshFailure::NotReady {
                discarded: String::from_utf8_lossy(&seen).into_owned(),
            });
        }
        seen.extend_from_slice(&chunk[..read]);
    }
}

fn ready_end(seen: &[u8]) -> Option<usize> {
    let mut from = 0;
    while let Some(found) = find(&seen[from..], BRIDGE_READY_LINE) {
        let at = from + found;
        if at == 0 || seen[at - 1] == b'\n' {
            return Some(at + BRIDGE_READY_LINE.len());
        }
        from = at + 1;
    }
    None
}

fn ready_start_bound(seen: &[u8]) -> usize {
    seen.len().saturating_sub(BRIDGE_READY_LINE.len())
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

async fn drain(mut stderr: ChildStderr, tail: Arc<Mutex<Tail>>, printing: watch::Sender<()>) {
    let mut chunk = vec![0; READ_CHUNK];
    loop {
        match stderr.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(read) => {
                lock(&tail).push(&chunk[..read]);
                printing.send_replace(());
            }
        }
    }
}

#[derive(Default)]
pub(crate) struct Tail {
    bytes: std::collections::VecDeque<u8>,
    dropped: u64,
}

impl Tail {
    fn push(&mut self, bytes: &[u8]) {
        self.bytes.extend(bytes);
        let keep = usize::try_from(SSH_OUTPUT_BYTES).unwrap_or(usize::MAX);
        let excess = self.bytes.len().saturating_sub(keep);
        if excess > 0 {
            self.bytes.drain(..excess);
            self.dropped = self
                .dropped
                .saturating_add(u64::try_from(excess).unwrap_or(u64::MAX));
        }
    }

    fn text(&mut self) -> String {
        let text = String::from_utf8_lossy(self.bytes.make_contiguous())
            .trim()
            .to_owned();
        if self.dropped == 0 {
            text
        } else {
            format!(
                "{text} [ssh_output_bytes={SSH_OUTPUT_BYTES}; {} earlier bytes omitted]",
                self.dropped
            )
        }
    }
}

fn lock(tail: &Mutex<Tail>) -> std::sync::MutexGuard<'_, Tail> {
    tail.lock().unwrap_or_else(PoisonError::into_inner)
}
