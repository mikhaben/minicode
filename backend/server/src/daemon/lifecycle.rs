use std::path::Path;
use std::process::{ExitCode, Stdio};
use std::time::Duration;

use serde_json::{Map, Value};
use tokio::io::AsyncBufReadExt;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc;

use super::cli::{CliError, Place, out, runtime};
use super::endpoint::{self, DataDir, Ownership};
use super::fault;
use super::payload::build_label;
use minicode_client::{CallError, Client, ClientOptions, ConnectError, Endpoint, EndpointRecord};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::service_budget as budget;
use minicode_kernel::{ClientId, testing};
use minicode_platform::fs::{FileLock, LockError, write_atomic};
use minicode_protocol::backend::{BackendStop, BackendStopParams, BackendStopResult};
use minicode_protocol::{AppId, ByeReason, ClientKind, PROTOCOL_GENERATION};
use minicode_runtime::{Clients, Module, ModuleId, Registrar, WorkFence};

const REQUESTER_LEAVES_WITHIN: Duration = Duration::from_secs(10);

const STOP_WITHIN: Duration = Duration::from_secs(budget::DAEMON_STOP_SECONDS);

const LOCK_POLL: Duration = Duration::from_millis(50);

pub(crate) const CONNECT_WITHIN: Duration = Duration::from_secs(budget::CONNECT_SECONDS);

#[derive(Clone)]
pub(crate) struct StopRequests(mpsc::UnboundedSender<ClientId>);

pub(crate) fn stop_channel() -> (StopRequests, mpsc::UnboundedReceiver<ClientId>) {
    let (requests, requested) = mpsc::unbounded_channel();
    (StopRequests(requests), requested)
}

pub(crate) struct Lifecycle {
    stop: StopRequests,
    fence: WorkFence,
}

impl Lifecycle {
    pub(crate) fn new(stop: StopRequests, fence: WorkFence) -> Lifecycle {
        Lifecycle { stop, fence }
    }
}

impl Module for Lifecycle {
    const ID: ModuleId = "lifecycle";

    fn api(api: &mut Registrar<Self>) {
        api.method::<BackendStop, _, _>(|m, ctx, _params: BackendStopParams| {
            tracing::info!(
                event = "daemon.stop_requested",
                outcome = "ok",
                client_id = ctx.client.id.0.as_str(),
            );
            m.fence.keep_through_stop(ctx.connection);
            let _ = m.stop.0.send(ctx.client.id);
            async { Ok(BackendStopResult {}) }
        });
    }
}

pub(crate) async fn wait_for_requester(clients: &Clients, requester: &ClientId) {
    let mut detached = clients.on_detach();
    let attached = || {
        clients
            .attached(None)
            .iter()
            .any(|client| client.id == *requester)
    };
    let left = async {
        while attached() {
            match detached.recv().await {
                Ok(client_id) if client_id == *requester => return,
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            }
        }
    };
    if tokio::time::timeout(REQUESTER_LEAVES_WITHIN, left)
        .await
        .is_err()
    {
        tracing::info!(
            event = "daemon.stop_wait",
            subsystem = "daemon",
            outcome = "timeout",
            "the client that asked to stop stayed connected: requester_leaves_within={} s",
            REQUESTER_LEAVES_WITHIN.as_secs()
        );
    }
}

