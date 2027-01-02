use minicode_kernel::LogCause;
#[path = "setup_update.rs"]
pub(crate) mod update;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use serde_json::Value;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::askpass::{Answers, Password, PromptRoute};
use super::machines::{Machines, NewMachine, StoredMachine, gone, machine_name};
use super::ssh::lan::{self, LocalHost};
use super::ssh::{
    BridgeOwner, Input, OpenedBridge, SshConnection, SshError, SshFailure, SshRunner,
};
use super::upload::{
    PayloadSource, Probed, installed_script, parse_probe, probe_script, reached_install,
    receiver_script, remote_error, stage_path,
};
use minicode_client::{Client, ConnectionState};
use minicode_kernel::build_order::{BuildOrder, strictly_newer};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::testing;
use minicode_platform::service::shell_quote;
use minicode_protocol::backend::{BackendDescribe, NoParams};
use minicode_protocol::remote::{
    Machine, MachineConnection, MachineDescription, MachineProblem, MachineProblemKind,
    SetupOutcome, SetupPhase, SshSetupResult, SshSetupState, SshTarget,
};
use minicode_protocol::settings::{MachineUpdateMode, SettingChange, SettingKey};
use minicode_protocol::{
    BRIDGE_DETACHED_WARNING, BuildStamp, ENVIRONMENT_OFFLINE, Namespace, SSH_PROMPT_FEATURE,
    UNKNOWN_ENVIRONMENT,
};
use minicode_runtime::settings::SettingsService;
use minicode_runtime::{CallContext, ClientRequests, DesktopPresence, TopicItem};
mod bridge_link;
mod install;
mod keeper;
mod local;
#[cfg(test)]
mod tests;

use self::bridge_link::*;

const CONNECT_SAVED: &str = "remote.connect.saved";

pub const RPC_WITHIN: Duration = Duration::from_secs(30);

const RETRY_FIRST: Duration = Duration::from_millis(250);
const RETRY_MAX: Duration = Duration::from_secs(5 * 60);

const STABLE_AFTER: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub(crate) struct Started {
    pub requests: ClientRequests,
    pub desktops: DesktopPresence,
}

#[derive(Clone)]
pub struct RemoteService {
    inner: Arc<Inner>,
}

struct Inner {
    machines: Machines,
    runner: SshRunner,
    payload: Arc<dyn PayloadSource>,
    settings: SettingsService,
    namespace: Namespace,
    started: OnceLock<Started>,
    state: Mutex<State>,
    topic: watch::Sender<TopicItem>,
    version: AtomicU64,
    publishing: tokio::sync::Mutex<()>,
    stop: CancellationToken,
    changed: watch::Sender<()>,
    attached: watch::Sender<()>,
}

#[derive(Default)]
struct State {
    closed: bool,
    active: Option<ActiveSetup>,
    latest: Option<Job>,
    links: HashMap<String, Link>,
    removing: HashSet<String>,
    tasks: Vec<JoinHandle<()>>,
    next_link: u64,
    keepers: HashMap<String, Keeper>,
    attempts: HashMap<String, Attempt>,
    closing: HashMap<String, Closing>,
    parked: HashMap<String, MachineProblem>,
    disconnected: HashSet<String>,
    toggling: HashSet<String>,
    saved_next: HashSet<String>,
    passwords: HashMap<String, Password>,
    updates_tried: HashMap<(String, String), Option<BackendError>>,
    #[cfg(test)]
    seam: Option<update::AttemptSeam>,
}

struct Updating<'a> {
    intent: update::InstallIntent<'a>,
    job: Option<&'a str>,
    machine: Option<&'a str>,
    prompts: Option<&'a PromptRoute>,
    login: Option<Answers>,
}

struct Toggling {
    service: RemoteService,
    machine: String,
}

impl Drop for Toggling {
    fn drop(&mut self) {
        self.service.state().toggling.remove(&self.machine);
    }
}

struct Closing {
    incarnation: u64,
    finished: CancellationToken,
    failed: Option<String>,
}

struct Keeper {
    stop: CancellationToken,
    task: JoinHandle<()>,
}

