use std::collections::BTreeSet;
use std::sync::Arc;

use async_trait::async_trait;
use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::jobs::{
    Job, JobFollowEvent, JobFollowParams, JobOutcome, JobRole, JobStatus, JobStopBy,
    JobSubmitParams, JobsActiveState, JobsFollowTopic, JobsListParams, JobsListResult,
    RemoteMachineJobsStatus,
};
use minicode_protocol::{AppId, EndReason};
use minicode_runtime::{
    CallContext, TopicHandler, TopicItem, TopicStep, TopicStream, topic_params,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use sysinfo::{MemoryRefreshKind, RefreshKind, System};
use tokio::sync::{broadcast, watch};

use super::{
    BATTERY_STOP_GRACE_MS, Caller, FOLLOW_CHANNEL_CAPACITY, FollowerEntry, JOB_ID_MAX_CHARS,
    JobsService, LOCK_NAME_MAX_CHARS, LOCKS_MAX_COUNT, LiveState, RECENT_ACTIVE_LIMIT,
    TITLE_MAX_CHARS, USER_STOP_GRACE_MS,
};
use crate::queue::default_slots_for_memory;
use crate::store::{JobRecord, JobState};

pub(crate) struct JobsFollowHandler {
    service: Arc<JobsService>,
}

impl JobsFollowHandler {
    pub(crate) fn new(service: Arc<JobsService>) -> Arc<JobsFollowHandler> {
        Arc::new(JobsFollowHandler { service })
    }
}

#[async_trait]
impl TopicHandler for JobsFollowHandler {
    async fn open(
        &self,
        ctx: CallContext,
        params: serde_json::Value,
        _cursor: Option<String>,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        let params = topic_params::<JobsFollowTopic>(params)?;
        self.service.open_follow(&ctx, params).await
    }
}

impl JobsService {
    pub async fn active_state(&self, app: AppId) -> Result<JobsActiveState, BackendError> {
        let all = self.store.list_summaries().await?;
        let remote_machines = self.ports.remote.cached_machines()?;
        let mut live = self.live.lock().await;
        self.refresh_battery_if_stale(&mut live);
        Ok(build_active_state(&all, &live, app, remote_machines))
    }

    pub async fn subscribe_active(
        &self,
        ctx: &CallContext,
        app: Option<&AppId>,
    ) -> Result<watch::Receiver<TopicItem>, BackendError> {
        let caller = self.resolve_caller(ctx, app)?;
        let owner = caller.app();
        loop {
            let start_gen = self.live.lock().await.publish_gen;
            let all = self.store.list_summaries().await?;
            let remote_machines = self.ports.remote.cached_machines()?;
            #[cfg(test)]
            if let Some((reached, release)) = self.subscribe_after_list_pause.lock().await.take() {
                reached.notify_one();
                release.notified().await;
            }
            let mut live = self.live.lock().await;
            if live.publish_gen != start_gen {
                drop(live);
                continue;
            }
            self.refresh_battery_if_stale(&mut live);
            let state = build_active_state(&all, &live, owner, remote_machines);
            if let Some(sender) = live.active_topics.get(&owner) {
                let rx = sender.subscribe();
                if live.last_active_state.get(&owner) != Some(&state) {
                    live.revision += 1;
                    let item = active_topic_item(&state, live.revision);
                    live.last_active_state.insert(owner, state);
                    if let Some(sender) = live.active_topics.get(&owner) {
                        sender.send_replace(item);
                    }
                }
                return Ok(rx);
            }
            let item = active_topic_item(&state, live.revision);
            live.last_active_state.insert(owner, state);
            let (tx, rx) = watch::channel(item);
            live.active_topics.insert(owner, tx);
            return Ok(rx);
        }
    }

    pub async fn open_follow(
        self: &Arc<Self>,
        ctx: &CallContext,
        params: JobFollowParams,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        let caller = self.resolve_caller(ctx, params.app.as_ref())?;
        let _ = self.require_visible_job(&caller, &params.job_id).await?;
        let (rx, removed_boot) = {
            let mut live = self.live.lock().await;
            live.disconnected_since.remove(&params.job_id);
            let removed_boot = live.pending_reconnect_on_boot.remove(&params.job_id);
            if removed_boot && live.pending_reconnect_on_boot.is_empty() {
                live.startup_grace_until = None;
            }
            let entry = live
                .followers
                .entry(params.job_id.clone())
                .or_insert_with(|| FollowerEntry {
                    tx: broadcast::channel(FOLLOW_CHANNEL_CAPACITY).0,
                    subscribers: 0,
                    last_queued: None,
                });
            entry.subscribers += 1;
            (entry.tx.subscribe(), removed_boot)
        };
        let loaded = async {
            let job = self.require_visible_job(&caller, &params.job_id).await?;
            let all = self.store.list_summaries().await?;
            Ok::<_, BackendError>((job, all))
        }
        .await;
        let (job, all) = match loaded {
            Ok(pair) => pair,
            Err(error) => {
                self.follower_disconnected(&params.job_id).await;
                return Err(error);
            }
        };
        let pos = queue_position_of(&all, &job.id);
        let idle_machines = if job.state.status() == JobStatus::Queued {
            self.idle_machines_for(job.project_id.as_deref()).await
        } else {
            Vec::new()
        };
        let initial = follow_snapshot(&job, pos, idle_machines);
        if let JobFollowEvent::Queued {
            position, ahead, ..
        } = &initial
        {
            let mut live = self.live.lock().await;
            if let Some(entry) = live.followers.get_mut(&job.id) {
                entry.last_queued = Some((*position, *ahead));
            }
        }
        if removed_boot {
            let _ = self.schedule_local().await;
        }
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

    pub(super) async fn fresh_follow_event(&self, job_id: &str) -> Option<JobFollowEvent> {
        let job = self.store.get(job_id).await.ok()??;
        let all = self.store.list_summaries().await.ok()?;
        let pos = queue_position_of(&all, &job.id);
        let idle_machines = if job.state.status() == JobStatus::Queued {
            self.idle_machines_for(job.project_id.as_deref()).await
        } else {
            Vec::new()
        };
        Some(follow_snapshot(&job, pos, idle_machines))
    }

    pub(super) async fn notify_queue_positions(&self, all: &[JobRecord]) {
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
                    wait_reason: None,
                });
            }
        }
    }

    pub(crate) async fn publish_active(&self) -> Result<(), BackendError> {
        let all = self.store.list_summaries().await?;
        self.publish_active_with(&all).await;
        Ok(())
    }

    pub(super) async fn publish_active_with(&self, all: &[JobRecord]) {
        let remote_machines = match self.ports.remote.cached_machines() {
            Ok(machines) => machines,
            Err(error) => {
                tracing::error!(
                    event = "jobs.active_machines_decode",
                    subsystem = "jobs",
                    "cannot read saved machines while publishing jobs.active: {}",
                    error.message
                );
                return;
            }
        };
        let mut live = self.live.lock().await;
        live.publish_gen = live.publish_gen.wrapping_add(1);
        live.has_unfinished = all.iter().any(|job| job.state.status().is_active());
        let apps: Vec<AppId> = live.active_topics.keys().copied().collect();
        for app in apps {
            let state = build_active_state(all, &live, app, remote_machines.clone());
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

    pub(super) async fn require_owned_job(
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
}

#[cfg(test)]
mod active_publish_tests {
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    use minicode_protocol::jobs::{JobOutcome, JobsActiveState};
    use tokio::sync::Notify;

    use crate::service::tests::{
        FixedSessions, ScriptedBattery, ScriptedProcesses, cli_ctx, harness_with, submit_params,
    };

    #[tokio::test]
    async fn m1_stale_subscribe_active_does_not_republish_old_running_list() {
        let battery = ScriptedBattery::new(Ok(None));
        let awake = Arc::new(AtomicUsize::new(0));
        let processes = ScriptedProcesses::all_alive();
        let (_dir, service, _settings, _fence) = harness_with(
            battery,
            awake,
            processes,
            Arc::new(FixedSessions(HashMap::new())),
            1,
        )
        .await;

        let ctx = cli_ctx();
        let mut viewer = service.subscribe_active(&ctx, None).await.unwrap();
        let _ = viewer.borrow_and_update();

        assert!(
            service
                .submit(&ctx, submit_params("m1-race-job"))
                .await
                .unwrap()
                .admitted
        );
        let _ = viewer.changed().await;
        let _ = viewer.borrow_and_update();

        let reached = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        *service.subscribe_after_list_pause.lock().await =
            Some((Arc::clone(&reached), Arc::clone(&release)));

        let sub_service = Arc::clone(&service);
        let sub_ctx = cli_ctx();
        let sub_task =
            tokio::spawn(
                async move { sub_service.subscribe_active(&sub_ctx, None).await.unwrap() },
            );
        reached.notified().await;

        let now = service.clock.now_ms();
        let _ = service
            .store
            .mark_ended("m1-race-job", JobOutcome::Exited { code: 0 }, now + 1)
            .await
            .unwrap();
        service.publish_active().await.unwrap();
        let _ = viewer.changed().await;
        let after_end: JobsActiveState =
            serde_json::from_value(viewer.borrow_and_update().data.to_value()).unwrap();
        assert!(after_end.running.is_empty());

        release.notify_one();
        let _sub2 = sub_task.await.unwrap();

        let latest: JobsActiveState =
            serde_json::from_value(viewer.borrow().data.to_value()).unwrap();
        assert!(
            latest.running.is_empty(),
            "stale subscribe_active must not republish older Running list over newer empty list: {:?}",
            latest.running
        );
    }
}

impl JobsService {
    pub(crate) async fn require_visible_job(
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

pub(super) struct FollowStream {
    pub(super) service: Arc<JobsService>,
    pub(super) job_id: String,
    pub(super) rx: broadcast::Receiver<JobFollowEvent>,
    pub(super) ended: bool,
}

#[async_trait]
impl TopicStream for FollowStream {
    async fn next(&mut self) -> Option<TopicStep> {
        if self.ended {
            return Some(TopicStep::End {
                reason: EndReason::Unsubscribed,
                resume_cursor: None,
            });
        }
        match self.rx.recv().await {
            Ok(event) => {
                if matches!(event, JobFollowEvent::Ended { .. }) {
                    self.ended = true;
                }
                let data = serde_json::to_value(&event)
                    .expect("JobFollowEvent always serializes")
                    .into();
                Some(TopicStep::Event(TopicItem {
                    data,
                    cursor: String::new(),
                }))
            }
            Err(broadcast::error::RecvError::Lagged(_)) => {
                let event = self.service.fresh_follow_event(&self.job_id).await?;
                if matches!(event, JobFollowEvent::Ended { .. }) {
                    self.ended = true;
                }
                let data = serde_json::to_value(&event)
                    .expect("JobFollowEvent always serializes")
                    .into();
                Some(TopicStep::Event(TopicItem {
                    data,
                    cursor: String::new(),
                }))
            }
            Err(broadcast::error::RecvError::Closed) => None,
        }
    }
}

impl Drop for FollowStream {
    fn drop(&mut self) {
        let service = Arc::clone(&self.service);
        let job_id = self.job_id.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                service.follower_disconnected(&job_id).await;
            });
        }
    }
}

pub(super) fn check_local_owner(caller: &Caller, job: &JobRecord) -> Result<(), BackendError> {
    match (&job.session_id, caller) {
        (Some(expected), Caller::Agent { session_id, .. }) if expected == session_id => Ok(()),
        (None, Caller::Client { .. }) => Ok(()),
        _ => Err(BackendError::new(
            ErrorCode::Forbidden,
            format!(
                "only the owner of job {} may update its process state",
                job.id
            ),
        )
        .with_reason("job_owner")),
    }
}

pub(super) fn follow_snapshot(
    job: &JobRecord,
    position: Option<u32>,
    idle_machines: Vec<String>,
) -> JobFollowEvent {
    match &job.state {
        JobState::Preparing | JobState::Queued { .. } => {
            let pos = position.unwrap_or(1);
            JobFollowEvent::Queued {
                position: pos,
                ahead: pos.saturating_sub(1),
                idle_machines,
                wait_reason: None,
            }
        }
        JobState::Starting { .. } | JobState::Running { .. } => {
            if let Some(by) = job.stop_requested {
                JobFollowEvent::Stop {
                    by,
                    grace_ms: if by == JobStopBy::Battery {
                        BATTERY_STOP_GRACE_MS
                    } else {
                        USER_STOP_GRACE_MS
                    },
                }
            } else {
                JobFollowEvent::Admitted
            }
        }
        JobState::Ended { outcome, .. } => JobFollowEvent::Ended {
            outcome: outcome.clone(),
        },
    }
}

pub(super) fn build_active_state(
    all: &[JobRecord],
    live: &LiveState,
    app: AppId,
    remote_machines: Vec<RemoteMachineJobsStatus>,
) -> JobsActiveState {
    let mut running = Vec::new();
    let mut queued = Vec::new();
    let mut recent = Vec::new();
    let mut other_apps_running = 0_u32;
    let mut other_apps_queued = 0_u32;
    for job in all {
        let local_queue = job.role != JobRole::Origin;
        if job.app != app {
            if local_queue {
                if job.state.status().holds_slot() {
                    other_apps_running += 1;
                } else if job.state.status() == JobStatus::Queued {
                    other_apps_queued += 1;
                }
            }
            continue;
        }
        let pos = if local_queue {
            queue_position_of(all, &job.id)
        } else {
            None
        };
        match job.state.status() {
            JobStatus::Preparing | JobStatus::Starting | JobStatus::Running => {
                running.push(job.to_wire_summary(None));
            }
            JobStatus::Queued => queued.push(job.to_wire_summary(pos)),
            JobStatus::Ended => recent.push(job.to_wire_summary(None)),
            JobStatus::Unknown => {}
        }
    }
    queued.sort_by_key(|job| job.seq);
    recent.sort_by(|a, b| b.ended_at.cmp(&a.ended_at).then_with(|| b.seq.cmp(&a.seq)));
    recent.truncate(RECENT_ACTIVE_LIMIT);
    let slots = live.effective_slots();
    JobsActiveState {
        slots,
        slots_configured: live.slots_configured,
        paused: slots == 0,
        running,
        queued,
        recent,
        other_apps_running,
        other_apps_queued,
        battery_blocked: live.battery_blocked.clone(),
        battery_start_floor: live.battery_policy.start,
        battery_stop_floor: live.battery_policy.stop,
        battery: live.battery_state(),
        slot_blocked_reason: live.slot_blocked_reason(),
        update_reserved: live.update_reserved,
        accept_remote: live.accept_remote,
        accept_simulators: live.accept_simulators,
        remote_machines,
    }
}

pub(super) fn active_topic_item(state: &JobsActiveState, revision: u64) -> TopicItem {
    TopicItem {
        data: serde_json::to_value(state)
            .expect("JobsActiveState always serializes")
            .into(),
        cursor: revision.to_string(),
    }
}

pub(crate) fn queue_position_of(all: &[JobRecord], job_id: &str) -> Option<u32> {
    let mut queued: Vec<&JobRecord> = all
        .iter()
        .filter(|job| job.role != JobRole::Origin && job.state.status() == JobStatus::Queued)
        .collect();
    queued.sort_by(|a, b| a.seq.cmp(&b.seq).then_with(|| a.id.cmp(&b.id)));
    queued
        .iter()
        .position(|job| job.id == job_id)
        .map(|index| (index + 1) as u32)
}

pub(crate) fn validate_job_id(job_id: &str) -> Result<(), BackendError> {
    let id_ok = (1..=JOB_ID_MAX_CHARS).contains(&job_id.len())
        && job_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    if !id_ok {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            "jobId must be 1 to 128 ASCII letters, digits, '-' or '_'",
        )
        .with_reason("job_id_invalid"));
    }
    Ok(())
}