pub(crate) fn stop(place: &Place, hold: bool) -> Result<ExitCode, CliError> {
    let runtime = runtime()?;
    let wrote = if hold {
        request_stop(&place.data).map_err(CliError::Failed)?
    } else {
        false
    };
    let stopped = match runtime.block_on(stop_daemon(place, "stop")) {
        Ok(stopped) => stopped,
        Err(error) => {
            if wrote {
                let _ = clear_stop(&place.data);
            }
            return Err(CliError::Failed(error.message));
        }
    };
    out("stopped");
    drop(stopped);
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn stop_requested(data: &DataDir) -> bool {
    data.stop_request().exists()
}

pub(crate) fn request_stop(data: &DataDir) -> Result<bool, String> {
    data.check_tree()
        .and_then(|()| data.ensure_private_tree())
        .map_err(|error| error.to_string())?;
    if stop_requested(data) {
        return Ok(false);
    }
    write_atomic(&data.stop_request(), b"")
        .map_err(|error| format!("cannot write {}: {error}", data.stop_request().display()))?;
    Ok(true)
}

pub(crate) fn clear_stop(data: &DataDir) -> Result<(), String> {
    endpoint::remove_if_present(&data.stop_request())
        .map_err(|error| format!("cannot remove {}: {error}", data.stop_request().display()))
}

pub(crate) fn stopped_refusal(data: &DataDir) -> BackendError {
    BackendError::new(
        ErrorCode::Unavailable,
        format!(
            "the daemon was stopped on this machine ({} exists), so nothing was started; start \
             it there with Start in the app or `minicode-host start --clear-stop`",
            data.stop_request().display()
        ),
    )
    .with_reason("stopped")
}

pub(crate) fn print_refusal(error: &BackendError) {
    match serde_json::to_string(error) {
        Ok(json) => eprintln!("{json}"),
        Err(_) => eprintln!("minicode-host: {}", error.message),
    }
}

const OTHER_GENERATION_ENV: &str = "MINICODE_TEST_OTHER_GENERATION_BUILD";

fn other_generation_in_test(build: &str) -> bool {
    testing::test_mode()
        && std::env::var(OTHER_GENERATION_ENV).is_ok_and(|named| named == build)
        && build != build_label()
}

pub(crate) fn generation_of(record: &EndpointRecord) -> u32 {
    if other_generation_in_test(&record.build) {
        PROTOCOL_GENERATION + 1
    } else {
        record.protocol
    }
}

pub(crate) const LAUNCHER_STOP_WITHIN: Duration = Duration::from_secs(budget::STOP_DAEMON_SECONDS);

fn launcher_command(place: &Place, args: &[&str]) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(place.data.launcher());
    command
        .args(args)
        .arg("--namespace")
        .arg(place.namespace.as_str())
        .arg("--data-dir")
        .arg(place.data.root())
        .arg("--port")
        .arg(place.port.to_string())
        .stdin(Stdio::null())
        .kill_on_drop(true);
    command
}

pub(crate) async fn stop_through_launcher(place: &Place) -> Result<(), String> {
    let launcher = place.data.launcher();
    let mut command = launcher_command(place, &["stop"]);
    command.stdout(Stdio::null()).stderr(Stdio::piped());
    let output = tokio::time::timeout(LAUNCHER_STOP_WITHIN, command.output())
        .await
        .map_err(|_| {
            format!(
                "`{} stop` did not finish within launcher_stop_ms={}",
                launcher.display(),
                LAUNCHER_STOP_WITHIN.as_millis()
            )
        })?
        .map_err(|error| format!("cannot run {}: {error}", launcher.display()))?;
    if output.status.success() {
        return Ok(());
    }
    Err(format!(
        "`{} stop` failed ({}): {}",
        launcher.display(),
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    ))
}

pub(crate) async fn running_work_through_launcher(place: &Place) -> Result<u32, String> {
    let launcher = place.data.launcher();
    let mut child = launcher_command(place, &["api", "sub", "backend.status"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("cannot run {}: {error}", launcher.display()))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| format!("{} gave no output", launcher.display()))?;
    let mut lines = tokio::io::BufReader::new(stdout).lines();
    let line = tokio::time::timeout(CONNECT_WITHIN, lines.next_line()).await;
    let _ = child.kill().await;
    let line = line
        .map_err(|_| {
            format!(
                "`{} api sub backend.status` printed nothing within handshake_ms={}",
                launcher.display(),
                CONNECT_WITHIN.as_millis()
            )
        })?
        .map_err(|error| format!("cannot read {}: {error}", launcher.display()))?
        .ok_or_else(|| {
            format!(
                "`{} api sub backend.status` printed nothing",
                launcher.display()
            )
        })?;
    let snapshot: Value = serde_json::from_str(&line).map_err(|error| {
        format!(
            "`{} api sub backend.status` printed {line:?}: {error}",
            launcher.display()
        )
    })?;
    snapshot["data"]["running"]["total"]
        .as_u64()
        .and_then(|total| u32::try_from(total).ok())
        .ok_or_else(|| {
            format!(
                "`{} api sub backend.status` printed no running work: {line}",
                launcher.display()
            )
        })
}

