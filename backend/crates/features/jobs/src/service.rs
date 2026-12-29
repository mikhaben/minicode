pub(crate) mod follow;
mod recovery;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use minicode_kernel::Clock;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::jobs::{
    JobBatteryState, JobFollowEvent, JobOutcome, JobRole, JobStartedParams, JobStartedResult,
    JobStatus, JobStopBy, JobStopParams, JobStopResult, JobSubmitParams, JobSubmitResult,
    JobsActiveState, JobsFinished, ProcessRef,
};
use minicode_protocol::settings::{JobsBatteryPolicy, SettingChange, SettingKey};
use minicode_protocol::{AppId, ClientKind, Method};
use minicode_runtime::settings::SettingsService;
use minicode_runtime::{CallContext, TopicItem, WorkFence, WorkKind, WorkLease, app_mismatch};
use tokio::sync::{Mutex, Notify, broadcast, mpsc, watch};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

pub(crate) use self::follow::JobsFollowHandler;
use self::follow::{
    check_local_owner, detect_default_slots, queue_position_of, submit_fingerprint,
    validate_job_id, validate_submit,
};
use crate::devices::DevicesState;
use crate::ports::{
    AwakeKeeper, BatteryReader, NoopAwakeKeeper, NoopBatteryReader, NoopProjects, NoopRemoteLinks,
    NoopResultDelivery, NoopSessionAccess, ProcessInspector, Projects, RemoteLinks, ResultDelivery,
    SessionAccess, SystemProcessInspector,
};
use crate::queue::{Held, QueuedJob, admit};
use crate::runner::{ActiveUpload, RunnerRuntime};
use crate::store::{InsertOutcome, JobRecord, JobState, JobStore, NewJob, normalize_locks};

pub const WORK_JOBS: WorkKind = WorkKind::new("jobs");
pub const OWNER_RECONNECT_GRACE: Duration = Duration::from_secs(10);
pub const OWNER_FINISH_WINDOW: Duration = Duration::from_secs(30);
pub const MONITOR_INTERVAL: Duration = Duration::from_secs(2);
pub const BATTERY_POLL_INTERVAL: Duration = Duration::from_secs(60);
pub const BATTERY_STOP_GRACE_MS: u64 = 5_000;
pub const USER_STOP_GRACE_MS: u64 = 5_000;
const JOB_ID_MAX_CHARS: usize = 128;
const TITLE_MAX_CHARS: usize = 256;
const LOCK_NAME_MAX_CHARS: usize = 128;
const LOCKS_MAX_COUNT: usize = 16;
const FOLLOW_CHANNEL_CAPACITY: usize = 64;
const RECENT_ACTIVE_LIMIT: usize = 30;

#[derive(Clone)]
pub struct JobsPorts {
    pub sessions: Arc<dyn SessionAccess>,
    pub projects: Arc<dyn Projects>,
    pub remote: Arc<dyn RemoteLinks>,
    pub delivery: Arc<dyn ResultDelivery>,
    pub battery: Arc<dyn BatteryReader>,
    pub awake: Arc<dyn AwakeKeeper>,
    pub process: Arc<dyn ProcessInspector>,
}

impl Default for JobsPorts {
    fn default() -> JobsPorts {
        JobsPorts {
            sessions: Arc::new(NoopSessionAccess),
            projects: Arc::new(NoopProjects),
            remote: Arc::new(NoopRemoteLinks),
            delivery: Arc::new(NoopResultDelivery),
            battery: Arc::new(NoopBatteryReader),
            awake: Arc::new(NoopAwakeKeeper),
            process: Arc::new(SystemProcessInspector),
        }
    }
}

pub struct JobsDeps {
    pub store: JobStore,
    pub settings: SettingsService,
    pub fence: WorkFence,
    pub clock: Clock,
    pub ports: JobsPorts,
    pub runtime: Option<RunnerRuntime>,
    pub default_slots: Option<u32>,
}

#[derive(Debug, Clone)]
pub enum Caller {
    Agent { app: AppId, session_id: String },
    Client { app: AppId, kind: ClientKind },
}

impl Caller {
    pub fn app(&self) -> AppId {
        match self {
            Caller::Agent { app, .. } | Caller::Client { app, .. } => *app,
        }
    }