pub(super) fn validate_submit(params: &JobSubmitParams) -> Result<(), BackendError> {
    validate_job_id(&params.job_id)?;
    if params.cwd.trim().is_empty() {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            "cwd must not be empty",
        ));
    }
    let title_chars = params.title.chars().count();
    if title_chars == 0 {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            "title must not be empty",
        ));
    }
    if title_chars > TITLE_MAX_CHARS {
        return Err(BackendError::limit(
            LimitExceeded {
                name: "job_title_chars",
                limit: TITLE_MAX_CHARS as u64,
                actual: title_chars as u64,
            },
            "job title is too long:",
        ));
    }
    if params.locks.len() > LOCKS_MAX_COUNT {
        return Err(BackendError::limit(
            LimitExceeded {
                name: "job_locks",
                limit: LOCKS_MAX_COUNT as u64,
                actual: params.locks.len() as u64,
            },
            "too many locks:",
        ));
    }
    for lock in &params.locks {
        let chars = lock.chars().count();
        if chars == 0 || chars > LOCK_NAME_MAX_CHARS {
            return Err(BackendError::limit(
                LimitExceeded {
                    name: "job_lock_chars",
                    limit: LOCK_NAME_MAX_CHARS as u64,
                    actual: chars as u64,
                },
                "job lock name is invalid:",
            ));
        }
    }
    if params.owner.pid == 0 || params.owner.started_at.trim().is_empty() {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            "owner pid and startedAt are required",
        ));
    }
    Ok(())
}

