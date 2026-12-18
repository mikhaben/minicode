use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

mod control;
mod install;
mod order;
mod outcome;
mod preflight;
mod status;

pub(crate) use control::{BridgeStart, bridge_start};
pub(crate) use install::install;
pub use install::running_work;
pub(crate) use status::{ServiceStatus, StatusOptions};

use control::NotServing;
use outcome::{LastInstall, Outcome};

use super::cli::{CliError, Place, out, runtime};
use super::compose;
use super::endpoint::{DataDir, Ownership, TreeError};
use super::fault::{self, FAULT_EXIT, Fault};
use super::lifecycle::{self, Stop};
use super::payload::{
    self, HOST_FILE, Identity, Installed, Payload, PayloadError, native_target, read_payload,
};
use super::serve;
use minicode_client::{CallError, Client, ConnectError};
use minicode_harness::api::VERSION_TIMEOUT;
use minicode_kernel::build_order::Standing;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::service_budget as budget;
use minicode_kernel::{EnvMap, GuardConfig, testing};
use minicode_platform::fs::{
    FileLock, FsError, LockError, check_private, current_uid, ensure_private_dir,
};
use minicode_platform::process::run_probe;
use minicode_platform::service::{
    LABEL, Registered, ServiceHost, ServiceSpec, TOOL_WITHIN, UNIT, service_path, shell_quote,
};
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::backend::{
    BackendReleaseUpdate, BackendReserveUpdate, BackendStop, BackendStopParams, NoParams,
    ReserveDeclined, ReserveUpdateParams, RunningWork, WorkHolder,
};
use minicode_protocol::{ByeReason, Namespace, PROTOCOL_GENERATION};
use minicode_runtime::backend::meta::recorded_environment;

const HOLDER_LABELS: usize = 3;

pub const PRE_WITHIN: Duration = Duration::from_secs(budget::PRE_SECONDS);

pub const FORWARD_WITHIN: Duration = Duration::from_secs(budget::FORWARD_SECONDS);

pub const RECOVER_WITHIN: Duration = Duration::from_secs(budget::RECOVER_SECONDS);

pub const INSTALL_WITHIN: Duration =
    Duration::from_secs(PRE_WITHIN.as_secs() + FORWARD_WITHIN.as_secs() + RECOVER_WITHIN.as_secs());

pub(crate) struct InstallOptions {
    pub place: Place,
    pub expect_build: Option<String>,
    pub expect_environment: Option<String>,
    pub allow_unordered: bool,
    pub replace_other_generation: bool,
    pub interrupt_work: bool,
    pub clear_stop: bool,
}