#[derive(Clone)]
struct Attempt {
    cancel: CancellationToken,
    finished: CancellationToken,
}

struct ActiveSetup {
    job_id: String,
    machine_id: Option<String>,
    cancel: CancellationToken,
    finished: CancellationToken,
    saving: Option<CancellationToken>,
}

struct Job {
    id: String,
    state: watch::Sender<TopicItem>,
    version: u64,
}

struct Link {
    id: u64,
    name: String,
    client: Client,
    running: Running,
    close: CancellationToken,
    finished: CancellationToken,
}

#[derive(Clone)]
struct Running {
    build: String,
    protocol: u32,
    version: Option<String>,
    stamp: Option<BuildStamp>,
}

#[derive(Clone)]
pub struct ConnectedLink {
    pub machine_id: String,
    pub environment_id: String,
    pub name: String,
    pub incarnation: u64,
    pub client: Client,
}

#[derive(Clone, Copy)]
enum By<'a> {
    Setup,
    Keeper(&'a CancellationToken),
}

enum Turn {
    Go(Attempt),
    Wait,
    Stop,
}

#[derive(Clone)]
pub(crate) struct Caller {
    route: PromptRoute,
    desktop: bool,
    cancel: CancellationToken,
}

impl Caller {
    pub(crate) fn of(ctx: &CallContext, job_id: &str) -> Caller {
        Caller {
            route: PromptRoute {
                job_id: job_id.to_owned(),
                client: ctx.client.id.clone(),
                connection: ctx.connection,
                machine_id: None,
            },
            desktop: ctx.client.has_feature(SSH_PROMPT_FEATURE),
            cancel: ctx.cancel.clone(),
        }
    }
}

