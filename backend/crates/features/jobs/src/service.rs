mod follow;
mod recovery;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

use minicode_kernel::Clock;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::jobs::{
    Job, JobBatteryState, JobFollowEvent, JobOutcome, JobRole, JobStartedParams, JobStartedResult,
    JobStatus, JobStopBy, JobStopParams, JobStopResult, JobSubmitParams, JobSubmitResult,
    JobsActiveState, JobsFinished, JobsListParams, JobsListResult, ProcessRef,
};
use minicode_protocol::settings::{JobsBatteryPolicy, SettingChange, SettingKey};
use minicode_protocol::{AppId, ClientKind, Method};
use minicode_runtime::settings::SettingsService;
use minicode_runtime::{CallContext, TopicItem, WorkFence, WorkKind, WorkLease, app_mismatch};
use tokio::sync::{Mutex, broadcast, watch};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

pub(crate) use self::follow::JobsFollowHandler;
use self::follow::{
    active_topic_item, build_active_state, check_local_owner, detect_default_slots, not_found,
    queue_position_of, submit_fingerprint, validate_submit,
};
use crate::ports::{
    AwakeKeeper, BatteryReader, NoopAwakeKeeper, NoopBatteryReader, NoopProjects, NoopRemoteLinks,
    NoopResultDelivery, NoopSessionAccess, ProcessInspector, Projects, RemoteLinks, ResultDelivery,
    SessionAccess, SystemProcessInspector,
};
use crate::queue::{Held, QueuedJob, admit};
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

struct LiveState {
    default_slots: u32,
    slots_configured: Option<u32>,
    battery_policy: JobsBatteryPolicy,
    accept_remote: bool,
    battery_blocked: Option<String>,
    battery_warned: bool,
    cached_battery: Option<CachedBattery>,
    last_battery_stop_check: Option<Instant>,
    update_reserved: bool,
    has_unfinished: bool,
    project_permissions: BTreeMap<String, Vec<String>>,
    startup_grace_until: Option<Instant>,
    pending_reconnect_on_boot: BTreeSet<String>,
    disconnected_since: HashMap<String, Instant>,
    abandoned_since: HashMap<String, Instant>,
    followers: HashMap<String, FollowerEntry>,
    leases: HashMap<String, WorkLease>,
    awake_guard: Option<Box<dyn Send + Sync>>,
    active_topics: HashMap<AppId, watch::Sender<TopicItem>>,
    last_active_state: HashMap<AppId, JobsActiveState>,
    revision: u64,
}

impl LiveState {
    fn new(default_slots: u32) -> LiveState {
        LiveState {
            default_slots,
            slots_configured: None,
            battery_policy: JobsBatteryPolicy::default(),
            accept_remote: false,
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
            awake_guard: None,
            active_topics: HashMap::new(),
            last_active_state: HashMap::new(),
            revision: 0,
        }
    }

    fn effective_slots(&self) -> u32 {
        self.slots_configured.unwrap_or(self.default_slots)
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
    store: JobStore,
    settings: SettingsService,
    fence: WorkFence,
    clock: Clock,
    ports: JobsPorts,
    schedule_lock: Arc<Mutex<()>>,
    live: Arc<Mutex<LiveState>>,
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
            schedule_lock: Arc::new(Mutex::new(())),
            live: Arc::new(Mutex::new(LiveState::new(default_slots))),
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
        let _ = self
            .store
            .mark_session_local_jobs_lost("Minicode restarted", now)
            .await?;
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
        Ok(())
    }