pub(crate) struct UninstallOptions {
    pub place: Place,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ServiceError {
    pub error: BackendError,
    pub exit: u8,
}

impl From<BackendError> for ServiceError {
    fn from(error: BackendError) -> ServiceError {
        ServiceError { error, exit: 1 }
    }
}

pub(super) fn unavailable(reason: &'static str, message: impl Into<String>) -> ServiceError {
    BackendError::new(ErrorCode::Unavailable, message)
        .with_reason(reason)
        .into()
}

fn payload_failure(error: PayloadError) -> ServiceError {
    unavailable("payload_invalid", error.message)
}

pub(crate) fn run(place: Place, command: ServiceCommand) -> Result<ExitCode, CliError> {
    let runtime = runtime()?;
    match command {
        ServiceCommand::Install {
            expect_build,
            expect_environment,
            allow_unordered,
            replace_other_generation,
            interrupt_work,
            clear_stop,
        } => {
            if place.namespace == Namespace::Dev {
                return Err(CliError::Usage(
                    "dev namespace never installs a service".to_owned(),
                ));
            }
            let options = InstallOptions {
                place,
                expect_build,
                expect_environment,
                allow_unordered,
                replace_other_generation,
                interrupt_work,
                clear_stop,
            };
            match runtime.block_on(install(options)) {
                Ok(status) => print_json(&status),
                Err(error) => Ok(refused(&error)),
            }
        }
        ServiceCommand::Uninstall => {
            match runtime.block_on(uninstall(UninstallOptions { place })) {
                Ok(lines) => {
                    out(&lines.join("\n"));
                    Ok(ExitCode::SUCCESS)
                }
                Err(error) => Ok(refused(&error)),
            }
        }
        ServiceCommand::Status { candidate } => {
            match runtime.block_on(status::status(StatusOptions { place, candidate })) {
                Ok(status) => print_json(&status),
                Err(error) => Ok(refused(&error)),
            }
        }
        ServiceCommand::Start { clear_stop } => {
            let place = service_place(place, "start")?;
            printed(runtime.block_on(control::start(&place, clear_stop)))
        }
        ServiceCommand::Stop => {
            let place = service_place(place, "stop")?;
            printed(runtime.block_on(control::stop(&place)))
        }
        ServiceCommand::Restart => {
            let place = service_place(place, "restart")?;
            printed(runtime.block_on(control::restart(&place)))
        }
    }
}

fn service_place(place: Place, verb: &str) -> Result<Place, CliError> {
    if place.namespace == Namespace::Dev {
        return Err(CliError::Usage(format!(
            "dev namespace has no service to {verb}; use `minicode-host {verb}`"
        )));
    }
    Ok(place)
}

fn printed(result: Result<ServiceStatus, ServiceError>) -> Result<ExitCode, CliError> {
    match result {
        Ok(status) => print_json(&status),
        Err(error) => Ok(refused(&error)),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, clap::Subcommand)]
pub(crate) enum ServiceCommand {
    Install {
        #[arg(long)]
        expect_build: Option<String>,
        #[arg(
            long,
            help = "Refuse unless the data folder's database records this environment id"
        )]
        expect_environment: Option<String>,
        #[arg(long)]
        allow_unordered: bool,
        #[arg(
            long,
            help = "Replace an idle daemon of another protocol generation through the installed \
                    launcher"
        )]
        replace_other_generation: bool,
        #[arg(long, help = "Stop a daemon that runs work instead of refusing")]
        interrupt_work: bool,
        #[arg(long, help = "Remove a Stop's request, then install and start")]
        clear_stop: bool,
    },
    Uninstall,
    Status {
        #[arg(
            long,
            help = "Compare the payload in this folder with the installed build"
        )]
        candidate: Option<PathBuf>,
    },
    #[command(about = "Start the login service and wait until the daemon serves")]
    Start {
        #[arg(long, help = "Remove a Stop's request first")]
        clear_stop: bool,
    },
    #[command(about = "Stop the daemon and keep it stopped until a Start")]
    Stop,
    #[command(about = "Stop the daemon, then start the login service again")]
    Restart,
}

fn print_json(status: &ServiceStatus) -> Result<ExitCode, CliError> {
    let json =
        serde_json::to_string(status).map_err(|error| CliError::Failed(error.to_string()))?;
    out(&json);
    Ok(ExitCode::SUCCESS)
}

fn refused(error: &ServiceError) -> ExitCode {
    match serde_json::to_string(&error.error) {
        Ok(json) => eprintln!("{json}"),
        Err(_) => eprintln!("minicode-host: {}", error.error.message),
    }
    ExitCode::from(error.exit)
}

pub(super) fn service_host() -> Result<ServiceHost, ServiceError> {
    let passwd = minicode_platform::passwd_entry();
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
        .or(passwd.home)
        .ok_or_else(|| unavailable("home_unknown", "HOME is not set and the user has none"))?;
    let user = passwd
        .name
        .and_then(|name| name.into_string().ok())
        .or_else(|| std::env::var("USER").ok().filter(|user| !user.is_empty()))
        .ok_or_else(|| unavailable("user_unknown", "cannot tell this user's name"))?;
    Ok(ServiceHost::new(home, current_uid(), user))
}

pub(super) fn lock_service(host: &ServiceHost, command: &str) -> Result<FileLock, ServiceError> {
    let folder = host.home().join(".minicode");
    let path = folder.join("service.lock");
    let unusable = |message: String| unavailable("service_lock_unusable", message);
    testing::require_contained(&path).map_err(|error| unusable(error.to_string()))?;
    ensure_private_dir(&folder)
        .map_err(|error| unusable(format!("cannot create {}: {error}", folder.display())))?;
    check_private(&folder).map_err(|error| unusable(error.to_string()))?;
    match check_private(&path) {
        Ok(()) => {}
        Err(FsError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(unusable(error.to_string())),
    }
    match FileLock::acquire_noted(&path, command) {
        Ok(lock) => Ok(lock),
        Err(LockError::Held { pid }) => {
            let holder = match (pid, FileLock::holder_note(&path)) {
                (Some(pid), Some(note)) => format!("`minicode-host {note}` (pid {pid})"),
                (Some(pid), None) => format!("pid {pid}"),
                (None, Some(note)) => format!("`minicode-host {note}`"),
                (None, None) => "another process".to_owned(),
            };
            Err(BackendError::new(
                ErrorCode::Busy,
                format!(
                    "another service install or uninstall is running: {holder} holds {}; run \
                     this again once it ends",
                    path.display()
                ),
            )
            .with_reason("service_install_running")
            .into())
        }
        Err(error) => Err(unusable(error.to_string())),
    }
}

pub(super) fn tree_refusal(error: TreeError) -> ServiceError {
    match error.fault() {
        Some(fault) => unavailable(fault.reason, fault.message),
        None => unavailable("data_dir_unusable", error.to_string()),
    }
}

fn other_namespace(data: &DataDir, owner: &str) -> ServiceError {
    BackendError::new(
        ErrorCode::Conflict,
        format!(
            "{} belongs to namespace {owner}; the service runs the prod namespace, so choose \
             another data directory",
            data.root().display()
        ),
    )
    .with_reason("namespace_mismatch")
    .into()
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    Install,
    Uninstall,
    Bridge,
    Start,
    Stop,
}

impl Action {
    fn as_str(self) -> &'static str {
        match self {
            Action::Install => "install",
            Action::Uninstall => "uninstall",
            Action::Bridge => "bridge",
            Action::Start => "start",
            Action::Stop => "stop",
        }
    }
}