    pub fn session_id(&self) -> Option<&str> {
        match self {
            Caller::Agent { session_id, .. } => Some(session_id.as_str()),
            Caller::Client { .. } => None,
        }
    }
}

struct FollowerEntry {
    tx: broadcast::Sender<JobFollowEvent>,
    subscribers: usize,
    last_queued: Option<(u32, u32)>,
}

struct CachedBattery {
    at: Instant,
    state: JobBatteryState,
    error: Option<String>,
}

pub(crate) struct LiveState {
    pub(crate) default_slots: u32,
    pub(crate) slots_configured: Option<u32>,
    pub(crate) battery_policy: JobsBatteryPolicy,
    pub(crate) accept_remote: bool,
    pub(crate) accept_agents: bool,
    pub(crate) accept_simulators: bool,
    pub(crate) battery_blocked: Option<String>,
    pub(crate) battery_warned: bool,
    pub(crate) cached_battery: Option<CachedBattery>,
    pub(crate) last_battery_stop_check: Option<Instant>,
    pub(crate) update_reserved: bool,
    pub(crate) has_unfinished: bool,
    pub(crate) project_permissions: BTreeMap<String, Vec<String>>,
    pub(crate) startup_grace_until: Option<Instant>,
    pub(crate) pending_reconnect_on_boot: BTreeSet<String>,
    pub(crate) disconnected_since: HashMap<String, Instant>,
    pub(crate) abandoned_since: HashMap<String, Instant>,
    pub(crate) followers: HashMap<String, FollowerEntry>,
    pub(crate) leases: HashMap<String, WorkLease>,
    pub(crate) uploads: HashMap<String, Arc<Mutex<ActiveUpload>>>,
    pub(crate) upload_reservations: HashMap<String, u64>,
    pub(crate) busy_slots: HashMap<u32, (String, PathBuf)>,
    pub(crate) blocked_slots: HashMap<u32, String>,
    pub(crate) blocked_processes: HashMap<u32, ProcessRef>,
    pub(crate) runner_handles: HashMap<String, mpsc::UnboundedSender<JobStopBy>>,
    pub(crate) log_notifiers: HashMap<String, broadcast::Sender<u64>>,
    pub(crate) origin_tasks: HashSet<String>,
    pub(crate) origin_wakes: HashMap<String, Arc<Notify>>,
    pub(crate) awake_guard: Option<Box<dyn Send + Sync>>,
    pub(crate) active_topics: HashMap<AppId, watch::Sender<TopicItem>>,
    pub(crate) last_active_state: HashMap<AppId, JobsActiveState>,
    pub(crate) revision: u64,
}

impl LiveState {
    fn new(default_slots: u32) -> LiveState {
        LiveState {
            default_slots,
            slots_configured: None,
            battery_policy: JobsBatteryPolicy::default(),
            accept_remote: false,
            accept_agents: false,
            accept_simulators: false,
            battery_blocked: None,
            battery_warned: false,
            cached_battery: None,
            last_battery_stop_check: None,
            update_reserved: false,
            has_unfinished: false,
            project_permissions: BTreeMap::new(),
            startup_grace_until: None,
            pending_reconnect_on_boot: BTreeSet::new(),
            disconnected_since: HashMap::new(),
            abandoned_since: HashMap::new(),
            followers: HashMap::new(),
            leases: HashMap::new(),
            uploads: HashMap::new(),
            upload_reservations: HashMap::new(),
            busy_slots: HashMap::new(),
            blocked_slots: HashMap::new(),
            blocked_processes: HashMap::new(),
            runner_handles: HashMap::new(),
            log_notifiers: HashMap::new(),
            origin_tasks: HashSet::new(),
            origin_wakes: HashMap::new(),
            awake_guard: None,
            active_topics: HashMap::new(),
            last_active_state: HashMap::new(),
            revision: 0,
        }
    }

    pub(crate) fn effective_slots(&self) -> u32 {
        self.slots_configured
            .unwrap_or(self.default_slots)
            .saturating_sub(self.blocked_slots.len() as u32)
    }

    pub(crate) fn slot_blocked_reason(&self) -> Option<String> {
        self.blocked_slots.values().next().cloned()
    }