impl RemoteService {
    pub fn new(
        machines: Machines,
        runner: SshRunner,
        payload: Arc<dyn PayloadSource>,
        settings: SettingsService,
        namespace: Namespace,
    ) -> RemoteService {
        let (topic, _) = watch::channel(TopicItem {
            data: Value::Array(Vec::new()).into(),
            cursor: "0".to_owned(),
        });
        RemoteService {
            inner: Arc::new(Inner {
                machines,
                runner,
                payload,
                settings,
                namespace,
                started: OnceLock::new(),
                state: Mutex::new(State::default()),
                topic,
                version: AtomicU64::new(0),
                publishing: tokio::sync::Mutex::new(()),
                stop: CancellationToken::new(),
                changed: watch::Sender::new(()),
                attached: watch::Sender::new(()),
            }),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn changed(&self) {
        self.inner.changed.send_replace(());
    }

    pub(crate) fn runner(&self) -> &SshRunner {
        &self.inner.runner
    }

    pub(crate) fn machines_store(&self) -> &Machines {
        &self.inner.machines
    }

    pub(crate) fn started(&self) -> Option<&Started> {
        self.inner.started.get()
    }

    pub(crate) async fn start(&self, started: Started) -> Result<(), BackendError> {
        if self.inner.started.set(started.clone()).is_err() {
            return Ok(());
        }
        let saved = self.load_disconnected().await?;
        self.publish().await;
        for machine in saved {
            self.keep(&machine.id);
        }
        Ok(())
    }

    async fn load_disconnected(&self) -> Result<Vec<StoredMachine>, BackendError> {
        let saved = self.inner.machines.list().await?;
        self.state().disconnected = saved
            .iter()
            .filter(|machine| machine.disconnected_at.is_some())
            .map(|machine| machine.id.clone())
            .collect();
        Ok(saved)
    }

    pub(crate) async fn watch_desktops(&self, stop: CancellationToken) {
        let Some(started) = self.started() else {
            return;
        };
        let mut desktops = started.desktops.subscribe();
        let attached = || -> HashSet<(String, i64)> {
            started
                .requests
                .attached(None)
                .into_iter()
                .filter(|client| client.kind.is_interactive())
                .map(|desktop| (desktop.id.0, desktop.connected_at))
                .collect()
        };
        let mut seen = attached();
        loop {
            tokio::select! {
                biased;
                () = stop.cancelled() => return,
                changed = desktops.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
            }
            let none = *desktops.borrow_and_update() == 0;
            if none && self.inner.namespace == Namespace::Dev {
                self.detach_all().await;
            }
            let now = attached();
            if !now.is_subset(&seen) {
                self.inner.attached.send_replace(());
                self.unpark(None).await;
            }
            seen = now;
            self.changed();
        }
    }

    pub(crate) fn retry(&self) {
        self.inner.attached.send_replace(());
    }

    pub(crate) async fn describe(
        &self,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<MachineDescription, BackendError> {
        let stored = self.inner.machines.stored(id).await?;
        let link = {
            let state = self.state();
            state
                .links
                .get(&stored.id)
                .map(|link| (link.client.clone(), link.running.clone()))
        };
        let Some((client, running)) = link else {
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                format!("{} is offline: it has no bridge", stored.name),
            )
            .with_reason("machine_offline"));
        };
        let backend = describe_on(&client, cancel).await?;
        Ok(MachineDescription {
            machine: public(&stored, Some(&running), None),
            protocol: running.protocol,
            backend,
        })
    }

    pub(crate) async fn remove(&self, id: &str) -> Result<(), BackendError> {
        let stored = self.inner.machines.stored(id).await?;
        let saving = self
            .state()
            .active
            .as_ref()
            .filter(|active| active.machine_id.is_none())
            .and_then(|active| active.saving.clone());
        if let Some(settled) = saving {
            settled.cancelled().await;
        }
        let (keeper, setup, link) = {
            let mut state = self.state();
            if !state.removing.insert(stored.id.clone()) {
                return Err(gone());
            }
            state.passwords.remove(&stored.id);
            let keeper = state.keepers.remove(&stored.id);
            if let Some(keeper) = &keeper {
                keeper.stop.cancel();
            }
            let setup = state
                .active
                .as_ref()
                .filter(|active| active.machine_id.as_deref() == Some(stored.id.as_str()))
                .map(|active| {
                    active.cancel.cancel();
                    active.finished.clone()
                });
            (keeper, setup, state.links.remove(&stored.id))
        };
        self.changed();
        if let Some(keeper) = keeper {
            let _ = keeper.task.await;
        }
        if let Some(finished) = setup {
            finished.cancelled().await;
        }
        if let Some(link) = link {
            link.close.cancel();
            link.finished.cancelled().await;
        }
        let deleted = self.inner.machines.delete(&stored.id).await;
        {
            let mut state = self.state();
            state.removing.remove(&stored.id);
            if deleted.is_ok() {
                state.closing.remove(&stored.id);
                state.parked.remove(&stored.id);
                state.updates_tried.retain(|(id, _), _| id != &stored.id);
                state.disconnected.remove(&stored.id);
                state.saved_next.remove(&stored.id);
            }
        }
        if deleted.is_err() {
            self.keep(&stored.id);
        }
        self.changed();
        self.publish().await;
        deleted.map(drop)
    }

    pub(crate) async fn disconnect(&self, id: &str) -> Result<Machine, BackendError> {
        let stored = self.inner.machines.stored(id).await?;
        let (_toggling, attempt, setup, link) = {
            let mut state = self.state();
            if state.removing.contains(&stored.id) {
                return Err(gone());
            }
            let toggling = self.toggle(&mut state, &stored.id)?;
            state.disconnected.insert(stored.id.clone());
            state.passwords.remove(&stored.id);
            let attempt = state.attempts.get(&stored.id).map(|attempt| {
                attempt.cancel.cancel();
                attempt.finished.clone()
            });
            let setup = state
                .active
                .as_ref()
                .filter(|active| active.machine_id.as_deref() == Some(stored.id.as_str()))
                .map(|active| {
                    active.cancel.cancel();
                    active.finished.clone()
                });
            (toggling, attempt, setup, state.links.remove(&stored.id))
        };
        self.changed();
        let saved = self.inner.machines.set_disconnected(&stored.id, true).await;
        if let Some(finished) = attempt {
            finished.cancelled().await;
        }
        if let Some(finished) = setup {
            finished.cancelled().await;
        }
        if let Some(link) = link {
            link.close.cancel();
            link.finished.cancelled().await;
        }
        if saved.is_err() {
            self.state().disconnected.remove(&stored.id);
            self.changed();
        }
        self.publish().await;
        let saved = saved?;
        let problem = self.state().parked.get(&saved.id).cloned();
        Ok(public(&saved, None, problem))
    }

    pub(crate) async fn connect(&self, id: &str) -> Result<Machine, BackendError> {
        let stored = self.inner.machines.stored(id).await?;
        let _toggling = {
            let mut state = self.state();
            if state.removing.contains(&stored.id) {
                return Err(gone());
            }
            self.toggle(&mut state, &stored.id)?
        };
        let saved = self
            .inner
            .machines
            .set_disconnected(&stored.id, false)
            .await?;
        if testing::pause_armed(CONNECT_SAVED) {
            let _ = tokio::task::spawn_blocking(|| testing::pause(CONNECT_SAVED)).await;
        }
        let keeper = {
            let mut state = self.state();
            state.disconnected.remove(&saved.id);
            state.parked.remove(&saved.id);
            state.keepers.remove(&saved.id)
        };
        if let Some(keeper) = keeper {
            keeper.stop.cancel();
            let _ = keeper.task.await;
        }
        self.keep(&saved.id);
        self.changed();
        self.publish().await;
        Ok(public(&saved, None, None))
    }

    fn toggle(&self, state: &mut State, id: &str) -> Result<Toggling, BackendError> {
        if !state.toggling.insert(id.to_owned()) {
            return Err(BackendError::new(
                ErrorCode::Busy,
                "The machine is already being connected or disconnected. Try again.",
            )
            .with_reason("machine_busy"));
        }
        Ok(Toggling {
            service: self.clone(),
            machine: id.to_owned(),
        })
    }

    async fn detach_all(&self) {
        let (setup, attempts, links) = {
            let mut state = self.state();
            if self.available(&state).is_ok() {
                return;
            }
            let setup = state.active.as_ref().map(|active| {
                active.cancel.cancel();
                active.finished.clone()
            });
            let attempts: Vec<CancellationToken> = state
                .attempts
                .values()
                .map(|attempt| {
                    attempt.cancel.cancel();
                    attempt.finished.clone()
                })
                .collect();
            let links: Vec<Link> = state.links.drain().map(|(_, link)| link).collect();
            (setup, attempts, links)
        };
        self.changed();
        if let Some(finished) = setup {
            finished.cancelled().await;
        }
        for finished in attempts {
            finished.cancelled().await;
        }
        for link in &links {
            link.close.cancel();
        }
        for link in links {
            link.finished.cancelled().await;
        }
        self.publish().await;
    }

    pub(crate) async fn stop(&self) {
        let (links, tasks, keepers) = {
            let mut state = self.state();
            state.closed = true;
            let links: Vec<Link> = state.links.drain().map(|(_, link)| link).collect();
            let keepers: Vec<Keeper> = state.keepers.drain().map(|(_, keeper)| keeper).collect();
            (links, std::mem::take(&mut state.tasks), keepers)
        };
        self.inner.stop.cancel();
        self.changed();
        for link in &links {
            link.close.cancel();
        }
        for keeper in keepers {
            let _ = keeper.task.await;
        }
        for task in tasks {
            let _ = task.await;
        }
        let late = std::mem::take(&mut self.state().tasks);
        for task in late {
            let _ = task.await;
        }
    }

    fn forget_link(&self, machine_id: &str, id: u64, finished: &CancellationToken) -> bool {
        let forgotten = {
            let mut state = self.state();
            let forgotten = state
                .links
                .get(machine_id)
                .is_some_and(|link| link.id == id);
            if forgotten {
                state.links.remove(machine_id);
            }
            let failed = state
                .closing
                .get(machine_id)
                .is_some_and(|closing| closing.failed.is_some());
            if !failed {
                state.closing.insert(
                    machine_id.to_owned(),
                    Closing {
                        incarnation: id,
                        finished: finished.clone(),
                        failed: None,
                    },
                );
            }
            forgotten
        };
        self.changed();
        forgotten
    }

    fn closed_link(&self, machine_id: &str, id: u64, cleanup: &Result<(), String>) {
        {
            let mut state = self.state();
            let current = state
                .closing
                .get(machine_id)
                .is_some_and(|closing| closing.incarnation == id && closing.failed.is_none());
            if !current {
                return;
            }
            match cleanup {
                Ok(()) => {
                    state.closing.remove(machine_id);
                }
                Err(why) => {
                    if let Some(closing) = state.closing.get_mut(machine_id) {
                        closing.failed = Some(why.clone());
                    }
                }
            }
        }
        self.changed();
    }

    pub(crate) fn job(&self, job_id: &str) -> Result<watch::Receiver<TopicItem>, BackendError> {
        let state = self.state();
        state
            .latest
            .as_ref()
            .filter(|job| job.id == job_id)
            .map(|job| job.state.subscribe())
            .ok_or_else(|| {
                BackendError::new(ErrorCode::NotFound, "Connection setup has expired")
                    .with_reason("setup_expired")
            })
    }

    pub fn machines(&self) -> watch::Receiver<TopicItem> {
        self.inner.topic.subscribe()
    }

    async fn publish(&self) {
        let _publishing = self.inner.publishing.lock().await;
        let stored = match self.inner.machines.list().await {
            Ok(stored) => stored,
            Err(error) => {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "remote.machines_read",
                    subsystem = "remote",
                    outcome = "error",
                    "cannot read the machines: {}",
                    error.message
                );
                return;
            }
        };
        let list: Vec<Machine> = {
            let state = self.state();
            stored
                .iter()
                .map(|machine| {
                    let link = state.links.get(&machine.id).map(|link| &link.running);
                    public(machine, link, state.parked.get(&machine.id).cloned())
                })
                .collect()
        };
        let version = self.inner.version.fetch_add(1, Ordering::Relaxed) + 1;
        let data = serde_json::to_value(&list).unwrap_or(Value::Array(Vec::new()));
        self.inner.topic.send_replace(TopicItem {
            data: data.into(),
            cursor: version.to_string(),
        });
    }

