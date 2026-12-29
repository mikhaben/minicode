use std::sync::Arc;

use async_trait::async_trait;
use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::jobs::{
    JobFollowEvent, JobStatus, JobStopBy, JobSubmitParams, JobsActiveState, JobsFollowTopic,
};
use minicode_protocol::{AppId, EndReason};
use minicode_runtime::{
    CallContext, TopicHandler, TopicItem, TopicStep, TopicStream, topic_params,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use sysinfo::{MemoryRefreshKind, RefreshKind, System};
use tokio::sync::broadcast;

use super::{
    BATTERY_STOP_GRACE_MS, Caller, JOB_ID_MAX_CHARS, JobsService, LOCK_NAME_MAX_CHARS,
    LOCKS_MAX_COUNT, LiveState, RECENT_ACTIVE_LIMIT, TITLE_MAX_CHARS, USER_STOP_GRACE_MS,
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
        loop {
            match self.rx.recv().await {
                Ok(event) => {
                    if matches!(event, JobFollowEvent::Ended { .. }) {
                        self.ended = true;
                    }
                    let data = serde_json::to_value(&event)
                        .expect("JobFollowEvent always serializes")
                        .into();
                    return Some(TopicStep::Event(TopicItem {
                        data,
                        cursor: String::new(),
                    }));
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return None,
            }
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
) -> JobsActiveState {
    let mut running = Vec::new();
    let mut queued = Vec::new();
    let mut recent = Vec::new();
    let mut other_apps_running = 0_u32;
    let mut other_apps_queued = 0_u32;
    for job in all {
        if job.app != app {
            if job.state.status().holds_slot() {
                other_apps_running += 1;
            } else if job.state.status() == JobStatus::Queued {
                other_apps_queued += 1;
            }
            continue;
        }
        let pos = queue_position_of(all, &job.id);
        match job.state.status() {
            JobStatus::Preparing | JobStatus::Starting | JobStatus::Running => {
                running.push(job.to_wire(None));
            }
            JobStatus::Queued => queued.push(job.to_wire(pos)),
            JobStatus::Ended => recent.push(job.to_wire(None)),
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
        update_reserved: live.update_reserved,
        accept_remote: live.accept_remote,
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

pub(super) fn queue_position_of(all: &[JobRecord], job_id: &str) -> Option<u32> {
    let mut queued: Vec<&JobRecord> = all
        .iter()
        .filter(|job| job.state.status() == JobStatus::Queued)
        .collect();
    queued.sort_by(|a, b| a.seq.cmp(&b.seq).then_with(|| a.id.cmp(&b.id)));
    queued
        .iter()
        .position(|job| job.id == job_id)
        .map(|index| (index + 1) as u32)
}

pub(super) fn validate_submit(params: &JobSubmitParams) -> Result<(), BackendError> {
    let id_ok = (1..=JOB_ID_MAX_CHARS).contains(&params.job_id.len())
        && params
            .job_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    if !id_ok {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            "jobId must be 1 to 128 ASCII letters, digits, '-' or '_'",
        )
        .with_reason("job_id_invalid"));
    }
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

pub(super) fn submit_fingerprint(params: &JobSubmitParams, locks: &[String]) -> String {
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
