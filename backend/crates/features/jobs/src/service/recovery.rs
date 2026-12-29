use minicode_kernel::error::BackendError;
use minicode_protocol::jobs::{JobFollowEvent, JobOutcome, JobRole, JobStatus, JobStopBy};
use tokio::time::Instant;

use super::{BATTERY_POLL_INTERVAL, BATTERY_STOP_GRACE_MS, JobsService, OWNER_RECONNECT_GRACE};
use crate::store::JobState;

impl JobsService {
    pub async fn sweep(&self) -> Result<(), BackendError> {
        self.check_startup_grace().await;
        self.check_disconnected_owners().await?;
        self.check_abandoned_running().await?;
        self.check_max_waits().await?;
        self.check_battery_stop().await?;
        self.schedule_local().await?;
        Ok(())
    }

    pub(super) async fn follower_disconnected(&self, job_id: &str) {
        let remaining = {
            let mut live = self.live.lock().await;
            let Some(entry) = live.followers.get_mut(job_id) else {
                return;
            };
            entry.subscribers = entry.subscribers.saturating_sub(1);
            entry.subscribers
        };
        if remaining > 0 {
            return;
        }
        let Ok(Some(job)) = self.store.get(job_id).await else {
            return;
        };
        if job.role != JobRole::Local {
            return;
        }
        if matches!(
            job.state,
            JobState::Queued { .. } | JobState::Starting { .. }
        ) {
            let alive = match &job.owner {
                Some(owner) => self
                    .ports
                    .process
                    .is_alive(owner.pid, &owner.started_at)
                    .unwrap_or(true),
                None => false,
            };
            if !alive {
                let _ = self
                    .finish_job(
                        job_id,
                        JobOutcome::Stopped {
                            by: JobStopBy::OwnerGone,
                        },
                    )
                    .await;
            } else {
                let mut live = self.live.lock().await;
                live.disconnected_since
                    .entry(job_id.to_owned())
                    .or_insert_with(Instant::now);
            }
        }
    }

    async fn check_startup_grace(&self) {
        let mut live = self.live.lock().await;
        if let Some(until) = live.startup_grace_until
            && (Instant::now() >= until || live.pending_reconnect_on_boot.is_empty())
        {
            live.startup_grace_until = None;
            live.pending_reconnect_on_boot.clear();
        }
    }

    async fn check_disconnected_owners(&self) -> Result<(), BackendError> {
        let all = self.store.list_all().await?;
        let now_instant = Instant::now();
        let mut expired = Vec::new();
        {
            let mut live = self.live.lock().await;
            for job in &all {
                if job.role != JobRole::Local {
                    continue;
                }
                if !matches!(
                    job.state,
                    JobState::Queued { .. } | JobState::Starting { .. }
                ) {
                    live.disconnected_since.remove(&job.id);
                    continue;
                }
                let has_subscriber = live
                    .followers
                    .get(&job.id)
                    .is_some_and(|entry| entry.subscribers > 0);
                if has_subscriber {
                    live.disconnected_since.remove(&job.id);
                    continue;
                }
                let alive = match &job.owner {
                    Some(owner) => self
                        .ports
                        .process
                        .is_alive(owner.pid, &owner.started_at)
                        .unwrap_or(true),
                    None => false,
                };
                if !alive {
                    expired.push(job.id.clone());
                    continue;
                }
                let since = *live
                    .disconnected_since
                    .entry(job.id.clone())
                    .or_insert(now_instant);
                if now_instant.saturating_duration_since(since) >= OWNER_RECONNECT_GRACE {
                    expired.push(job.id.clone());
                }
            }
        }
        for id in expired {
            let _ = self
                .finish_job(
                    &id,
                    JobOutcome::Stopped {
                        by: JobStopBy::OwnerGone,
                    },
                )
                .await;
        }
        Ok(())
    }