    fn battery_state(&self) -> JobBatteryState {
        self.cached_battery
            .as_ref()
            .map_or(JobBatteryState::Unknown, |cached| cached.state.clone())
    }

    fn follower_tx(&mut self, job_id: &str) -> broadcast::Sender<JobFollowEvent> {
        self.followers
            .entry(job_id.to_owned())
            .or_insert_with(|| FollowerEntry {
                tx: broadcast::channel(FOLLOW_CHANNEL_CAPACITY).0,
                subscribers: 0,
                last_queued: None,
            })
            .tx
            .clone()
    }
}

#[derive(Clone)]
pub struct JobsService {
    pub(crate) store: JobStore,
    pub(crate) settings: SettingsService,
    pub(crate) fence: WorkFence,
    pub(crate) clock: Clock,
    pub(crate) ports: JobsPorts,
    pub(crate) runtime: Option<RunnerRuntime>,
    schedule_lock: Arc<Mutex<()>>,
    pub(crate) upload_admission_lock: Arc<Mutex<()>>,
    pub(crate) live: Arc<Mutex<LiveState>>,
    pub(crate) devices: Arc<DevicesState>,
}

impl JobsService {
    pub fn new(deps: JobsDeps) -> JobsService {
        let default_slots = deps.default_slots.unwrap_or_else(detect_default_slots);
        JobsService {
            store: deps.store,
            settings: deps.settings,
            fence: deps.fence,
            clock: deps.clock,
            ports: deps.ports,
            runtime: deps.runtime,
            schedule_lock: Arc::new(Mutex::new(())),
            upload_admission_lock: Arc::new(Mutex::new(())),
            live: Arc::new(Mutex::new(LiveState::new(default_slots))),
            devices: Arc::new(DevicesState::default()),
        }
    }

    pub fn store(&self) -> &JobStore {
        &self.store
    }

    pub async fn has_active_for_session(&self, session_id: &str) -> Result<bool, BackendError> {
        self.store.has_active_for_session(session_id).await
    }

    pub async fn initialize(&self) -> Result<(), BackendError> {
        self.reload_settings().await?;
        let now = self.clock.now_ms();
        let (_, pruned) = self
            .store
            .mark_session_local_jobs_lost("Minicode restarted", now)
            .await?;
        self.remove_pruned_artifacts(&pruned);
        self.recover_runner_on_boot().await?;
        self.recover_devices_on_boot().await;
        if let Some(rt) = &self.runtime
            && let Ok(roots) = self.ports.projects.list_roots().await
        {
            for root in roots {
                crate::snapshot::cleanup_stale_job_refs(&rt.git, &root).await;
            }
        }
        let jobs = self.store.list_all().await?;
        let permissions = self.store.list_project_permissions().await?;
        let reserved = self.fence.reserved().await;
        let mut live = self.live.lock().await;
        live.update_reserved = reserved;
        live.project_permissions = permissions;
        live.has_unfinished = jobs.iter().any(|job| job.state.status().is_active());
        for job in &jobs {
            if job.role != JobRole::Local {
                continue;
            }
            match &job.state {
                JobState::Queued { .. } | JobState::Starting { .. } => {
                    live.pending_reconnect_on_boot.insert(job.id.clone());
                }
                JobState::Running { .. } => {
                    let lease = self.fence.lease_admitted(WORK_JOBS, &job.id).await;
                    live.leases.insert(job.id.clone(), lease);
                }
                JobState::Preparing | JobState::Ended { .. } => {}
            }
        }
        if !live.pending_reconnect_on_boot.is_empty() {
            live.startup_grace_until = Some(Instant::now() + OWNER_RECONNECT_GRACE);
        }
        self.sync_awake_guard(&mut live);
        drop(live);
        self.publish_active_with(&jobs).await;
        self.resume_origin_jobs().await;
        let _ = self.schedule_local().await;
        Ok(())
    }