pub(crate) enum Stop {
    Absent,
    NotRunning(
        #[allow(
            dead_code,
            reason = "held for its Drop: the lock stays taken while the caller keeps the Stop"
        )]
        FileLock,
        Ownership,
    ),
    Stopped(
        #[allow(
            dead_code,
            reason = "held for its Drop: the lock stays taken while the caller keeps the Stop"
        )]
        FileLock,
    ),
}

pub(crate) async fn stop_daemon(place: &Place, command: &str) -> Result<Stop, BackendError> {
    let data = &place.data;
    if let Err(error) = data.check_tree() {
        return Err(match error.fault() {
            Some(fault) => {
                BackendError::new(ErrorCode::Unavailable, fault.message).with_reason(fault.reason)
            }
            None => BackendError::new(ErrorCode::Unavailable, error.to_string())
                .with_reason("data_dir_unreadable"),
        });
    }
    match FileLock::acquire(&data.lock()) {
        Ok(lock) => {
            let owner = data.ownership_locked(place.namespace, &lock);
            return Ok(Stop::NotRunning(lock, owner));
        }
        Err(LockError::Held { .. }) => {}
        Err(LockError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Stop::Absent);
        }
        Err(error) => {
            return Err(BackendError::new(ErrorCode::Unavailable, error.to_string())
                .with_reason("data_dir_unreadable"));
        }
    }
    let client = connect_once(data, command).await.map_err(|error| {
        if let ConnectError::Refused {
            reason: ByeReason::ProtocolMismatch,
            supported,
            ..
        } = &error
        {
            return BackendError::new(
                ErrorCode::Unsupported,
                format!(
                    "the daemon serving {} speaks protocol generation {supported:?}, and this \
                     build speaks {PROTOCOL_GENERATION}, so it refused this stop and nothing was \
                     stopped. Stop it with the build it runs, such as `{} stop` when the service \
                     installed it, or through its service manager",
                    data.root().display(),
                    data.launcher().display()
                ),
            )
            .with_reason("protocol_mismatch");
        }
        BackendError::new(
            ErrorCode::Unavailable,
            format!(
                "another process holds {}, but no daemon answered on {} ({error}); nothing was \
                 stopped. A daemon that is still starting answers in a moment; otherwise stop it \
                 where it runs, in its terminal or its service manager, and see {} and \
                 `minicode-host status`",
                data.lock().display(),
                data.socket().display(),
                data.host_log().display()
            ),
        )
        .with_reason("daemon_unreachable")
    })?;
    let serving = client.welcome().namespace;
    if serving != place.namespace {
        return Err(BackendError::new(
            ErrorCode::Conflict,
            format!(
                "the daemon serving {} is namespace {}, not {}; nothing was stopped",
                data.root().display(),
                serving.as_str(),
                place.namespace.as_str()
            ),
        )
        .with_reason("namespace_mismatch"));
    }
    let asked = tokio::time::timeout(
        STOP_WITHIN,
        client.call::<BackendStop>(BackendStopParams {}),
    )
    .await;
    if let Ok(Err(CallError::Server(mut error))) = asked {
        error.message = format!("the daemon refused to stop: {}", error.message);
        return Err(error);
    }
    drop(client);
    let lock = acquire_within(&data.lock()).await.map_err(|why| {
        BackendError::new(
            ErrorCode::Unavailable,
            format!(
                "asked the daemon to stop, but {why}; it is still running. See {} and \
                 `minicode-host status`",
                data.host_log().display()
            ),
        )
        .with_reason("daemon_stop_failed")
    })?;
    Ok(Stop::Stopped(lock))
}

pub(crate) async fn connect_once(data: &DataDir, command: &str) -> Result<Client, ConnectError> {
    connect_once_as(data, cli_options(command)).await
}