    async fn check_abandoned_running(&self) -> Result<(), BackendError> {
        let all = self.store.list_all().await?;
        let mut lost = Vec::new();
        let live = self.live.lock().await;
        for job in &all {
            if job.role != JobRole::Local {
                continue;
            }
            let JobState::Running { process, .. } = &job.state else {
                continue;
            };
            let has_subscriber = live
                .followers
                .get(&job.id)
                .is_some_and(|entry| entry.subscribers > 0);
            if has_subscriber {
                continue;
            }
            if matches!(
                self.ports
                    .process
                    .is_alive(process.pid, &process.started_at),
                Ok(false)
            ) {
                lost.push(job.id.clone());
            }
        }
        drop(live);
        for id in lost {
            let _ = self
                .finish_job(
                    &id,
                    JobOutcome::Lost {
                        message: "command exited after its CLI disconnected".to_owned(),
                    },
                )
                .await;
        }
        Ok(())
    }

    async fn check_max_waits(&self) -> Result<(), BackendError> {
        let all = self.store.list_all().await?;
        let now = self.clock.now_ms();
        let mut expired = Vec::new();
        for job in &all {
            if let (JobState::Queued { queued_at }, Some(max_wait_ms)) =
                (&job.state, job.max_wait_ms)
            {
                let waited = u64::try_from(now.saturating_sub(*queued_at)).unwrap_or(0);
                if waited >= max_wait_ms {
                    expired.push(job.id.clone());
                }
            }
        }
        for id in expired {
            let _ = self
                .finish_job(
                    &id,
                    JobOutcome::Stopped {
                        by: JobStopBy::MaxWait,
                    },
                )
                .await;
        }
        Ok(())
    }

    pub(super) async fn check_battery_start(&self, floor: Option<u8>) -> Option<String> {
        let floor = floor?;
        match self.ports.battery.read() {
            Ok(None) => None,
            Ok(Some(reading)) if reading.charging || reading.percent >= floor => None,
            Ok(Some(reading)) => Some(format!(
                "battery {}% is below the {}% start floor",
                reading.percent, floor
            )),
            Err(error) => Some(format!("cannot read battery: {error}")),
        }
    }

    async fn check_battery_stop(&self) -> Result<(), BackendError> {
        let (stop_floor, should_check) = {
            let mut live = self.live.lock().await;
            let Some(stop_floor) = live.battery_policy.stop else {
                return Ok(());
            };
            let due = live
                .last_battery_check
                .is_none_or(|at| at.elapsed() >= BATTERY_POLL_INTERVAL);
            if due {
                live.last_battery_check = Some(Instant::now());
            }
            (stop_floor, due)
        };
        if !should_check {
            return Ok(());
        }
        let all = self.store.list_all().await?;
        let running_local: Vec<String> = all
            .iter()
            .filter(|job| {
                job.role == JobRole::Local
                    && job.state.status() == JobStatus::Running
                    && job.stop_requested.is_none()
            })
            .map(|job| job.id.clone())
            .collect();
        if running_local.is_empty() {
            return Ok(());
        }
        match self.ports.battery.read() {
            Ok(None) => {
                self.live.lock().await.battery_warned = false;
            }
            Ok(Some(reading)) if reading.charging || reading.percent >= stop_floor => {
                self.live.lock().await.battery_warned = false;
            }
            Ok(Some(reading)) => {
                tracing::warn!(
                    event = "jobs.battery_stop",
                    subsystem = "jobs",
                    percent = reading.percent,
                    floor = stop_floor,
                    "stopping running jobs below the battery stop floor"
                );
                let now = self.clock.now_ms();
                for id in running_local {
                    let _ = self
                        .store
                        .set_stop_requested(&id, JobStopBy::Battery, now)
                        .await;
                    let live = self.live.lock().await;
                    if let Some(entry) = live.followers.get(&id) {
                        let _ = entry.tx.send(JobFollowEvent::Stop {
                            by: JobStopBy::Battery,
                            grace_ms: BATTERY_STOP_GRACE_MS,
                        });
                    }
                }
            }
            Err(error) => {
                let mut live = self.live.lock().await;
                if !live.battery_warned {
                    live.battery_warned = true;
                    tracing::warn!(
                        event = "jobs.battery_read",
                        subsystem = "jobs",
                        "cannot read battery while jobs are running; continuing: {error}"
                    );
                }
            }
        }
        Ok(())
    }
}