pub(crate) fn submit_fingerprint(params: &JobSubmitParams, locks: &[String]) -> String {
    let payload = json!({
        "cwd": params.cwd,
        "title": params.title,
        "locks": locks,
        "timeoutMs": params.timeout_ms,
        "maxWaitMs": params.max_wait_ms,
        "on": params.on,
        "remote": params.remote,
    });
    hex::encode(Sha256::digest(payload.to_string().as_bytes()))
}

pub(super) fn detect_default_slots() -> u32 {
    let system = System::new_with_specifics(
        RefreshKind::nothing().with_memory(MemoryRefreshKind::nothing().with_ram()),
    );
    default_slots_for_memory(system.total_memory())
}

pub(super) fn not_found(job_id: &str) -> BackendError {
    BackendError::new(ErrorCode::NotFound, format!("job {job_id} was not found"))
}

impl JobsService {
    pub async fn get(
        &self,
        ctx: &CallContext,
        job_id: &str,
        app: Option<&AppId>,
    ) -> Result<Job, BackendError> {
        let (job, _, _) = self.get_with_warnings(ctx, job_id, app).await?;
        Ok(job)
    }

    pub(crate) fn failed_job_ssh(&self, job: &JobRecord, outcome: &JobOutcome) -> Option<String> {
        if job.role != JobRole::Origin || !crate::policy::failed_on_its_machine(outcome) {
            return None;
        }
        self.ports.remote.ssh_command(job.machine_id.as_deref()?)
    }