pub(crate) async fn connect_once_as(
    data: &DataDir,
    options: ClientOptions,
) -> Result<Client, ConnectError> {
    if let Some(record) = endpoint::read(data)
        && other_generation_in_test(&record.build)
    {
        return Err(ConnectError::Refused {
            reason: ByeReason::ProtocolMismatch,
            message: format!(
                "{OTHER_GENERATION_ENV} names build {}, so it speaks another generation",
                record.build
            ),
            supported: vec![generation_of(&record)],
        });
    }
    let socket = data.socket();
    let connect = async {
        let stream = tokio::net::UnixStream::connect(&socket)
            .await
            .map_err(|error| {
                ConnectError::Io(format!("cannot connect to {}: {error}", socket.display()))
            })?;
        Client::connect(Endpoint::Io(Box::new(stream)), options).await
    };
    tokio::time::timeout(CONNECT_WITHIN, connect)
        .await
        .map_err(|_| {
            ConnectError::Io(format!(
                "connecting to {} and the handshake took over {} s (handshake_ms={})",
                socket.display(),
                CONNECT_WITHIN.as_secs(),
                CONNECT_WITHIN.as_millis()
            ))
        })?
}

pub(crate) async fn acquire_within(lock: &Path) -> Result<FileLock, String> {
    let deadline = tokio::time::Instant::now() + STOP_WITHIN;
    loop {
        match FileLock::acquire(lock) {
            Ok(guard) => return Ok(guard),
            Err(LockError::Held { pid }) => {
                if tokio::time::Instant::now() >= deadline {
                    let pid = pid.map_or_else(|| "unknown".to_owned(), |pid| pid.to_string());
                    return Err(format!(
                        "a daemon still held {} after {} s (stop_within_ms={}, holder pid \
                         {pid})",
                        lock.display(),
                        STOP_WITHIN.as_secs(),
                        STOP_WITHIN.as_millis()
                    ));
                }
            }
            Err(error) => return Err(error.to_string()),
        }
        tokio::time::sleep(LOCK_POLL).await;
    }
}

pub(crate) fn status(place: &Place) -> Result<ExitCode, CliError> {
    let data = &place.data;
    let namespace = Value::from(place.namespace.as_str());
    let mut line = Map::new();
    if held(&data.lock())? {
        match endpoint::read(data) {
            Some(record) => line = running_line(&record),
            None => {
                line.insert("running".to_owned(), Value::Bool(true));
                line.insert("namespace".to_owned(), namespace);
                if let Some(pid) = FileLock::holder(&data.lock()) {
                    line.insert("pid".to_owned(), Value::from(pid));
                }
            }
        }
    } else {
        line.insert("running".to_owned(), Value::Bool(false));
        line.insert("namespace".to_owned(), namespace);
    }
    let refused = data.check_tree().err().and_then(|error| error.fault());
    let fault = match refused {
        Some(fault) => {
            Some(serde_json::json!({ "reason": fault.reason, "message": fault.message }))
        }
        None => fault::read(data.root())
            .map(serde_json::to_value)
            .transpose()
            .map_err(|error| CliError::Failed(error.to_string()))?,
    };
    if let Some(fault) = fault {
        line.insert("fault".to_owned(), fault);
    }
    if stop_requested(data) {
        line.insert("stopRequested".to_owned(), Value::Bool(true));
    }
    out(&Value::Object(line).to_string());
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn running_line(record: &EndpointRecord) -> Map<String, Value> {
    let mut line = Map::new();
    line.insert("running".to_owned(), Value::Bool(true));
    if let Ok(Value::Object(fields)) = serde_json::to_value(record) {
        line.extend(fields);
    }
    line
}

pub(crate) fn cli_options(command: &str) -> ClientOptions {
    ClientOptions {
        id: format!("cli-{}", uuid::Uuid::new_v4()),
        kind: ClientKind::Cli,
        name: format!("minicode-host {command}"),
        app: Some(AppId::MINICODE),
        device: None,
        version: None,
        stamp: None,
        grant: None,
        features: Vec::new(),
        observer: None,
    }
}

pub(crate) fn held(path: &Path) -> Result<bool, CliError> {
    FileLock::is_held(path)
        .map_err(|error| CliError::Failed(format!("cannot check {}: {error}", path.display())))
}
