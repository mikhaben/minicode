mod follow;
mod recovery;

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Duration;

use minicode_kernel::Clock;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::jobs::{
    Job, JobFollowEvent, JobFollowParams, JobOutcome, JobRole, JobStartedParams, JobStartedResult,
    JobStatus, JobStopBy, JobStopParams, JobStopResult, JobSubmitParams, JobSubmitResult,
    JobsActiveState, JobsFinished, JobsListParams, JobsListResult, ProcessRef,
};
use minicode_protocol::settings::{JobsBatteryPolicy, SettingChange, SettingKey};
use minicode_protocol::{AppId, ClientKind, Method};
use minicode_runtime::settings::SettingsService;
use minicode_runtime::{
    CallContext, TopicItem, TopicStream, WorkFence, WorkKind, WorkLease, app_mismatch,
};
use tokio::sync::{Mutex, broadcast, watch};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

pub(crate) use self::follow::JobsFollowHandler;
use self::follow::{
    FollowStream, active_topic_item, build_active_state, check_local_owner, detect_default_slots,
    follow_snapshot, not_found, queue_position_of, submit_fingerprint, validate_submit,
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

struct LiveState {
    default_slots: u32,
    slots_configured: Option<u32>,
    battery_policy: JobsBatteryPolicy,
    accept_remote: bool,
    battery_blocked: Option<String>,
    battery_warned: bool,
    last_battery_check: Option<Instant>,
    update_reserved: bool,
    startup_grace_until: Option<Instant>,
    pending_reconnect_on_boot: BTreeSet<String>,
    disconnected_since: HashMap<String, Instant>,
    followers: HashMap<String, FollowerEntry>,
    leases: HashMap<String, WorkLease>,
    awake_guard: Option<Box<dyn Send + Sync>>,
    active_topics: HashMap<AppId, watch::Sender<TopicItem>>,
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
            last_battery_check: None,
            update_reserved: false,
            startup_grace_until: None,
            pending_reconnect_on_boot: BTreeSet::new(),
            disconnected_since: HashMap::new(),
            followers: HashMap::new(),
            leases: HashMap::new(),
            awake_guard: None,
            active_topics: HashMap::new(),
            revision: 0,
        }
    }

    fn effective_slots(&self) -> u32 {
        self.slots_configured.unwrap_or(self.default_slots)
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
        let reserved = self.fence.reserved().await;
        let mut live = self.live.lock().await;
        live.update_reserved = reserved;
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
        self.publish_active().await?;
        Ok(())
    }

    pub async fn run_monitor(self, stop: CancellationToken) {
        let mut settings_rx = self.settings.changes();
        let mut fence_rx = self.fence.changes();
        let mut ticker = tokio::time::interval(MONITOR_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                () = stop.cancelled() => return,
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
                        Err(broadcast::error::RecvError::Closed) => return,
                    }
                }
                changed = fence_rx.changed() => {
                    if changed.is_err() {
                        return;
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
                    live.last_battery_check = None;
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
        let project = self.ports.projects.resolve_cwd(&params.cwd).await?;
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
        self.schedule_local().await?;
        let current = self.store.get(&record.id).await?.unwrap_or(record);
        let all = self.store.list_all().await?;
        let position = queue_position_of(&all, &current.id);
        let ahead = position.map_or(0, |pos| pos.saturating_sub(1));
        let idle_machines = if current.state.status() == JobStatus::Queued {
            self.ports
                .remote
                .idle_machines(current.project_id.as_deref())
                .await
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
        let process = ProcessRef {
            pid: params.pid,
            started_at: params.started_at,
        };
        let now = self.clock.now_ms();
        self.store.mark_running(&job.id, process, now).await?;
        {
            let mut live = self.live.lock().await;
            live.disconnected_since.remove(&job.id);
            live.pending_reconnect_on_boot.remove(&job.id);
            if !live.leases.contains_key(&job.id) {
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
        let mut visible = Vec::new();
        for job in &all {
            if job.app != app {
                if job.state.status().holds_slot() {
                    other_apps_running += 1;
                } else if job.state.status() == JobStatus::Queued {
                    other_apps_queued += 1;
                }
                continue;
            }
            if let Some(allowed) = &allowed_sessions
                && !job
                    .session_id
                    .as_ref()
                    .is_some_and(|sid| allowed.contains(sid))
            {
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
        Ok(JobsListResult {
            jobs: visible,
            other_apps_running,
            other_apps_queued,
        })
    }

    pub async fn active_state(&self, app: AppId) -> Result<JobsActiveState, BackendError> {
        let all = self.store.list_all().await?;
        let live = self.live.lock().await;
        Ok(build_active_state(&all, &live, app))
    }

    pub async fn subscribe_active(
        &self,
        ctx: &CallContext,
        app: Option<&AppId>,
    ) -> Result<watch::Receiver<TopicItem>, BackendError> {
        let caller = self.resolve_caller(ctx, app)?;
        let owner = caller.app();
        let all = self.store.list_all().await?;
        let mut live = self.live.lock().await;
        let state = build_active_state(&all, &live, owner);
        let revision = live.revision;
        let item = active_topic_item(&state, revision);
        let rx = live
            .active_topics
            .entry(owner)
            .or_insert_with(|| watch::channel(item.clone()).0)
            .subscribe();
        Ok(rx)
    }

    pub async fn open_follow(
        self: &Arc<Self>,
        ctx: &CallContext,
        params: JobFollowParams,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        let caller = self.resolve_caller(ctx, params.app.as_ref())?;
        let job = self.require_visible_job(&caller, &params.job_id).await?;
        let all = self.store.list_all().await?;
        let pos = queue_position_of(&all, &job.id);
        let idle_machines = if job.state.status() == JobStatus::Queued {
            self.ports
                .remote
                .idle_machines(job.project_id.as_deref())
                .await
        } else {
            Vec::new()
        };
        let initial = follow_snapshot(&job, pos, idle_machines);
        let rx = {
            let mut live = self.live.lock().await;
            live.disconnected_since.remove(&job.id);
            let removed_boot = live.pending_reconnect_on_boot.remove(&job.id);
            if removed_boot && live.pending_reconnect_on_boot.is_empty() {
                live.startup_grace_until = None;
            }
            let entry = live
                .followers
                .entry(job.id.clone())
                .or_insert_with(|| FollowerEntry {
                    tx: broadcast::channel(FOLLOW_CHANNEL_CAPACITY).0,
                    subscribers: 0,
                    last_queued: None,
                });
            entry.subscribers += 1;
            if let JobFollowEvent::Queued {
                position, ahead, ..
            } = &initial
            {
                entry.last_queued = Some((*position, *ahead));
            }
            entry.tx.subscribe()
        };
        let _ = self.schedule_local().await;
        let item = TopicItem {
            data: serde_json::to_value(&initial)
                .expect("JobFollowEvent always serializes")
                .into(),
            cursor: job.updated_at.to_string(),
        };
        let stream: Box<dyn TopicStream> = Box::new(FollowStream {
            service: Arc::clone(self),
            job_id: job.id,
            rx,
            ended: matches!(initial, JobFollowEvent::Ended { .. }),
        });
        Ok((item, stream))
    }

    pub async fn schedule_local(&self) -> Result<(), BackendError> {
        let all = self.store.list_all().await?;
        let (slots, waiting_on_boot, battery_start) = {
            let mut live = self.live.lock().await;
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
        if waiting_on_boot {
            self.publish_active().await?;
            return Ok(());
        }
        let reserved = self.fence.reserved().await;
        {
            let mut live = self.live.lock().await;
            live.update_reserved = reserved;
        }
        if reserved {
            self.publish_active().await?;
            return Ok(());
        }
        let battery_block = self.check_battery_start(battery_start).await;
        {
            let mut live = self.live.lock().await;
            live.battery_blocked = battery_block.clone();
        }
        if battery_block.is_some() {
            self.publish_active().await?;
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
        for id in admitted_ids {
            let lease = match self.fence.admit(WORK_JOBS, &id).await {
                Ok(lease) => lease,
                Err(_) => {
                    let mut live = self.live.lock().await;
                    live.update_reserved = true;
                    break;
                }
            };
            if self.store.mark_starting(&id, now).await.is_ok() {
                let mut live = self.live.lock().await;
                live.leases.insert(id.clone(), lease);
                self.sync_awake_guard(&mut live);
                let tx = live.follower_tx(&id);
                let _ = tx.send(JobFollowEvent::Admitted);
            }
        }
        self.notify_queue_positions().await?;
        self.publish_active().await?;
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
            live.pending_reconnect_on_boot.remove(job_id);
            self.sync_awake_guard(&mut live);
            if let Some(entry) = live.followers.get(job_id) {
                let _ = entry.tx.send(JobFollowEvent::Ended {
                    outcome: outcome.clone(),
                });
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

    async fn notify_queue_positions(&self) -> Result<(), BackendError> {
        let all = self.store.list_all().await?;
        let queued: Vec<(String, u32, u32, Option<String>)> = all
            .iter()
            .filter(|job| job.state.status() == JobStatus::Queued)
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
            let idle_machines = self.ports.remote.idle_machines(project_id.as_deref()).await;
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
        Ok(())
    }

    async fn publish_active(&self) -> Result<(), BackendError> {
        let all = self.store.list_all().await?;
        let mut live = self.live.lock().await;
        live.revision += 1;
        let revision = live.revision;
        let apps: Vec<AppId> = live.active_topics.keys().copied().collect();
        for app in apps {
            let state = build_active_state(&all, &live, app);
            let item = active_topic_item(&state, revision);
            if let Some(sender) = live.active_topics.get(&app) {
                sender.send_replace(item);
            }
        }
        Ok(())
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