    pub async fn get_with_warnings(
        &self,
        ctx: &CallContext,
        job_id: &str,
        app: Option<&AppId>,
    ) -> Result<(Job, Vec<String>, Option<String>), BackendError> {
        let caller = self.resolve_caller(ctx, app)?;
        let job = self.require_visible_job(&caller, job_id).await?;
        let warnings = self.file_warnings_for(&job);
        let all = self.store.list_summaries().await?;
        let pos = queue_position_of(&all, &job.id);
        let wire = job.to_wire(pos);
        let ssh_command = wire
            .outcome
            .as_ref()
            .and_then(|outcome| self.failed_job_ssh(&job, outcome));
        Ok((wire, warnings, ssh_command))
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
        let all = self.store.list_summaries().await?;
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
            visible.push(job.to_wire_summary(pos));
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
            battery_start_floor: live.battery_policy.start,
            battery_stop_floor: live.battery_policy.stop,
            update_reserved: live.update_reserved,
            other_running,
            other_queued,
            other_apps_running,
            other_apps_queued,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_protocol::jobs::JobBatteryState;

    #[test]
    fn identical_remote_machine_summaries_produce_single_publish() {
        let mut live = super::super::LiveState::new(2);
        let machine = RemoteMachineJobsStatus {
            environment_id: "env-peer".to_owned(),
            name: "Peer".to_owned(),
            online: true,
            slots: Some(2),
            running: 1,
            queued: 0,
            paused: false,
            accept_remote: true,
            battery: JobBatteryState::None,
            last_contact_at: None,
        };
        let first = build_active_state(&[], &live, AppId::MINICODE, vec![machine.clone()]);
        let second = build_active_state(&[], &live, AppId::MINICODE, vec![machine]);
        assert_eq!(first, second);
        live.last_active_state.insert(AppId::MINICODE, first);
        assert_eq!(live.last_active_state.get(&AppId::MINICODE), Some(&second));
    }
}