    pub async fn run_monitor(self, stop: CancellationToken) {
        let link_watcher = tokio::spawn(self.ports.remote.watch_links(stop.child_token()));
        let mut settings_rx = self.settings.changes();
        let mut fence_rx = self.fence.changes();
        let mut ticker = tokio::time::interval(MONITOR_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                () = stop.cancelled() => break,
                changed = settings_rx.recv() => {
                    match changed {
                        Ok(
                            SettingKey::JobsSlots
                            | SettingKey::JobsBattery
                            | SettingKey::JobsAcceptRemote,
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
            ])
            .await?;
        let mut live = self.live.lock().await;
        for change in values {
            match change {
                SettingChange::JobsSlots(slots) => live.slots_configured = slots,
                SettingChange::JobsBattery(policy) => {
                    live.battery_policy = policy;
                    live.cached_battery = None;
                    live.last_battery_stop_check = None;
                }
                SettingChange::JobsAcceptRemote(accept) => live.accept_remote = accept,
                _ => {}
            }
        }
        drop(live);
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
        if params.on.is_some() {
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                "remote job execution is not enabled yet",
            )
            .with_reason("remote_jobs_unimplemented"));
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
        let job = self.require_visible_job(&caller, &params.job_id).await?;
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
        let now = self.clock.now_ms();
        let updated = match job.state {
            JobState::Preparing | JobState::Queued { .. } => {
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

    pub async fn get(
        &self,
        ctx: &CallContext,
        job_id: &str,
        app: Option<&AppId>,
    ) -> Result<Job, BackendError> {
        let caller = self.resolve_caller(ctx, app)?;
        let job = self.require_visible_job(&caller, job_id).await?;
        let all = self.store.list_all().await?;
        let pos = queue_position_of(&all, &job.id);
        Ok(job.to_wire(pos))
    }

    pub async fn list(
        &self,
        ctx: &CallContext,
        params: JobsListParams,
    ) -> Result<JobsListResult, BackendError> {
        let caller = self.resolve_caller(ctx, params.app.as_ref())?;
        let allowed_sessions = match &caller {
            Caller::Agent { session_id, .. } => {
                let mut set = BTreeSet::new();
                set.insert(session_id.clone());
                set.extend(self.ports.sessions.descendants(session_id).await?);
                Some(set)
            }
            Caller::Client { .. } => None,
        };
        let all = self.store.list_all().await?;
        let app = caller.app();
        let include_ended = params.include_ended.unwrap_or(true);
        let limit = params.limit.map(|value| value as usize);
        let mut other_apps_running = 0_u32;
        let mut other_apps_queued = 0_u32;
        let mut other_running = 0_u32;
        let mut other_queued = 0_u32;
        let mut visible = Vec::new();
        for job in &all {
            let local_queue = job.role != JobRole::Origin;
            if job.app != app {
                if local_queue {
                    if job.state.status().holds_slot() {
                        other_apps_running += 1;
                        other_running += 1;
                    } else if job.state.status() == JobStatus::Queued {
                        other_apps_queued += 1;
                        other_queued += 1;
                    }
                }
                continue;
            }
            if let Some(allowed) = &allowed_sessions
                && !job
                    .session_id
                    .as_ref()
                    .is_some_and(|sid| allowed.contains(sid))
            {
                if local_queue {
                    if job.state.status().holds_slot() {
                        other_running += 1;
                    } else if job.state.status() == JobStatus::Queued {
                        other_queued += 1;
                    }
                }
                continue;
            }
            if let Some(filter_session) = &params.session_id
                && job.session_id.as_deref() != Some(filter_session.as_str())
            {
                continue;
            }
            if !include_ended && job.state.status() == JobStatus::Ended {
                continue;
            }
            let pos = queue_position_of(&all, &job.id);
            visible.push(job.to_wire(pos));
        }
        visible.sort_by(|a, b| {
            let a_active = a.status.is_active();
            let b_active = b.status.is_active();
            b_active.cmp(&a_active).then_with(|| {
                if a_active {
                    a.seq.cmp(&b.seq)
                } else {
                    b.ended_at.cmp(&a.ended_at).then_with(|| b.seq.cmp(&a.seq))
                }
            })
        });
        if let Some(limit) = limit {
            visible.truncate(limit);
        }
        let live = self.live.lock().await;
        let slots = live.effective_slots();
        Ok(JobsListResult {
            jobs: visible,
            slots,
            paused: slots == 0,
            battery_blocked: live.battery_blocked.clone(),
            update_reserved: live.update_reserved,
            other_running,
            other_queued,
            other_apps_running,
            other_apps_queued,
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
        let now = self.clock.now_ms();
        let mut admitted_any = false;
        for id in admitted_ids {
            let lease = match self.fence.admit(WORK_JOBS, &id).await {
                Ok(lease) => lease,
                Err(_) => {
                    let mut live = self.live.lock().await;
                    live.update_reserved = true;
                    break;
                }
            };
            match self.store.mark_starting(&id, now).await {
                Ok(record) if record.state.status() == JobStatus::Starting => {
                    admitted_any = true;
                    let mut live = self.live.lock().await;
                    live.leases.insert(id.clone(), lease);
                    self.sync_awake_guard(&mut live);
                    let tx = live.follower_tx(&id);
                    let _ = tx.send(JobFollowEvent::Admitted);
                }
                _ => drop(lease),
            }
        }
        let updated_all = if admitted_any {
            self.store.list_all().await?
        } else {
            all
        };
        self.notify_queue_positions(&updated_all).await;
        self.publish_active_with(&updated_all).await;
        Ok(())
    }

    pub(super) async fn finish_job(
        &self,
        job_id: &str,
        outcome: JobOutcome,
    ) -> Result<(JobRecord, bool), BackendError> {
        let now = self.clock.now_ms();
        let (record, recorded) = self.store.mark_ended(job_id, outcome.clone(), now).await?;
        if recorded {
            let mut live = self.live.lock().await;
            live.leases.remove(job_id);
            live.disconnected_since.remove(job_id);
            live.abandoned_since.remove(job_id);
            live.pending_reconnect_on_boot.remove(job_id);
            self.sync_awake_guard(&mut live);
            if let Some(entry) = live.followers.get(job_id) {
                let _ = entry.tx.send(JobFollowEvent::Ended {
                    outcome: outcome.clone(),
                });
                if entry.subscribers == 0 {
                    live.followers.remove(job_id);
                }
            }
            drop(live);
            if let Some(session_id) = &record.session_id {
                let _ = self
                    .ports
                    .delivery
                    .job_ended(session_id, &record.id, &record.title, &outcome)
                    .await;
            }
            self.schedule_local().await?;
        }
        Ok((record, recorded))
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

    fn sync_awake_guard(&self, live: &mut LiveState) {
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

    async fn notify_queue_positions(&self, all: &[JobRecord]) {
        let queued: Vec<(String, u32, u32, Option<String>)> = all
            .iter()
            .filter(|job| job.role != JobRole::Origin && job.state.status() == JobStatus::Queued)
            .enumerate()
            .map(|(index, job)| {
                let position = (index + 1) as u32;
                let ahead = index as u32;
                (job.id.clone(), position, ahead, job.project_id.clone())
            })
            .collect();
        for (id, position, ahead, project_id) in queued {
            let needs_send = {
                let live = self.live.lock().await;
                live.followers
                    .get(&id)
                    .is_some_and(|entry| entry.last_queued != Some((position, ahead)))
            };
            if !needs_send {
                continue;
            }
            let idle_machines = self.idle_machines_for(project_id.as_deref()).await;
            let mut live = self.live.lock().await;
            if let Some(entry) = live.followers.get_mut(&id) {
                entry.last_queued = Some((position, ahead));
                let _ = entry.tx.send(JobFollowEvent::Queued {
                    position,
                    ahead,
                    idle_machines,
                });
            }
        }
    }

    async fn publish_active(&self) -> Result<(), BackendError> {
        let all = self.store.list_all().await?;
        self.publish_active_with(&all).await;
        Ok(())
    }

    async fn publish_active_with(&self, all: &[JobRecord]) {
        let mut live = self.live.lock().await;
        live.has_unfinished = all.iter().any(|job| job.state.status().is_active());
        let apps: Vec<AppId> = live.active_topics.keys().copied().collect();
        for app in apps {
            let state = build_active_state(all, &live, app);
            if live.last_active_state.get(&app) == Some(&state) {
                continue;
            }
            live.revision += 1;
            let revision = live.revision;
            let item = active_topic_item(&state, revision);
            live.last_active_state.insert(app, state);
            if let Some(sender) = live.active_topics.get(&app) {
                sender.send_replace(item);
            }
        }
    }

    async fn require_owned_job(
        &self,
        caller: &Caller,
        job_id: &str,
    ) -> Result<JobRecord, BackendError> {
        let job = self
            .store
            .get(job_id)
            .await?
            .filter(|job| job.app == caller.app())
            .ok_or_else(|| not_found(job_id))?;
        Ok(job)
    }

    async fn require_visible_job(
        &self,
        caller: &Caller,
        job_id: &str,
    ) -> Result<JobRecord, BackendError> {
        let job = self.require_owned_job(caller, job_id).await?;
        if let Caller::Agent { session_id, .. } = caller {
            let Some(job_session) = &job.session_id else {
                return Err(not_found(job_id));
            };
            if job_session != session_id {
                let descendants = self.ports.sessions.descendants(session_id).await?;
                if !descendants.iter().any(|child| child == job_session) {
                    return Err(not_found(job_id));
                }
            }
        }
        Ok(job)
    }
}

#[cfg(test)]
mod tests;