    fn step(&self, job_id: &str, phase: SetupPhase, message: &str) {
        self.set_job(
            job_id,
            SshSetupState {
                phase,
                message: message.to_owned(),
                machine_id: None,
                outcome: None,
                error: None,
            },
        );
    }

    fn set_job(&self, job_id: &str, value: SshSetupState) {
        let mut state = self.state();
        if let Some(job) = state.latest.as_mut().filter(|job| job.id == job_id) {
            job.version += 1;
            job.state.send_replace(item(&value, job.version));
        }
    }

    fn finish_job(&self, job_id: &str, result: &Result<SshSetupResult, BackendError>) {
        let Err(error) = result else {
            return;
        };
        let ended = {
            let state = self.state();
            state
                .latest
                .as_ref()
                .filter(|job| job.id == job_id)
                .is_some_and(|job| {
                    serde_json::from_value::<SshSetupState>(job.state.borrow().data.to_value())
                        .is_ok_and(|current| current.phase == SetupPhase::Failed)
                })
        };
        if !ended {
            self.set_job(
                job_id,
                SshSetupState {
                    phase: SetupPhase::Failed,
                    message: error.message.clone(),
                    machine_id: None,
                    outcome: None,
                    error: Some(error.clone()),
                },
            );
        }
    }
}

