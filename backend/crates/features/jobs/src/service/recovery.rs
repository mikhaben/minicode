use std::collections::HashSet;

use minicode_kernel::error::BackendError;
use minicode_protocol::jobs::{
    JobBatteryState, JobFollowEvent, JobOutcome, JobRole, JobStatus, JobStopBy,
};
use tokio::time::Instant;

use super::{
    BATTERY_POLL_INTERVAL, BATTERY_STOP_GRACE_MS, CachedBattery, JobsService, LiveState,
    OWNER_FINISH_WINDOW, OWNER_RECONNECT_GRACE,
};
use crate::policy::cli_vanish_stop_grace;
use crate::store::{JobRecord, JobState};

impl JobsService {
    pub async fn sweep(&self) -> Result<(), BackendError> {
        if self.devices.has_open_devices().await {
            self.spawn_device_sweep();
        }
        let needs_work = {
            let live = self.live.lock().await;
            live.has_unfinished
                || !live.leases.is_empty()
                || !live.uploads.is_empty()
                || !live.blocked_slots.is_empty()
                || !live.pending_reconnect_on_boot.is_empty()
        };
        if !needs_work {
            return Ok(());
        }
        let slots_reopened = self.recheck_blocked_slots().await;
        let all = self.store.list_summaries().await?;
        let boot_cleared = self.check_startup_grace().await;
        let leases_pruned = self.reconcile_leases().await?;
        let uploads_reaped = self.reap_stale_uploads().await;
        let ended_disconnected = self.check_disconnected_owners(&all).await?;
        let ended_abandoned = self.check_abandoned_running(&all).await?;
        let stopped_vanished_origin = self.check_vanished_origin_owners(&all).await?;
        let ended_max_wait = self.check_max_waits(&all).await?;
        let stopped_battery = self.check_battery_stop(&all).await?;
        let has_queued = all
            .iter()
            .any(|job| job.role != JobRole::Origin && job.state.status() == JobStatus::Queued);
        if slots_reopened
            || boot_cleared
            || has_queued
            || uploads_reaped
            || ended_disconnected
            || ended_abandoned
            || stopped_vanished_origin
            || ended_max_wait
            || stopped_battery
        {
            self.schedule_local().await?;
        } else if leases_pruned {
            self.publish_active_with(&all).await;
        }
        Ok(())
    }

