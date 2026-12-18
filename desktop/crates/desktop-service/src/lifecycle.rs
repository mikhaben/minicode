use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;

use crate::status::{Fault, Order, RunningBuild, ServiceStatus, State};
use crate::ticket::{self, Attempt};
use crate::{ConnectInfo, HostConfig, HostError, LifecyclePaths, Namespace, ServiceTools, daemon};

const NOT_INSTALLED: &str = "Choose Install and Start to use this Mac.";
const STOPPED: &str = "The shared service is stopped. Choose Start to resume it.";
const FAILED: &str = "The shared service failed.";
const STARTING: &str = "The shared service is starting.";
const BUSY_OTHER_GENERATION: &str = "The installed backend speaks another protocol version and is running work. Update it to connect.";
const INSTALL: [&str; 2] = ["service", "install"];
const AUTOMATIC: &str = "--replace-other-generation";
const CONFIRMED: [&str; 4] = [
    "--interrupt-work",
    "--replace-other-generation",
    "--allow-unordered",
    "--clear-stop",
];
const REPAIR: [&str; 2] = ["--clear-stop", "--replace-other-generation"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalPolicy {
    InstallOnConnect,
    ProbeFirst,
    AttachOnly,
}

impl LocalPolicy {
    pub fn for_product(product: &str, preview: &str, release: LocalPolicy) -> LocalPolicy {
        if product == preview {
            LocalPolicy::AttachOnly
        } else {
            release
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateOutcome {
    Installed,
    Same,
    WaitingForWork,
    NeedsConfirmation(Reason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    IdentityChanged,
    Unordered,
}

trait Control {
    fn status(&self, with_candidate: bool) -> Result<ServiceStatus, HostError>;
    fn connect(
        &self,
        policy: LocalPolicy,
        read: &mut dyn FnMut(&ServiceStatus),
    ) -> Result<ConnectInfo, HostError>;
    fn start(&self) -> Result<ServiceStatus, HostError>;
    fn stop(&self) -> Result<ServiceStatus, HostError>;
    fn restart(&self) -> Result<ServiceStatus, HostError>;
    fn update(&self, confirmed: bool) -> Result<UpdateOutcome, HostError>;
}

pub struct Lifecycle {
    control: Box<dyn Control>,
}

impl Lifecycle {
    pub fn new(config: HostConfig, paths: LifecyclePaths, tools: Arc<dyn ServiceTools>) -> Self {
        let namespace = config.namespace;
        let host = Host {
            config,
            paths,
            tools,
        };
        let control: Box<dyn Control> = match namespace {
            Namespace::Prod => Box::new(Prod(host)),
            Namespace::Dev => Box::new(Dev(host)),
        };
        Self { control }
    }

    pub fn status(&self, with_candidate: bool) -> Result<ServiceStatus, HostError> {
        self.control.status(with_candidate)
    }

    pub fn connect(
        &self,
        policy: LocalPolicy,
        read: &mut dyn FnMut(&ServiceStatus),
    ) -> Result<ConnectInfo, HostError> {
        self.control.connect(policy, read)
    }

    pub fn start(&self) -> Result<ServiceStatus, HostError> {
        self.control.start()
    }

    pub fn stop(&self) -> Result<ServiceStatus, HostError> {
        self.control.stop()
    }

    pub fn restart(&self) -> Result<ServiceStatus, HostError> {
        self.control.restart()
    }

    pub fn update(&self, confirmed: bool) -> Result<UpdateOutcome, HostError> {
        self.control.update(confirmed)
    }
}

struct Host {
    config: HostConfig,
    paths: LifecyclePaths,
    tools: Arc<dyn ServiceTools>,
}

impl Host {
    fn command(&self, args: &[&str]) -> Result<Vec<u8>, HostError> {
        let output = self.tools.process(&self.config, args)?;
        if output.status.success() {
            Ok(output.stdout)
        } else {
            Err(daemon::refusal(&output))
        }
    }

    fn mint(&self) -> Result<Option<ConnectInfo>, HostError> {
        let Attempt::Ticket(ticket) = ticket::mint(&self.config, &*self.tools)? else {
            return Ok(None);
        };
        let endpoint = daemon::endpoint(&self.config)?
            .ok_or_else(|| HostError::new("unavailable", "No endpoint after auth.ticket"))?;
        Ok(Some(ConnectInfo {
            url: format!("ws://127.0.0.1:{}/ws", endpoint.port),
            ticket,
            identity_changed: None,
            status: None,
        }))
    }

    fn payload(&self) -> Result<&Path, HostError> {
        self.config
            .bin
            .parent()
            .and_then(Path::parent)
            .ok_or_else(|| HostError::new("not_installed", "Missing bundled payload directory"))
    }

    fn attach(&self, status: &ServiceStatus) -> Result<ConnectInfo, HostError> {
        if status.state != State::Running {
            return Err(refusal_of(status));
        }
        self.mint()?
            .ok_or_else(|| HostError::new("stopped", STOPPED))
    }
}

fn minted(
    ahead: std::thread::ScopedJoinHandle<'_, Result<Option<ConnectInfo>, HostError>>,
) -> Option<ConnectInfo> {
    ahead.join().ok().and_then(Result::ok).flatten()
}

fn refusal_of(status: &ServiceStatus) -> HostError {
    match status.state {
        State::NotInstalled => HostError::new(
            "not_installed",
            status.damage.as_deref().unwrap_or(NOT_INSTALLED),
        ),
        State::Failed => HostError::new("start_failed", status.fault_message().unwrap_or(FAILED)),
        State::Starting => HostError::new("unavailable", STARTING),
        State::Stopped | State::Running => HostError::new("stopped", STOPPED),
    }
}

fn other_generation(status: &ServiceStatus, failed: Option<&HostError>) -> String {
    let serving = status
        .running_build
        .as_ref()
        .map(|build| build.protocol)
        .or(status.installed_build.as_ref().map(|build| build.protocol));
    let bundled = status
        .candidate
        .as_ref()
        .map(|candidate| candidate.build.protocol);
    let why = failed.map(|error| error.message.as_str()).or_else(|| {
        status
            .update_failed()
            .and_then(|last| last.message.as_deref())
    });
    let mismatch = format!(
        "The installed backend speaks protocol {} and this app speaks {}. Update it to connect.",
        serving.map_or_else(|| "?".to_owned(), |protocol| protocol.to_string()),
        bundled.map_or_else(|| "?".to_owned(), |protocol| protocol.to_string()),
    );
    match why {
        Some(why) => format!("{mismatch} {why}"),
        None => mismatch,
    }
}

fn automatic_failure(error: HostError) -> HostError {
    match error.reason.as_str() {
        "stopped" | "not_installed" | "app_outdated" => error,
        "busy" => HostError::new("unavailable", error.message),
        _ => HostError::new("start_failed", error.message),
    }
}

struct Prod(Host);

impl Prod {
    fn install(&self, flags: &[&str]) -> Result<ServiceStatus, HostError> {
        let args: Vec<&str> = INSTALL.iter().chain(flags).copied().collect();
        ServiceStatus::parse(&self.0.command(&args)?)
    }

    fn verb(&self, args: &[&str]) -> Result<ServiceStatus, HostError> {
        ServiceStatus::parse(&self.0.command(args)?)
    }

    fn identity_changed(&self) -> bool {
        let current = self.0.config.data_dir.join("current");
        if !signed_bundle(&current) {
            return false;
        }
        let tools = &self.0.tools;
        let bundled = self
            .0
            .payload()
            .and_then(|payload| tools.helper_identity(payload));
        let installed = tools.helper_identity(&current);
        match (bundled, installed) {
            (Ok(bundled), Ok(installed)) => bundled != installed,
            _ => true,
        }
    }

    fn retire_intent(&self) {
        let _removed = std::fs::remove_file(&self.0.paths.retired_intent);
    }

    fn connect_beside(
        &self,
        policy: LocalPolicy,
        read: &mut dyn FnMut(&ServiceStatus),
        ahead: std::thread::ScopedJoinHandle<'_, Result<Option<ConnectInfo>, HostError>>,
    ) -> Result<ConnectInfo, HostError> {
        if policy == LocalPolicy::AttachOnly {
            let status = self.status(false)?;
            if status.state != State::Running {
                return Err(refusal_of(&status));
            }
            return minted(ahead).map_or_else(|| self.0.attach(&status), Ok);
        }
        let status = self.status(true)?;
        read(&status);
        if status.stop_requested {
            return Err(HostError::new("stopped", STOPPED));
        }
        let down = !matches!(status.state, State::Running | State::Starting);
        if let Some(damage) = status.damage.as_ref().filter(|_| down) {
            return Err(HostError::new("not_installed", damage.clone()));
        }
        let mut installed = false;
        if status.state == State::NotInstalled {
            if policy == LocalPolicy::ProbeFirst {
                return Err(HostError::new("not_installed", NOT_INSTALLED));
            }
            self.install(&[AUTOMATIC]).map_err(automatic_failure)?;
            installed = true;
        }
        let candidate = status.candidate.as_ref();
        if let Some(candidate) = candidate
            .filter(|candidate| candidate.order == Order::Older && candidate.protocol_differs)
        {
            let installed = status.installed_build.as_ref();
            return Err(HostError::new(
                "app_outdated",
                format!(
                    "Installed build {} (protocol {}) is newer than bundled {} (protocol {}). Update this app; the shared service will not be downgraded.",
                    installed.map_or("?", |build| build.build_id.as_str()),
                    installed.map_or(0, |build| build.protocol),
                    candidate.build.build_id,
                    candidate.build.protocol
                ),
            ));
        }
        let mut failed = None;
        let identity_changed = (status.order() == Some(Order::Newer)
            && status.update_failed().is_none()
            && !installed)
            .then(|| self.identity_changed());
        if identity_changed == Some(false) {
            match self.install(&[AUTOMATIC]) {
                Ok(_) => installed = true,
                Err(error) if error.reason == "running_work" => {
                    if candidate.is_some_and(|candidate| candidate.protocol_differs) {
                        return Err(HostError::new("protocol_mismatch", BUSY_OTHER_GENERATION));
                    }
                }
                Err(error)
                    if error.reason == "busy"
                        && candidate.is_some_and(|candidate| candidate.protocol_differs) =>
                {
                    return Err(automatic_failure(error));
                }
                Err(error) => failed = Some(error),
            }
        }
        if !installed && down {
            self.verb(&["service", "start"])
                .map_err(automatic_failure)?;
        }
        if !installed && candidate.is_some_and(|candidate| candidate.protocol_differs) {
            let mut refusal = HostError::new(
                "protocol_mismatch",
                other_generation(&status, failed.as_ref()),
            );
            refusal.identity_changed = identity_changed;
            return Err(refusal);
        }
        let untouched = !installed && !down && failed.is_none();
        let mut info = match untouched.then(|| minted(ahead)).flatten() {
            Some(info) => info,
            None => self.0.mint()?.ok_or_else(|| {
                failed.map(automatic_failure).unwrap_or_else(|| {
                    HostError::new(
                        "unavailable",
                        "No daemon answered after service start or update",
                    )
                })
            })?,
        };
        info.identity_changed = identity_changed;
        info.status = untouched.then_some(status);
        self.retire_intent();
        Ok(info)
    }
}

fn signed_bundle(root: &Path) -> bool {
    cfg!(target_os = "macos")
        && ["Info.plist", "CodeResources"]
            .iter()
            .any(|file| root.join("darwin-arm64").join(file).exists())
}

impl Control for Prod {
    fn status(&self, with_candidate: bool) -> Result<ServiceStatus, HostError> {
        let payload = match with_candidate {
            true => Some(self.0.payload()?.to_str().ok_or_else(|| {
                HostError::new("unavailable", "The bundled payload path is not UTF-8")
            })?),
            false => None,
        };
        let mut args = vec!["service", "status"];
        if let Some(payload) = payload {
            args.extend(["--candidate", payload]);
        }
        self.verb(&args)
    }

    fn connect(
        &self,
        policy: LocalPolicy,
        read: &mut dyn FnMut(&ServiceStatus),
    ) -> Result<ConnectInfo, HostError> {
        std::thread::scope(|scope| {
            let ahead = scope.spawn(|| self.0.mint());
            self.connect_beside(policy, read, ahead)
        })
    }

    fn start(&self) -> Result<ServiceStatus, HostError> {
        let status = self.status(false)?;
        if status.damage.is_some() || status.state == State::NotInstalled {
            return self.install(&REPAIR);
        }
        self.verb(&["service", "start", "--clear-stop"])
    }

    fn stop(&self) -> Result<ServiceStatus, HostError> {
        self.verb(&["service", "stop"])
    }

    fn restart(&self) -> Result<ServiceStatus, HostError> {
        self.verb(&["service", "restart"])
    }

    fn update(&self, confirmed: bool) -> Result<UpdateOutcome, HostError> {
        if confirmed {
            self.install(&CONFIRMED)?;
            return Ok(UpdateOutcome::Installed);
        }
        match self.status(true)?.order() {
            Some(Order::Newer) => {}
            Some(Order::Unordered) => {
                return Ok(UpdateOutcome::NeedsConfirmation(Reason::Unordered));
            }
            _ => return Ok(UpdateOutcome::Same),
        }
        if self.identity_changed() {
            return Ok(UpdateOutcome::NeedsConfirmation(Reason::IdentityChanged));
        }
        match self.install(&[AUTOMATIC]) {
            Ok(_) => Ok(UpdateOutcome::Installed),
            Err(error) if error.reason == "running_work" => Ok(UpdateOutcome::WaitingForWork),
            Err(error) => Err(error),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Plain {
    running: bool,
    pid: Option<u32>,
    build: Option<String>,
    protocol: Option<u32>,
    fault: Option<Fault>,
    #[serde(default)]
    stop_requested: bool,
}

struct Dev(Host);

impl Control for Dev {
    fn status(&self, _: bool) -> Result<ServiceStatus, HostError> {
        let plain: Plain =
            serde_json::from_slice(&self.0.command(&["status"])?).map_err(|error| {
                HostError::new("unavailable", format!("Invalid status result: {error}"))
            })?;
        let installed = self.0.config.bin.is_file();
        let running_build = match (plain.build, plain.protocol) {
            (Some(build_id), Some(protocol)) => Some(RunningBuild { build_id, protocol }),
            _ => None,
        };
        let state = match (plain.running, &running_build) {
            (true, Some(_)) => State::Running,
            (true, None) => State::Starting,
            (false, _) if !installed => State::NotInstalled,
            (false, _) if plain.stop_requested => State::Stopped,
            (false, _) if plain.fault.is_some() => State::Failed,
            (false, _) => State::Stopped,
        };
        Ok(ServiceStatus {
            namespace: Namespace::Dev,
            state,
            installed,
            loaded: None,
            stop_requested: plain.stop_requested,
            pid: plain.pid,
            phase: None,
            overdue: None,
            fault: plain.fault,
            damage: None,
            installed_build: None,
            running_build,
            running_work: None,
            last_good_build_id: None,
            last_install: None,
            candidate: None,
            candidate_error: None,
            notes: Vec::new(),
        })
    }

    fn connect(
        &self,
        policy: LocalPolicy,
        read: &mut dyn FnMut(&ServiceStatus),
    ) -> Result<ConnectInfo, HostError> {
        let status = self.status(false)?;
        read(&status);
        if policy == LocalPolicy::AttachOnly {
            return self.0.attach(&status);
        }
        if status.stop_requested {
            return Err(HostError::new("stopped", STOPPED));
        }
        if let Some(mut info) = self.0.mint()? {
            info.status = Some(status);
            return Ok(info);
        }
        if !cfg!(debug_assertions) {
            return Err(HostError::new(
                "not_installed",
                "Host service installation is unavailable.",
            ));
        }
        self.0
            .command(&["start"])
            .map_err(|error| HostError::new("start_failed", error.message))?;
        self.0
            .mint()?
            .ok_or_else(|| HostError::new("unavailable", "No daemon answered after start"))
    }

    fn start(&self) -> Result<ServiceStatus, HostError> {
        self.0.command(&["start", "--clear-stop"])?;
        self.status(false)
    }

    fn stop(&self) -> Result<ServiceStatus, HostError> {
        self.0.command(&["stop", "--hold"])?;
        self.status(false)
    }

    fn restart(&self) -> Result<ServiceStatus, HostError> {
        self.0.command(&["stop"])?;
        self.0.command(&["start"])?;
        self.status(false)
    }

    fn update(&self, _: bool) -> Result<UpdateOutcome, HostError> {
        Ok(UpdateOutcome::Same)
    }
}