async fn close_bridge(error: BackendError, client: Client, owner: BridgeOwner) -> BackendError {
    drop(client);
    match owner.close().await {
        Ok(()) => error,
        Err(cleanup) => with_cleanup(error, &cleanup),
    }
}

fn with_cleanup(error: BackendError, cleanup: &str) -> BackendError {
    with_note(
        error,
        &format!("; the bridge's SSH tree couldn't be confirmed gone: {cleanup}"),
    )
}

fn with_note(mut error: BackendError, note: &str) -> BackendError {
    let suffix = error.limit.as_ref().map(|limit| format!(" {limit}"));
    error.message = match suffix
        .as_deref()
        .and_then(|suffix| Some((error.message.strip_suffix(suffix)?, suffix)))
    {
        Some((sentence, suffix)) => format!("{sentence}{note}{suffix}"),
        None => format!("{}{note}", error.message),
    };
    error
}

fn public(
    machine: &StoredMachine,
    link: Option<&Running>,
    problem: Option<MachineProblem>,
) -> Machine {
    Machine {
        id: machine.id.clone(),
        name: machine.name.clone(),
        ssh: machine.ssh.clone(),
        environment_id: machine.environment_id.clone(),
        target: machine.target.clone(),
        created_at: machine.created_at,
        connection: if link.is_some() {
            MachineConnection::Connected
        } else if machine.disconnected_at.is_some() {
            MachineConnection::Disconnected
        } else {
            MachineConnection::Offline
        },
        build: link.map(|running| running.build.clone()),
        protocol: link.map(|running| running.protocol),
        version: link.and_then(|running| running.version.clone()),
        stamp: link.and_then(|running| running.stamp.clone()),
        problem,
        history: machine.history.clone(),
    }
}

