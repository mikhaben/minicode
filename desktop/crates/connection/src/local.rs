use std::future::Future;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use gpui::{Context, Entity, Task};
pub use minicode_desktop_service::LocalPolicy;
use minicode_desktop_service::{
    HostConfig, HostError, Lifecycle, LifecyclePaths, Order, Reason, ServiceStatus, ServiceTools,
    State, UpdateOutcome,
};
use minicode_protocol::backend::{BackendStatus, BackendStatusTopic};
use tokio::runtime::Handle;
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::link::{
    ConnectInfo, ConnectInfoSource, ConnectRefusal, InfoError, InfoFuture, MachineStatus,
    RefusalReason,
};
use crate::machines::{MachineId, Machines};
use crate::payload::{Env, bundled_host};

pub const SHARED_PROBE: Duration = Duration::from_secs(2);
pub const IDENTITY_CHANGED: &str = "macOS will ask for its permissions again.";

pub type ToolSource = Arc<dyn Fn() -> Arc<dyn ServiceTools> + Send + Sync>;

#[derive(Clone)]
pub struct LocalPorts {
    pub paths: LifecyclePaths,
    pub config: Result<HostConfig, String>,
    pub tools: ToolSource,
}

impl LocalPorts {
    pub fn bundled(
        paths: LifecyclePaths,
        exe: &Path,
        product: &str,
        env: &Env,
        tools: ToolSource,
    ) -> Self {
        let config = bundled_host(exe, product, env)
            .map(|bin| HostConfig {
                bin,
                namespace: paths.namespace,
                data_dir: paths.data_dir.clone(),
            })
            .map_err(|error| error.to_string());
        Self {
            paths,
            config,
            tools,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalAction {
    Start,
    Stop,
    Restart,
    Update { force: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalBusy {
    Starting,
    Stopping,
    Restarting,
    Updating,
}

impl LocalBusy {
    pub fn as_str(self) -> &'static str {
        match self {
            LocalBusy::Starting => "starting",
            LocalBusy::Stopping => "stopping",
            LocalBusy::Restarting => "restarting",
            LocalBusy::Updating => "updating",
        }
    }

    fn of(action: LocalAction) -> Self {
        match action {
            LocalAction::Start => LocalBusy::Starting,
            LocalAction::Stop => LocalBusy::Stopping,
            LocalAction::Restart => LocalBusy::Restarting,
            LocalAction::Update { .. } => LocalBusy::Updating,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct LocalFailure {
    pub reason: String,
    pub message: String,
}

impl From<HostError> for LocalFailure {
    fn from(error: HostError) -> Self {
        Self {
            reason: error.reason,
            message: error.message,
        }
    }
}

const BUSY: &str = "busy";

fn refusal_reason(reason: &str) -> Option<RefusalReason> {
    match reason {
        "stopped" => Some(RefusalReason::Stopped),
        "not_installed" => Some(RefusalReason::NotInstalled),
        "start_failed" => Some(RefusalReason::StartFailed),
        "app_outdated" => Some(RefusalReason::AppOutdated),
        "protocol_mismatch" => Some(RefusalReason::ProtocolMismatch),
        _ => None,
    }
}

fn lifecycle(ports: &LocalPorts) -> Result<Lifecycle, HostError> {
    let config = ports
        .config
        .clone()
        .map_err(|missing| HostError::new("not_installed", missing))?;
    Ok(Lifecycle::new(config, ports.paths.clone(), (ports.tools)()))
}

#[derive(Default)]
enum ConnectRead {
    #[default]
    Unread,
    Reading(watch::Receiver<Option<ServiceStatus>>),
    Settled(Box<ServiceStatus>),
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

type ConnectJob = JoinHandle<Result<ConnectInfo, InfoError>>;

#[derive(Clone)]
pub struct LocalHost {
    ports: LocalPorts,
    policy: LocalPolicy,
    handle: Handle,
    identity_changed: Arc<AtomicBool>,
    read: Arc<Mutex<ConnectRead>>,
    ahead: Arc<Mutex<Option<ConnectJob>>>,
}

impl LocalHost {
    pub fn new(ports: LocalPorts, policy: LocalPolicy, handle: Handle) -> Self {
        Self {
            ports,
            policy,
            handle,
            identity_changed: Arc::new(AtomicBool::new(false)),
            read: Arc::default(),
            ahead: Arc::default(),
        }
    }

    pub fn start_ahead(&self) {
        let mut ahead = lock(&self.ahead);
        if ahead.is_none() {
            *ahead = Some(self.handle.spawn(self.connect()));
        }
    }

    pub fn connect_read(&self) -> impl Future<Output = Option<ServiceStatus>> + Send + 'static {
        let read = match &*lock(&self.read) {
            ConnectRead::Unread => None,
            ConnectRead::Reading(receiver) => Some(Ok(receiver.clone())),
            ConnectRead::Settled(status) => Some(Err(ServiceStatus::clone(status))),
        };
        async move {
            match read? {
                Err(settled) => Some(settled),
                Ok(mut receiver) => receiver
                    .wait_for(Option::is_some)
                    .await
                    .ok()
                    .and_then(|status| status.clone()),
            }
        }
    }

    pub fn take_settled(&self) -> Option<ServiceStatus> {
        let mut read = lock(&self.read);
        match std::mem::take(&mut *read) {
            ConnectRead::Settled(status) => Some(*status),
            other => {
                *read = other;
                None
            }
        }
    }

    pub fn policy(&self) -> LocalPolicy {
        self.policy
    }

    pub fn identity_changed(&self) -> bool {
        self.identity_changed.load(Ordering::SeqCst)
    }

    fn blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce(&LocalPorts) -> Result<T, HostError> + Send + 'static,
    ) -> impl Future<Output = Result<T, LocalFailure>> + Send + 'static {
        let ports = self.ports.clone();
        let job = self.handle.spawn_blocking(move || work(&ports));
        async move {
            match job.await {
                Ok(result) => result.map_err(LocalFailure::from),
                Err(error) => Err(LocalFailure {
                    reason: "unavailable".into(),
                    message: format!("Local service task failed: {error}"),
                }),
            }
        }
    }

    pub fn inspect(
        &self,
        with_candidate: bool,
    ) -> impl Future<Output = Result<ServiceStatus, LocalFailure>> + Send + 'static {
        self.blocking(move |ports| lifecycle(ports)?.status(with_candidate))
    }

    pub fn act(
        &self,
        action: LocalAction,
    ) -> impl Future<Output = Result<Option<UpdateOutcome>, LocalFailure>> + Send + 'static {
        let identity = self.identity_changed.clone();
        let run = self.blocking(move |ports| {
            let lifecycle = lifecycle(ports)?;
            match action {
                LocalAction::Start => lifecycle.start().map(|_| None),
                LocalAction::Stop => lifecycle.stop().map(|_| None),
                LocalAction::Restart => lifecycle.restart().map(|_| None),
                LocalAction::Update { force } => lifecycle.update(force).map(Some),
            }
        });
        async move {
            let result = run.await;
            match &result {
                Ok(Some(UpdateOutcome::NeedsConfirmation(Reason::IdentityChanged))) => {
                    identity.store(true, Ordering::SeqCst)
                }
                Ok(Some(UpdateOutcome::Installed)) => identity.store(false, Ordering::SeqCst),
                _ => {}
            }
            result
        }
    }

    fn connect(&self) -> impl Future<Output = Result<ConnectInfo, InfoError>> + Send + 'static {
        let policy = self.policy;
        let identity = self.identity_changed.clone();
        let shared = self.read.clone();
        let (seen, receiver) = watch::channel(None);
        *lock(&shared) = match policy {
            LocalPolicy::AttachOnly => ConnectRead::Unread,
            _ => ConnectRead::Reading(receiver),
        };
        let run = self.blocking(move |ports| {
            let started = Instant::now();
            let mut read_after = None;
            let connected = lifecycle(ports)?.connect(policy, &mut |status| {
                read_after = Some(started.elapsed());
                seen.send_replace(Some(status.clone()));
            });
            eprintln!(
                "local connect: service status after {read_after:?}, ticket after {:?}",
                started.elapsed()
            );
            *lock(&shared) = match connected.as_ref().map(|info| info.status.clone()) {
                Ok(Some(status)) if policy != LocalPolicy::AttachOnly => {
                    ConnectRead::Settled(Box::new(status))
                }
                _ => ConnectRead::Unread,
            };
            let changed = match &connected {
                Ok(info) => info.identity_changed,
                Err(refusal) => refusal.identity_changed,
            };
            if let Some(changed) = changed {
                identity.store(changed, Ordering::SeqCst);
            }
            connected
        });
        async move {
            match run.await {
                Ok(info) => Ok(ConnectInfo {
                    url: info.url,
                    ticket: info.ticket,
                }),
                Err(failure) => match refusal_reason(&failure.reason) {
                    Some(reason) => Err(InfoError::Refused(ConnectRefusal {
                        reason,
                        message: failure.message,
                    })),
                    None => Err(InfoError::Unavailable(failure.message)),
                },
            }
        }
    }
}

impl ConnectInfoSource for LocalHost {
    fn connect_info(&self) -> InfoFuture {
        let ahead = lock(&self.ahead).take();
        match ahead {
            Some(job) => Box::pin(async move {
                job.await.unwrap_or_else(|error| {
                    Err(InfoError::Unavailable(format!(
                        "Local connect task failed: {error}"
                    )))
                })
            }),
            None => Box::pin(self.connect()),
        }
    }
}

#[derive(Clone, Copy)]
struct ActionFailure {
    action: LocalAction,
    seen: Option<State>,
}

pub struct LocalController {
    pub info: Option<ServiceStatus>,
    pub error: Option<String>,
    pub busy: Option<LocalBusy>,
    host: LocalHost,
    machines: Entity<Machines>,
    id: MachineId,
    generation: u64,
    reading: Option<u64>,
    failure: Option<ActionFailure>,
    probe: Option<Task<()>>,
    open: bool,
    idle_attempted: bool,
    updating: bool,
    _status: Option<Task<()>>,
}

impl LocalController {
    pub fn new(
        host: LocalHost,
        machines: Entity<Machines>,
        id: MachineId,
        cx: &mut Context<Self>,
    ) -> Self {
        host.start_ahead();
        machines.update(cx, |machines, cx| {
            machines.connect_local_service(id.clone(), host.clone(), cx)
        });
        cx.observe(&machines, |this, _, cx| this.watch(cx)).detach();
        let status = machines
            .read(cx)
            .subscribe::<BackendStatusTopic>(&id, Default::default())
            .ok()
            .map(|mut feed| {
                cx.spawn(async move |this, cx| {
                    while let Some(step) = feed.next().await {
                        let status = match step {
                            Ok(
                                minicode_client::Step::Snapshot { data, .. }
                                | minicode_client::Step::Event { data, .. },
                            ) => data,
                            _ => continue,
                        };
                        if this
                            .update(cx, |this, cx| this.backend(&status, cx))
                            .is_err()
                        {
                            return;
                        }
                    }
                })
            });
        let mut controller = Self {
            info: None,
            error: None,
            busy: None,
            host,
            machines,
            id,
            generation: 0,
            reading: None,
            failure: None,
            probe: None,
            open: false,
            idle_attempted: false,
            updating: false,
            _status: status,
        };
        controller.first_read(cx);
        controller.watch(cx);
        controller
    }

    pub fn host(&self) -> &LocalHost {
        &self.host
    }

    pub fn id(&self) -> &MachineId {
        &self.id
    }

    pub fn identity_changed(&self) -> bool {
        self.host.identity_changed()
    }

    pub fn inspect(&mut self, cx: &mut Context<Self>) {
        self.read(true, cx);
    }

    fn read(&mut self, with_candidate: bool, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        self.reading = Some(generation);
        let read = self.host.inspect(with_candidate);
        cx.spawn(async move |this, cx| {
            let result = read.await;
            let _gone = this.update(cx, |this, cx| this.settle_read(generation, result, cx));
        })
        .detach();
    }

    fn first_read(&mut self, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        self.reading = Some(generation);
        let host = self.host.clone();
        let shared = host.connect_read();
        cx.spawn(async move |this, cx| {
            let result = match shared.await {
                Some(status) => Ok(status),
                None => host.inspect(true).await,
            };
            let _gone = this.update(cx, |this, cx| this.settle_read(generation, result, cx));
        })
        .detach();
    }

    fn adopt(&mut self, status: ServiceStatus, cx: &mut Context<Self>) {
        self.generation += 1;
        self.settle_read(self.generation, Ok(status), cx);
    }

    fn settle_read(
        &mut self,
        generation: u64,
        result: Result<ServiceStatus, LocalFailure>,
        cx: &mut Context<Self>,
    ) {
        if self.reading == Some(generation) {
            self.reading = None;
        }
        if self.generation != generation {
            return;
        }
        match result {
            Ok(mut status) => {
                let earlier = self.info.take();
                if let Some(earlier) = &earlier {
                    status.keep_candidate_of(earlier);
                }
                let came_up = status.state == State::Running
                    && earlier.is_none_or(|earlier| earlier.state != State::Running);
                self.settle_failure(status.state);
                self.info = Some(status);
                if came_up && self.refused(cx) {
                    self.machines.read(cx).reconnect(&self.id);
                }
            }
            Err(failure) => {
                self.failure = None;
                self.error = Some(failure.message);
            }
        }
        self.watch(cx);
        cx.notify();
    }

    pub fn act(&mut self, action: LocalAction, cx: &mut Context<Self>) {
        if self.busy.is_some() {
            return;
        }
        self.generation += 1;
        self.failure = None;
        self.error = None;
        self.busy = Some(LocalBusy::of(action));
        self.updating = matches!(action, LocalAction::Update { .. });
        let run = self.host.act(action);
        cx.spawn(async move |this, cx| {
            let result = run.await;
            let _gone = this.update(cx, |this, cx| {
                this.busy = None;
                this.updating = false;
                match result {
                    Ok(None | Some(UpdateOutcome::Installed)) => {
                        this.machines.read(cx).reconnect(&this.id)
                    }
                    Ok(Some(_)) => {}
                    Err(failure) if failure.reason == BUSY => this.reread_later(cx),
                    Err(failure) => {
                        this.failure = Some(ActionFailure { action, seen: None });
                        this.error = Some(failure.message);
                    }
                }
                this.inspect(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Some(failure) = self.failure.take() {
            self.act(failure.action, cx);
            return;
        }
        self.error = None;
        self.inspect(cx);
        self.machines.read(cx).reconnect(&self.id);
        cx.notify();
    }

    fn settle_failure(&mut self, state: State) {
        match self.failure.as_mut() {
            None => self.error = None,
            Some(failure) => match failure.seen {
                None => failure.seen = Some(state),
                Some(seen) if seen != state => {
                    self.failure = None;
                    self.error = None;
                }
                Some(_) => {}
            },
        }
    }

    fn reread_later(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SHARED_PROBE).await;
            let _gone = this.update(cx, |this, cx| this.inspect(cx));
        })
        .detach();
    }

    fn backend(&mut self, status: &BackendStatus, cx: &mut Context<Self>) {
        let work = status.running.total;
        if let Some(info) = self.info.as_mut()
            && info.running_work != Some(work)
        {
            info.running_work = Some(work);
            cx.notify();
        }
        if work != 0 {
            self.idle_attempted = false;
            return;
        }
        let waiting = self.info.as_ref().is_some_and(|info| {
            info.order() == Some(Order::Newer)
                && info.update_failed().is_none()
                && !info.stop_requested
        });
        if !waiting || self.idle_attempted || self.updating || self.busy.is_some() {
            return;
        }
        self.idle_attempted = true;
        self.updating = true;
        let run = self.host.act(LocalAction::Update { force: false });
        cx.spawn(async move |this, cx| {
            let result = run.await;
            let _gone = this.update(cx, |this, cx| {
                this.updating = false;
                if matches!(result, Ok(Some(UpdateOutcome::Installed))) {
                    this.machines.read(cx).reconnect(&this.id);
                }
                this.inspect(cx);
            });
        })
        .detach();
    }

    fn refused(&self, cx: &Context<Self>) -> bool {
        matches!(
            self.machines.read(cx).status(&self.id),
            Some(MachineStatus::Failed { reason, .. })
                if matches!(reason.as_str(), "stopped" | "not_installed" | "start_failed")
        )
    }

    fn not_running(&self) -> bool {
        self.info
            .as_ref()
            .is_some_and(|info| info.state != State::Running)
    }

    fn watch(&mut self, cx: &mut Context<Self>) {
        let open = matches!(
            self.machines.read(cx).status(&self.id),
            Some(MachineStatus::Open { .. })
        );
        if self.open != open {
            self.open = open;
            match self.host.take_settled().filter(|_| open) {
                Some(status) => self.adopt(status, cx),
                None => self.inspect(cx),
            }
        }
        if !self.refused(cx) && !self.not_running() {
            self.probe = None;
            return;
        }
        if self.probe.is_some() {
            return;
        }
        self.probe = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(SHARED_PROBE).await;
                let probed = this.update(cx, |this, cx| {
                    if this.reading.is_none() {
                        this.read(false, cx);
                    }
                });
                if probed.is_err() {
                    return;
                }
            }
        }));
    }
}