pub(super) fn check_registered(
    host: &ServiceHost,
    place: &Place,
    action: Action,
) -> Result<bool, ServiceError> {
    let (program, registered_dir, namespace) = match host.registered() {
        Registered::Missing => return Ok(true),
        Registered::Foreign { .. } if action == Action::Install => return Ok(false),
        Registered::Foreign { program } => {
            return Err(BackendError::new(
                ErrorCode::Conflict,
                format!(
                    "the login service {} runs {program}, another program, so {} left it and \
                     the daemon alone; remove it with that program's own uninstall, or by hand \
                     with `{}`",
                    host.unit_file().display(),
                    action.as_str(),
                    host.manual_removal()
                ),
            )
            .with_reason("service_owner_unknown")
            .into());
        }
        Registered::Unknown(why) => return Err(owner_unknown(host, &why)),
        Registered::Minicode {
            program,
            data_dir,
            namespace,
        } => (program, data_dir, namespace),
    };
    let registered = DataDir::new(registered_dir);
    let ours = program == registered.launcher()
        || native_target()
            .is_some_and(|target| program == payload::service_program(&registered, target, true));
    if !ours {
        return Err(owner_unknown(
            host,
            &format!(
                "it runs {}, which isn't the launcher or app bundle of {}",
                program.display(),
                registered.root().display()
            ),
        ));
    }
    let same = testing::resolve(registered.root()) == testing::resolve(place.data.root())
        && namespace == place.namespace.as_str();
    if same {
        return Ok(false);
    }
    let recovery = if namespace == Namespace::Prod.as_str() {
        format!(
            "minicode-host --namespace prod --data-dir {} service uninstall",
            shell_quote(&registered.root().to_string_lossy())
        )
    } else {
        host.manual_removal()
    };
    Err(BackendError::new(
        ErrorCode::Conflict,
        format!(
            "the login service {} is registered for namespace {namespace} with data directory \
             {}, and this {} is for namespace {} with data directory {}; a user has one \
             service, so nothing was changed. To move it, first remove that registration: {}",
            host.unit_file().display(),
            registered.root().display(),
            action.as_str(),
            place.namespace.as_str(),
            place.data.root().display(),
            recovery
        ),
    )
    .with_reason("service_other_data_dir")
    .into())
}

pub(super) async fn check_loaded_without_file(host: &ServiceHost) -> Result<(), ServiceError> {
    if host.loaded().await? {
        return Err(owner_unknown(
            host,
            &format!(
                "the service manager has {LABEL} / {UNIT} loaded, but {} doesn't exist",
                host.unit_file().display()
            ),
        ));
    }
    Ok(())
}

fn owner_unknown(host: &ServiceHost, why: &str) -> ServiceError {
    BackendError::new(
        ErrorCode::Conflict,
        format!(
            "cannot tell what the login service runs ({why}), so the registration, its daemon \
             and the runtime were left alone. Inspect {}; if it isn't needed, remove the \
             registration with `{}`, or restore it, then run this again",
            host.unit_file().display(),
            host.manual_removal()
        ),
    )
    .with_reason("service_owner_unknown")
    .into()
}

enum Running {
    None(FileLock),
    Answering(Client),
    OtherGeneration(Vec<u32>),
    Unreachable(String),
}