    pub async fn run_monitor(self, stop: CancellationToken) {
        let link_watcher = tokio::spawn(self.ports.remote.watch_links(stop.child_token()));
        let mut settings_rx = self.settings.changes();
        let mut fence_rx = self.fence.changes();
        let mut remote_cache_rx = self.ports.remote.on_remote_cache_change();
        let mut ticker = tokio::time::interval(MONITOR_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                () = stop.cancelled() => break,
                changed = async {
                    match &mut remote_cache_rx {
                        Some(rx) => rx.changed().await.is_ok(),
                        None => std::future::pending::<bool>().await,
                    }
                } => {
                    if !changed {
                        remote_cache_rx = None;
                        continue;
                    }
                    let _ = self.publish_active().await;
                }
                changed = settings_rx.recv() => {
                    match changed {
                        Ok(
                            SettingKey::JobsSlots
                            | SettingKey::JobsBattery
                            | SettingKey::JobsAcceptRemote
                            | SettingKey::AgentsAcceptRemote
                            | SettingKey::SimulatorsAcceptRemote,
                        )
                        | Err(broadcast::error::RecvError::Lagged(_)) => {
                            let _ = self.reload_settings().await;
                            let _ = self.schedule_local().await;
                        }
                        Ok(_) => {}
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
                changed = fence_rx.changed() => {
                    if changed.is_err() {
                        break;
                    }
                    let reserved = self.fence.reserved().await;
                    {
                        let mut live = self.live.lock().await;
                        live.update_reserved = reserved;
                    }
                    let _ = self.schedule_local().await;
                }
                _ = ticker.tick() => {
                    let _ = self.sweep().await;
                }
            }
        }
        link_watcher.abort();
    }

    pub async fn reload_settings(&self) -> Result<(), BackendError> {
        let values = self
            .settings
            .values(vec![
                SettingKey::JobsSlots,
                SettingKey::JobsBattery,
                SettingKey::JobsAcceptRemote,
                SettingKey::AgentsAcceptRemote,
                SettingKey::SimulatorsAcceptRemote,
            ])
            .await?;
        let (disabled_remote, disabled_simulators) = {
            let mut live = self.live.lock().await;
            let was_accept = live.accept_remote;
            let was_simulators = live.accept_simulators;
            for change in values {
                match change {
                    SettingChange::JobsSlots(slots) => live.slots_configured = slots,
                    SettingChange::JobsBattery(policy) => {
                        live.battery_policy = policy;
                        live.cached_battery = None;
                        live.last_battery_stop_check = None;
                    }
                    SettingChange::JobsAcceptRemote(accept) => live.accept_remote = accept,
                    SettingChange::AgentsAcceptRemote(accept) => live.accept_agents = accept,
                    SettingChange::SimulatorsAcceptRemote(accept) => {
                        live.accept_simulators = accept
                    }
                    _ => {}
                }
            }
            (
                was_accept && !live.accept_remote,
                was_simulators && !live.accept_simulators,
            )
        };
        if disabled_remote {
            self.handle_accept_remote_disabled().await;
        }
        if disabled_simulators {
            self.handle_accept_simulators_disabled().await;
        }
        self.publish_active().await?;
        Ok(())
    }

    pub fn resolve_caller(
        &self,
        ctx: &CallContext,
        call_app: Option<&AppId>,
    ) -> Result<Caller, BackendError> {
        if let Some(scope) = &ctx.grant {
            let session = self
                .ports
                .sessions
                .session_of(&scope.token)
                .ok_or_else(|| {
                    BackendError::new(ErrorCode::Forbidden, "No live Minicode agent session")
                        .with_reason("grant_refused")
                })?;
            if let Some(asked) = call_app
                && *asked != session.app
            {
                return Err(app_mismatch(session.app, *asked));
            }
            return Ok(Caller::Agent {
                app: session.app,
                session_id: session.session_id,
            });
        }
        if ctx.client.kind == ClientKind::Cli && ctx.client.app.is_none() && call_app.is_none() {
            return Ok(Caller::Client {
                app: AppId::MINICODE,
                kind: ctx.client.kind,
            });
        }
        let app = ctx.owner(call_app)?;
        Ok(Caller::Client {
            app,
            kind: ctx.client.kind,
        })
    }

    pub async fn submit(
        &self,
        ctx: &CallContext,
        params: JobSubmitParams,
    ) -> Result<JobSubmitResult, BackendError> {
        let caller = self.resolve_caller(ctx, params.app.as_ref())?;
        validate_submit(&params)?;
        if let Some(on) = params.on.clone() {
            return self.submit_remote(caller, params, on).await;
        }
        if params.remote.as_ref().is_some_and(|spec| spec.detach) {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "--detach is not supported for local jobs; use your harness's own background mode",
            )
            .with_reason("local_detach_unsupported"));
        }
        let locks = normalize_locks(params.locks.clone());
        let project = self
            .ports
            .projects
            .resolve_cwd(&params.cwd, caller.session_id())
            .await?;
        let now = self.clock.now_ms();
        let fingerprint = submit_fingerprint(&params, &locks);
        let new_job = NewJob {
            id: params.job_id.clone(),
            role: JobRole::Local,
            app: caller.app(),
            machine_id: None,
            machine_name: None,
            origin_env: None,
            session_id: caller.session_id().map(str::to_owned),
            project_id: project.as_ref().map(|info| info.id.clone()),
            cwd: params.cwd.clone(),
            rel_dir: project.and_then(|info| info.rel_dir),
            title: params.title.clone(),
            command: None,
            locks,
            timeout_ms: params.timeout_ms,
            max_wait_ms: params.max_wait_ms,
            commit_sha: None,
            base_commit: None,
            initial_state: JobState::Queued { queued_at: now },
            owner: Some(params.owner),
            transfer_manifest: None,
            detached: false,
            acknowledged: true,
            delivered: true,
            request_fingerprint: fingerprint,
            created_at: now,
        };
        let record = match self.store.insert_or_match(new_job).await? {
            InsertOutcome::Inserted(record) | InsertOutcome::Existing(record) => record,
        };
        {
            let mut live = self.live.lock().await;
            if record.state.status().is_active() {
                live.has_unfinished = true;
            }
        }
        self.schedule_local().await?;
        let current = self.store.get(&record.id).await?.unwrap_or(record);
        let all = self.store.list_all().await?;
        let position = queue_position_of(&all, &current.id);
        let ahead = position.map_or(0, |pos| pos.saturating_sub(1));
        let idle_machines = if current.state.status() == JobStatus::Queued {
            self.idle_machines_for(current.project_id.as_deref()).await
        } else {
            Vec::new()
        };
        let admitted = current.state.status().holds_slot();
        Ok(JobSubmitResult {
            job: current.to_wire(position),
            admitted,
            position,
            ahead,
            idle_machines,
        })
    }

    pub async fn started(
        &self,
        ctx: &CallContext,
        params: JobStartedParams,
    ) -> Result<JobStartedResult, BackendError> {
        let caller = self.resolve_caller(ctx, params.app.as_ref())?;
        let job = self.require_owned_job(&caller, &params.job_id).await?;
        if job.role != JobRole::Local {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "jobs.started applies only to local jobs",
            )
            .with_reason("not_local_job"));
        }
        check_local_owner(&caller, &job)?;
        if let Some(by) = job.stop_requested {
            let _ = self.finish_job(&job.id, JobOutcome::Stopped { by }).await?;
            return Err(BackendError::new(
                ErrorCode::Conflict,
                format!("job {} was stopped before it started", job.id),
            )
            .with_reason("job_stopped"));
        }
        let process = ProcessRef {
            pid: params.pid,
            started_at: params.started_at,
        };
        let now = self.clock.now_ms();
        let updated = self.store.mark_running(&job.id, process, now).await?;
        if let Some(by) = updated.stop_requested {
            let _ = self.finish_job(&job.id, JobOutcome::Stopped { by }).await?;
            return Err(BackendError::new(
                ErrorCode::Conflict,
                format!("job {} was stopped before it started", job.id),
            )
            .with_reason("job_stopped"));
        }
        {
            let mut live = self.live.lock().await;
            live.disconnected_since.remove(&job.id);
            live.abandoned_since.remove(&job.id);
            live.pending_reconnect_on_boot.remove(&job.id);
            if !live.leases.contains_key(&job.id)
                && self
                    .store
                    .get(&job.id)
                    .await?
                    .is_some_and(|row| row.state.status().holds_slot())
            {
                let lease = self.fence.lease_admitted(WORK_JOBS, &job.id).await;
                live.leases.insert(job.id.clone(), lease);
            }
            self.sync_awake_guard(&mut live);
        }
        self.publish_active().await?;
        Ok(JobStartedResult { ok: true })
    }

    pub async fn finished(
        &self,
        ctx: &CallContext,
        params: minicode_protocol::jobs::JobFinishedParams,
    ) -> Result<minicode_protocol::jobs::JobFinishedResult, BackendError> {
        let caller = self.resolve_caller(ctx, params.app.as_ref())?;
        let job = self.require_owned_job(&caller, &params.job_id).await?;
        if job.role != JobRole::Local {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                format!("{} applies only to local jobs", JobsFinished::NAME),
            )
            .with_reason("not_local_job"));
        }
        check_local_owner(&caller, &job)?;
        if params.outcome == JobOutcome::Unknown {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "unknown job outcome",
            ));
        }
        let (_, recorded) = self.finish_job(&job.id, params.outcome).await?;
        Ok(minicode_protocol::jobs::JobFinishedResult { ok: true, recorded })
    }

    pub async fn stop(
        &self,
        ctx: &CallContext,
        params: JobStopParams,
    ) -> Result<JobStopResult, BackendError> {
        let caller = self.resolve_caller(ctx, params.app.as_ref())?;
        let by = match (params.by, &caller) {
            (Some(JobStopBy::Unknown), _) => {
                return Err(BackendError::new(
                    ErrorCode::BadRequest,
                    "unknown stop reason",
                ));
            }
            (
                Some(JobStopBy::User | JobStopBy::Battery | JobStopBy::OwnerGone),
                Caller::Agent { .. },
            ) => {
                return Err(BackendError::new(
                    ErrorCode::Forbidden,
                    "an agent may stop a job only as agent, timeout or maxWait",
                )
                .with_reason("stop_by_refused"));
            }
            (Some(by), _) => by,
            (None, Caller::Agent { .. }) => JobStopBy::Agent,
            (None, Caller::Client { .. }) => JobStopBy::User,
        };
        let job = match self.require_visible_job(&caller, &params.job_id).await {
            Ok(job) => job,
            Err(error)
                if error.code == ErrorCode::NotFound
                    && ctx.client.kind == ClientKind::Bridge
                    && ctx.grant.is_none() =>
            {
                validate_job_id(&params.job_id)?;
                let now = self.clock.now_ms();
                let tombstone = self
                    .store
                    .insert_stop_tombstone(&params.job_id, caller.app(), by, now)
                    .await?;
                return Ok(JobStopResult {
                    job: tombstone.to_wire(None),
                });
            }
            Err(error) => return Err(error),
        };
        let now = self.clock.now_ms();
        if job.role == JobRole::Origin {
            let updated = self.store.set_stop_requested(&job.id, by, now).await?;
            self.publish_active().await?;
            self.notify_origin_driver(&updated.id).await;
            if let Some(env_id) = updated.machine_id.as_deref() {
                let _ = self
                    .ports
                    .remote
                    .call(
                        env_id,
                        updated.app,
                        minicode_protocol::jobs::JobsStop::NAME,
                        serde_json::json!(JobStopParams {
                            app: Some(updated.app),
                            job_id: updated.id.clone(),
                            by: Some(by),
                        }),
                    )
                    .await;
            }
            self.spawn_origin_driver(updated.id.clone()).await;
            return Ok(JobStopResult {
                job: updated.to_wire(None),
            });
        }
        let updated = match job.state {
            JobState::Preparing | JobState::Queued { .. } => {
                if job.role == JobRole::Runner {
                    let mut live = self.live.lock().await;
                    live.uploads.remove(&job.id);
                    live.upload_reservations.remove(&job.id);
                    drop(live);
                    if let Some(rt) = &self.runtime {
                        let dir = rt.workspaces.upload_dir(&job.id);
                        let _ =
                            tokio::task::spawn_blocking(move || std::fs::remove_dir_all(dir)).await;
                    }
                }
                let (ended, _) = self.finish_job(&job.id, JobOutcome::Stopped { by }).await?;
                ended
            }
            JobState::Starting { .. } | JobState::Running { .. } => {
                let updated = self.store.set_stop_requested(&job.id, by, now).await?;
                let live = self.live.lock().await;
                if let Some(entry) = live.followers.get(&job.id) {
                    let _ = entry.tx.send(JobFollowEvent::Stop {
                        by,
                        grace_ms: USER_STOP_GRACE_MS,
                    });
                }
                if let Some(stop_tx) = live.runner_handles.get(&job.id) {
                    let _ = stop_tx.send(by);
                }
                drop(live);
                self.publish_active().await?;
                updated
            }
            JobState::Ended { .. } => job,
        };
        let all = self.store.list_all().await?;
        let pos = queue_position_of(&all, &updated.id);
        Ok(JobStopResult {
            job: updated.to_wire(pos),
        })
    }

    pub async fn schedule_local(&self) -> Result<(), BackendError> {
        let _sched = self.schedule_lock.lock().await;
        let all = self.store.list_all().await?;
        let has_queued = all
            .iter()
            .any(|job| job.role != JobRole::Origin && job.state.status() == JobStatus::Queued);
        let (slots, waiting_on_boot, battery_start) = {
            let mut live = self.live.lock().await;
            live.has_unfinished = all.iter().any(|job| job.state.status().is_active());
            let waiting_on_boot = if let Some(until) = live.startup_grace_until {
                if Instant::now() >= until || live.pending_reconnect_on_boot.is_empty() {
                    live.startup_grace_until = None;
                    live.pending_reconnect_on_boot.clear();
                    false
                } else {
                    true
                }
            } else {
                false
            };
            (
                live.effective_slots(),
                waiting_on_boot,
                live.battery_policy.start,
            )
        };
        if !has_queued {
            let mut live = self.live.lock().await;
            live.battery_blocked = None;
            drop(live);
            self.publish_active_with(&all).await;
            return Ok(());
        }
        if waiting_on_boot {
            self.publish_active_with(&all).await;
            return Ok(());
        }
        let reserved = self.fence.reserved().await;
        {
            let mut live = self.live.lock().await;
            live.update_reserved = reserved;
        }
        if reserved {
            self.publish_active_with(&all).await;
            return Ok(());
        }
        let battery_block = self.check_battery_start(battery_start).await;
        {
            let mut live = self.live.lock().await;
            live.battery_blocked = battery_block.clone();
        }
        if battery_block.is_some() {
            self.publish_active_with(&all).await;
            return Ok(());
        }
        let mut held = Held::default();
        let mut queued = Vec::new();
        for job in &all {
            if job.role != JobRole::Local && job.role != JobRole::Runner {
                continue;
            }
            match job.state.status() {
                JobStatus::Starting | JobStatus::Running => {
                    held.slots_used += 1;
                    for lock in &job.locks {
                        held.locks.insert(lock.clone());
                    }
                }
                JobStatus::Queued => {
                    queued.push(QueuedJob {
                        id: job.id.clone(),
                        seq: job.seq,
                        locks: job.locks.clone(),
                    });
                }
                JobStatus::Preparing | JobStatus::Ended | JobStatus::Unknown => {}
            }
        }
        let admitted_ids = admit(&queued, slots, &held);
        let by_id: HashMap<&str, &JobRecord> =
            all.iter().map(|job| (job.id.as_str(), job)).collect();
        let now = self.clock.now_ms();
        let mut admitted_any = false;
        let mut runner_to_spawn: Vec<(JobRecord, u32, mpsc::UnboundedReceiver<JobStopBy>)> =
            Vec::new();
        for id in admitted_ids {
            let is_runner = by_id
                .get(id.as_str())
                .is_some_and(|job| job.role == JobRole::Runner);
            let reserved_runner = if is_runner {
                let mut live = self.live.lock().await;
                let total_slots = live.slots_configured.unwrap_or(live.default_slots);
                let free_slot = (0..total_slots).find(|s| {
                    !live.busy_slots.contains_key(s) && !live.blocked_slots.contains_key(s)
                });
                let Some(slot) = free_slot else {
                    continue;
                };
                let ws_key = by_id
                    .get(id.as_str())
                    .map(|job| job.cwd.as_str())
                    .unwrap_or_default();
                let ws_path = self
                    .runtime
                    .as_ref()
                    .map(|rt| rt.workspaces.workspace_dir(ws_key, slot))
                    .unwrap_or_default();
                let (stop_tx, stop_rx) = mpsc::unbounded_channel();
                live.busy_slots.insert(slot, (id.clone(), ws_path));
                live.runner_handles.insert(id.clone(), stop_tx);
                Some((slot, stop_rx))
            } else {
                None
            };
            let has_lease = self.live.lock().await.leases.contains_key(&id);
            let new_lease = if has_lease {
                None
            } else {
                match self.fence.admit(WORK_JOBS, &id).await {
                    Ok(lease) => Some(lease),
                    Err(_) => {
                        let mut live = self.live.lock().await;
                        if let Some((slot, _)) = reserved_runner {
                            live.busy_slots.remove(&slot);
                            live.runner_handles.remove(&id);
                        }
                        live.update_reserved = true;
                        break;
                    }
                }
            };
            let slot_num = reserved_runner.as_ref().map(|(slot, _)| *slot);
            match self.store.mark_starting_with_slot(&id, slot_num, now).await {
                Ok(record) if record.state.status() == JobStatus::Starting => {
                    admitted_any = true;
                    let mut live = self.live.lock().await;
                    if let Some(lease) = new_lease {
                        live.leases.insert(id.clone(), lease);
                    }
                    self.sync_awake_guard(&mut live);
                    let tx = live.follower_tx(&id);
                    let _ = tx.send(JobFollowEvent::Admitted);
                    if let Some((slot, stop_rx)) = reserved_runner {
                        runner_to_spawn.push((record, slot, stop_rx));
                    }
                }
                _ => {
                    if let Some((slot, _)) = reserved_runner {
                        let mut live = self.live.lock().await;
                        live.busy_slots.remove(&slot);
                        live.runner_handles.remove(&id);
                    }
                    drop(new_lease);
                }
            }
        }
        let updated_all = if admitted_any {
            self.store.list_all().await?
        } else {
            all
        };
        self.notify_queue_positions(&updated_all).await;
        self.publish_active_with(&updated_all).await;
        for (record, slot, stop_rx) in runner_to_spawn {
            self.spawn_runner_job(record, slot, stop_rx);
        }
        Ok(())
    }

    pub(crate) async fn finish_job(
        &self,
        job_id: &str,
        outcome: JobOutcome,
    ) -> Result<(JobRecord, bool), BackendError> {
        let now = self.clock.now_ms();
        let (record, recorded, pruned) =
            self.store.mark_ended(job_id, outcome.clone(), now).await?;
        self.remove_pruned_artifacts(&pruned);
        if recorded {
            let mut live = self.live.lock().await;
            live.leases.remove(job_id);
            live.disconnected_since.remove(job_id);
            live.abandoned_since.remove(job_id);
            live.pending_reconnect_on_boot.remove(job_id);
            self.sync_awake_guard(&mut live);
            if let Some(entry) = live.followers.get(job_id) {
                let _ = entry.tx.send(JobFollowEvent::Ended { outcome });
                if entry.subscribers == 0 {
                    live.followers.remove(job_id);
                }
            }
            if let Some(tx) = live.log_notifiers.remove(job_id) {
                let _ = tx.send(u64::MAX);
            }
            drop(live);
            self.schedule_local().await?;
        }
        Ok((record, recorded))
    }

    pub(crate) async fn notify_origin_driver(&self, job_id: &str) {
        let live = self.live.lock().await;
        if let Some(wake) = live.origin_wakes.get(job_id) {
            wake.notify_one();
        }
    }

    pub(super) async fn idle_machines_for(&self, project_id: Option<&str>) -> Vec<String> {
        let Some(project_id) = project_id else {
            return Vec::new();
        };
        let allowed = {
            let live = self.live.lock().await;
            live.project_permissions
                .get(project_id)
                .cloned()
                .unwrap_or_default()
        };
        if allowed.is_empty() {
            return Vec::new();
        }
        self.ports.remote.idle_machines(&allowed)
    }

    pub(crate) fn sync_awake_guard(&self, live: &mut LiveState) {
        if live.leases.is_empty() {
            live.awake_guard = None;
        } else if live.awake_guard.is_none() {
            match self.ports.awake.acquire("Minicode job running") {
                Ok(guard) => live.awake_guard = Some(guard),
                Err(error) => tracing::warn!(
                    event = "jobs.awake",
                    subsystem = "jobs",
                    "cannot acquire idle-sleep assertion: {error}"
                ),
            }
        }
    }
}

#[cfg(test)]
mod tests;