fn retry_wait(ceiling: Duration) -> Duration {
    ceiling.mul_f64(0.5 + rand::random::<f64>() / 2.0)
}

async fn retry_pause(
    stop: &CancellationToken,
    attached: &mut watch::Receiver<()>,
    wait: Duration,
) -> Option<bool> {
    tokio::select! {
        biased;
        () = stop.cancelled() => None,
        seen = attached.changed() => seen.ok().map(|()| true),
        () = tokio::time::sleep(wait) => Some(false),
    }
}

fn update_due(
    mode: MachineUpdateMode,
    local: &BuildOrder,
    remote: &BuildOrder,
    tried: bool,
) -> bool {
    mode == MachineUpdateMode::Auto && !tried && strictly_newer(local, remote)
}

fn problem_kind(error: &BackendError) -> Option<MachineProblemKind> {
    match error.reason.as_deref()? {
        "ssh_auth_refused" => Some(MachineProblemKind::AuthRefused),
        "ssh_host_key_refused" => Some(MachineProblemKind::HostKeyRefused),
        "protocol_mismatch" => Some(MachineProblemKind::ProtocolMismatch),
        _ => None,
    }
}

fn item(state: &SshSetupState, version: u64) -> TopicItem {
    TopicItem {
        data: serde_json::to_value(state).unwrap_or(Value::Null).into(),
        cursor: version.to_string(),
    }
}

fn sh(script: &str) -> String {
    format!("sh -c {}", shell_quote(script))
}

fn disconnected() -> BackendError {
    BackendError::new(
        ErrorCode::Conflict,
        "The machine is disconnected. Connect it first.",
    )
    .with_reason("machine_disconnected")
}

fn cancelled() -> BackendError {
    BackendError::new(ErrorCode::Cancelled, "The connection setup was cancelled")
        .with_reason("setup_cancelled")
}

fn reconnect_cancelled() -> BackendError {
    BackendError::new(
        ErrorCode::Cancelled,
        "the automatic connection gave way to a setup or a removal",
    )
    .with_reason("reconnect_cancelled")
}

fn is_reservation_refusal(error: &BackendError) -> bool {
    error.code == ErrorCode::Busy
        && matches!(
            error.reason.as_deref(),
            Some("running_work" | "already_reserved" | "reservation_declined")
        )
}

fn install_lost(error: &SshError, stage: Option<&str>) -> BackendError {
    let mut lost = error.to_backend("The remote install");
    if error.prompt.is_some() || matches!(error.failure, SshFailure::Spawn(_)) {
        return lost;
    }
    let left = stage
        .map(|stage| format!(", and its upload stage {} may remain", stage_path(stage)))
        .unwrap_or_default();
    lost.message = format!(
        "{}; the machine may have installed the service{left}",
        lost.message
    );
    lost.uncertain()
}