async fn running(data: &DataDir, namespace: Namespace) -> Result<Running, ServiceError> {
    let mut waited = false;
    loop {
        match FileLock::acquire(&data.lock()) {
            Ok(lock) => return Ok(Running::None(lock)),
            Err(LockError::Held { .. }) => {}
            Err(error) => return Err(unavailable("data_dir_unreadable", error.to_string())),
        }
        if waited {
            break;
        }
        control::wait_booted(data).await?;
        waited = true;
    }
    let client = match lifecycle::connect_once(data, "service install").await {
        Err(ConnectError::Refused {
            reason: ByeReason::ProtocolMismatch,
            supported,
            ..
        }) => return Ok(Running::OtherGeneration(supported)),
        Err(error) => return Ok(Running::Unreachable(error.to_string())),
        Ok(client) => client,
    };
    if client.welcome().namespace != namespace {
        return Err(other_namespace(data, client.welcome().namespace.as_str()));
    }
    Ok(Running::Answering(client))
}

pub(super) fn check_ownership(
    data: &DataDir,
    namespace: Namespace,
    lock: &FileLock,
) -> Result<(), ServiceError> {
    match data.ownership_locked(namespace, lock) {
        Ownership::Ours | Ownership::Fresh => Ok(()),
        Ownership::Other(owner) => Err(other_namespace(data, &owner)),
        Ownership::ForeignDatabase => Err(BackendError::new(
            ErrorCode::Conflict,
            format!(
                "{} is not a Minicode database; choose another data directory",
                data.db().display()
            ),
        )
        .with_reason("foreign_database")
        .into()),
        Ownership::Unknown(why) => Err(BackendError::new(
            ErrorCode::Conflict,
            format!(
                "cannot tell which namespace owns {} ({why}); run `minicode-host start \
                 --data-dir {}` once so its database records its namespace, or choose another \
                 data directory",
                data.root().display(),
                data.root().display()
            ),
        )
        .with_reason("namespace_unknown")
        .into()),
    }
}

pub fn left_behind(stopped: bool, loaded: Option<bool>) -> String {
    let mut left = Vec::new();
    if stopped {
        left.push("the old daemon was stopped".to_owned());
    }
    left.push(match loaded {
        Some(false) => format!("the service registered as {LABEL} / {UNIT} was unloaded"),
        Some(true) => "the service is loaded; the service manager retries this build until its \
                       restart cap"
            .to_owned(),
        None => "the service state is unknown".to_owned(),
    });
    left.join(", ")
}

fn after(mut error: ServiceError, stopped: bool, loaded: Option<bool>) -> ServiceError {
    error.error.message = format!("{}; {}", error.error.message, left_behind(stopped, loaded));
    error
}

fn noted(mut error: ServiceError, note: &str) -> ServiceError {
    error.error.message = format!("{}; {note}", error.error.message);
    error
}

fn expired(what: &str, budget: Duration, name: &str) -> ServiceError {
    BackendError::new(
        ErrorCode::Timeout,
        format!(
            "{what} did not finish within {} s ({name}={})",
            budget.as_secs(),
            budget.as_millis()
        ),
    )
    .with_reason("install_timeout")
    .into()
}

pub(crate) async fn uninstall(o: UninstallOptions) -> Result<Vec<String>, ServiceError> {
    let place = &o.place;
    let data = &place.data;
    let service = match place.namespace {
        Namespace::Dev => None,
        Namespace::Prod => {
            let host = service_host()?;
            let lock = lock_service(&host, "service uninstall")?;
            if check_registered(&host, place, Action::Uninstall)? {
                check_loaded_without_file(&host).await?;
            }
            Some((host, lock))
        }
    };
    let stop = lifecycle::stop_daemon(place, "service uninstall").await?;
    let stopped = match &stop {
        Stop::NotRunning(_, Ownership::Other(owner)) => {
            return Err(other_namespace(data, owner));
        }
        Stop::Stopped(_) => true,
        Stop::Absent | Stop::NotRunning(..) => false,
    };
    let notes = match &service {
        Some((host, _)) => match host.remove().await {
            Ok(notes) => notes,
            Err(error) => {
                let loaded = host.loaded().await.ok();
                return Err(noted(
                    after(error.into(), stopped, loaded),
                    "the registration may be partly removed, and running this again finishes it",
                ));
            }
        },
        None => Vec::new(),
    };
    drop(stop);
    let mut lines = vec![
        "The host is stopped and will not start automatically.".to_owned(),
        format!(
            "Sessions, logs and device credentials are kept in {}. Delete that directory only if \
             you want to erase them.",
            data.root().display()
        ),
    ];
    lines.extend(notes);
    Ok(lines)
}