    async fn recheck_blocked_slots(&self) -> bool {
        let tracked: Vec<(u32, minicode_protocol::jobs::ProcessRef)> = {
            let live = self.live.lock().await;
            live.blocked_processes
                .iter()
                .map(|(slot, proc_ref)| (*slot, proc_ref.clone()))
                .collect()
        };
        if tracked.is_empty() {
            return false;
        }
        let mut reopened = Vec::new();
        for (slot, proc_ref) in tracked {
            if matches!(
                self.ports
                    .process
                    .is_group_alive(proc_ref.pid, &proc_ref.started_at),
                Ok(false)
            ) {
                reopened.push(slot);
            }
        }
        if reopened.is_empty() {
            return false;
        }
        let mut live = self.live.lock().await;
        for slot in reopened {
            live.blocked_slots.remove(&slot);
            live.blocked_processes.remove(&slot);
        }
        true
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
        let job = match self.store.get(job_id).await {
            Ok(Some(job)) => job,
            Ok(None) => {
                let mut live = self.live.lock().await;
                if live
                    .followers
                    .get(job_id)
                    .is_some_and(|entry| entry.subscribers == 0)
                {
                    live.followers.remove(job_id);
                }
                return;
            }
            Err(_) => return,
        };
        if matches!(job.state, JobState::Ended { .. }) {
            let mut live = self.live.lock().await;
            if live
                .followers
                .get(job_id)
                .is_some_and(|entry| entry.subscribers == 0)
            {
                live.followers.remove(job_id);
            }
            return;
        }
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
                    .finish_job_if_waiting_or_starting(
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

    async fn check_startup_grace(&self) -> bool {
        let mut live = self.live.lock().await;
        if let Some(until) = live.startup_grace_until
            && (Instant::now() >= until || live.pending_reconnect_on_boot.is_empty())
        {
            live.startup_grace_until = None;
            live.pending_reconnect_on_boot.clear();
            return true;
        }
        false
    }

    async fn reconcile_leases(&self) -> Result<bool, BackendError> {
        if minicode_kernel::testing::pause_armed("jobs.sweep.before_reconcile") {
            let _ = tokio::task::spawn_blocking(|| {
                minicode_kernel::testing::pause("jobs.sweep.before_reconcile")
            })
            .await;
        }
        let _sched = self.schedule_lock.lock().await;
        let all = self.store.list_summaries().await?;
        let active_holders: HashSet<&str> = all
            .iter()
            .filter(|job| {
                job.state.status().holds_slot()
                    || (job.role == JobRole::Runner && job.state.status() == JobStatus::Preparing)
            })
            .map(|job| job.id.as_str())
            .collect();
        let mut live = self.live.lock().await;
        live.has_unfinished = all.iter().any(|job| job.state.status().is_active());
        let before = live.leases.len();
        live.leases
            .retain(|id, _| active_holders.contains(id.as_str()));
        let pruned = live.leases.len() != before;
        if pruned {
            self.sync_awake_guard(&mut live);
        }
        drop(live);
        drop(_sched);
        if minicode_kernel::testing::pause_armed("jobs.sweep.after_reconcile") {
            let _ = tokio::task::spawn_blocking(|| {
                minicode_kernel::testing::pause("jobs.sweep.after_reconcile")
            })
            .await;
        }
        Ok(pruned)
    }

    async fn check_disconnected_owners(&self, all: &[JobRecord]) -> Result<bool, BackendError> {
        let now_instant = Instant::now();
        let mut expired = Vec::new();
        {
            let mut live = self.live.lock().await;
            for job in all {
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
                let has_subscriber = live
                    .followers
                    .get(&job.id)
                    .is_some_and(|entry| entry.subscribers > 0);
                if has_subscriber {
                    live.disconnected_since.remove(&job.id);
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
        let mut changed = false;
        for id in expired {
            if let Ok((_, recorded)) = self
                .finish_job_if_waiting_or_starting(
                    &id,
                    JobOutcome::Stopped {
                        by: JobStopBy::OwnerGone,
                    },
                )
                .await
                && recorded
            {
                changed = true;
            }
        }
        Ok(changed)
    }

    async fn check_abandoned_running(&self, all: &[JobRecord]) -> Result<bool, BackendError> {
        let now_instant = Instant::now();
        let mut lost = Vec::new();
        {
            let mut live = self.live.lock().await;
            for job in all {
                if job.role != JobRole::Local {
                    continue;
                }
                let JobState::Running {
                    process: Some(process),
                    ..
                } = &job.state
                else {
                    live.abandoned_since.remove(&job.id);
                    continue;
                };
                if !matches!(
                    self.ports
                        .process
                        .is_alive(process.pid, &process.started_at),
                    Ok(false)
                ) {
                    live.abandoned_since.remove(&job.id);
                    continue;
                }
                let owner_alive = match &job.owner {
                    Some(owner) => self
                        .ports
                        .process
                        .is_alive(owner.pid, &owner.started_at)
                        .unwrap_or(true),
                    None => false,
                };
                if !owner_alive {
                    lost.push(job.id.clone());
                    continue;
                }
                let since = *live
                    .abandoned_since
                    .entry(job.id.clone())
                    .or_insert(now_instant);
                if now_instant.saturating_duration_since(since) >= OWNER_FINISH_WINDOW {
                    lost.push(job.id.clone());
                }
            }
        }
        let changed = !lost.is_empty();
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
        Ok(changed)
    }

    async fn check_vanished_origin_owners(&self, all: &[JobRecord]) -> Result<bool, BackendError> {
        let now_instant = Instant::now();
        let mut stop_ids = Vec::new();
        {
            let mut live = self.live.lock().await;
            for job in all {
                if job.role != JobRole::Origin
                    || job.detached
                    || !job.state.status().is_active()
                    || job.stop_requested.is_some()
                {
                    if job.role == JobRole::Origin {
                        live.disconnected_since.remove(&job.id);
                    }
                    continue;
                }
                let has_subscriber = live
                    .followers
                    .get(&job.id)
                    .is_some_and(|entry| entry.subscribers > 0);
                let owner_alive = match &job.owner {
                    Some(owner) => self
                        .ports
                        .process
                        .is_alive(owner.pid, &owner.started_at)
                        .unwrap_or(true),
                    None => false,
                };
                if has_subscriber && owner_alive {
                    live.disconnected_since.remove(&job.id);
                    continue;
                }
                let since = *live
                    .disconnected_since
                    .entry(job.id.clone())
                    .or_insert(now_instant);
                if now_instant.saturating_duration_since(since) >= cli_vanish_stop_grace() {
                    stop_ids.push(job.id.clone());
                }
            }
        }
        let changed = !stop_ids.is_empty();
        let now = self.clock.now_ms();
        for id in stop_ids {
            let _ = self
                .store
                .set_stop_requested(&id, JobStopBy::OwnerGone, now)
                .await;
            self.notify_origin_driver(&id).await;
            self.spawn_origin_driver(id).await;
        }
        Ok(changed)
    }

    async fn check_max_waits(&self, all: &[JobRecord]) -> Result<bool, BackendError> {
        let now = self.clock.now_ms();
        let mut expired = Vec::new();
        for job in all {
            if job.role == JobRole::Origin {
                continue;
            }
            if let (JobState::Queued { queued_at }, Some(max_wait_ms)) =
                (&job.state, job.max_wait_ms)
            {
                let waited = u64::try_from(now.saturating_sub(*queued_at)).unwrap_or(0);
                if waited >= max_wait_ms {
                    expired.push(job.id.clone());
                }
            }
        }
        let mut changed = false;
        for id in expired {
            if let Ok((_, recorded)) = self
                .finish_job_if_waiting(
                    &id,
                    JobOutcome::Stopped {
                        by: JobStopBy::MaxWait,
                    },
                )
                .await
                && recorded
            {
                changed = true;
            }
        }
        Ok(changed)
    }

    pub(super) fn refresh_battery_if_stale(
        &self,
        live: &mut LiveState,
    ) -> (JobBatteryState, Option<String>) {
        if let Some(cached) = &live.cached_battery
            && cached.at.elapsed() < BATTERY_POLL_INTERVAL
        {
            return (cached.state.clone(), cached.error.clone());
        }
        let (state, error) = match self.ports.battery.read() {
            Ok(Some(reading)) => (
                JobBatteryState::Reading {
                    percent: reading.percent,
                    charging: reading.charging,
                },
                None,
            ),
            Ok(None) => (JobBatteryState::None, None),
            Err(error) => (JobBatteryState::Unknown, Some(error.to_string())),
        };
        live.cached_battery = Some(CachedBattery {
            at: Instant::now(),
            state: state.clone(),
            error: error.clone(),
        });
        (state, error)
    }

    pub(super) async fn check_battery_start(&self, floor: Option<u8>) -> Option<String> {
        let floor = floor?;
        let (state, error) = {
            let mut live = self.live.lock().await;
            self.refresh_battery_if_stale(&mut live)
        };
        match (state, error) {
            (JobBatteryState::None, _) => None,
            (JobBatteryState::Reading { percent, .. }, _) if percent >= floor => None,
            (JobBatteryState::Reading { percent, .. }, _) => Some(format!(
                "battery {percent}% is below the {floor}% start floor"
            )),
            (JobBatteryState::Unknown, Some(err)) => Some(format!("cannot read battery: {err}")),
            (JobBatteryState::Unknown, None) => {
                Some("cannot read battery: battery state unknown".to_owned())
            }
        }
    }

    async fn check_battery_stop(&self, all: &[JobRecord]) -> Result<bool, BackendError> {
        let running_on_this_machine: Vec<String> = all
            .iter()
            .filter(|job| {
                job.role != JobRole::Origin
                    && job.state.status() == JobStatus::Running
                    && job.stop_requested.is_none()
            })
            .map(|job| job.id.clone())
            .collect();
        if running_on_this_machine.is_empty() {
            return Ok(false);
        }
        let (stop_floor, state, error) = {
            let mut live = self.live.lock().await;
            let Some(stop_floor) = live.battery_policy.stop else {
                return Ok(false);
            };
            let due = live
                .last_battery_stop_check
                .is_none_or(|at| at.elapsed() >= BATTERY_POLL_INTERVAL);
            if !due {
                return Ok(false);
            }
            live.last_battery_stop_check = Some(Instant::now());
            let (state, error) = self.refresh_battery_if_stale(&mut live);
            (stop_floor, state, error)
        };
        match (state, error) {
            (JobBatteryState::None, _) => {
                self.live.lock().await.battery_warned = false;
                Ok(false)
            }
            (JobBatteryState::Reading { percent, .. }, _) if percent >= stop_floor => {
                self.live.lock().await.battery_warned = false;
                Ok(false)
            }
            (JobBatteryState::Reading { percent, .. }, _) => {
                tracing::warn!(
                    event = "jobs.battery_stop",
                    subsystem = "jobs",
                    percent,
                    floor = stop_floor,
                    "stopping running jobs below the battery stop floor"
                );
                let now = self.clock.now_ms();
                for id in running_on_this_machine {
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
                    if let Some(stop_tx) = live.runner_handles.get(&id) {
                        let _ = stop_tx.send(JobStopBy::Battery);
                    }
                }
                Ok(true)
            }
            (JobBatteryState::Unknown, error) => {
                let mut live = self.live.lock().await;
                if !live.battery_warned {
                    live.battery_warned = true;
                    let message = error.unwrap_or_else(|| "unknown error".to_owned());
                    tracing::warn!(
                        event = "jobs.battery_read",
                        subsystem = "jobs",
                        "cannot read battery while jobs are running; continuing: {message}"
                    );
                }
                Ok(false)
            }
        }
    }
}
