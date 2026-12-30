use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use minicode_kernel::ProcessIdentity;
use minicode_kernel::error::BackendError;
use minicode_platform::process::kill_group_if_same;
use minicode_protocol::jobs::{JobFollowEvent, JobOutcome, JobStopBy};
use tokio::sync::Mutex;
use tokio::time::Instant;

use super::ActiveUpload;
use crate::policy::{RUNNER_REAP_GRACE, UPLOAD_IDLE_TIMEOUT};
use crate::service::JobsService;

impl JobsService {
    pub(crate) fn remove_pruned_artifacts(&self, ids: &[String]) {
        let Some(runtime) = &self.runtime else {
            return;
        };
        if ids.is_empty() {
            return;
        }
        let dirs: Vec<PathBuf> = ids
            .iter()
            .flat_map(|id| {
                [
                    runtime.workspaces.files_dir(id),
                    runtime.workspaces.log_dir(id),
                    runtime.workspaces.upload_dir(id),
                    runtime.workspaces.tmp_dir(id),
                ]
            })
            .collect();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn_blocking(move || {
                for dir in dirs {
                    let _ = fs::remove_dir_all(dir);
                }
            });
        } else {
            for dir in dirs {
                let _ = fs::remove_dir_all(dir);
            }
        }
    }

    pub(crate) async fn recover_runner_on_boot(&self) -> Result<(), BackendError> {
        let now = self.clock.now_ms();
        let (previous, pruned) = self
            .store
            .mark_runner_jobs_lost_on_boot("the machine restarted", now)
            .await?;
        self.remove_pruned_artifacts(&pruned);
        if previous.is_empty() {
            return Ok(());
        }
        let mut to_reap = Vec::new();
        for job in previous {
            {
                let mut live = self.live.lock().await;
                if let Some(tx) = live.log_notifiers.remove(&job.id) {
                    let _ = tx.send(u64::MAX);
                }
            }
            let Some(process) = job.state.process().cloned() else {
                continue;
            };
            let identity = ProcessIdentity {
                pid: process.pid,
                pgid: process.pid,
                started_at: process.started_at.clone(),
            };
            let _ = kill_group_if_same(&identity);
            if matches!(
                self.ports
                    .process
                    .is_group_alive(process.pid, &process.started_at),
                Ok(false)
            ) {
                continue;
            }
            let slot = job.runner_slot.unwrap_or(0);
            {
                let mut live = self.live.lock().await;
                live.blocked_slots.insert(
                    slot,
                    format!(
                        "slot closed: previous job {} process group {} did not exit after restart",
                        job.id, process.pid
                    ),
                );
                live.blocked_processes.insert(slot, process.clone());
            }
            to_reap.push((slot, process));
        }
        if !to_reap.is_empty() {
            let service = self.clone();
            tokio::spawn(async move {
                let deadline = Instant::now() + RUNNER_REAP_GRACE;
                let mut remaining = to_reap;
                while !remaining.is_empty() && Instant::now() < deadline {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    let mut exited_slots = Vec::new();
                    remaining.retain(|(slot, proc_ref)| {
                        let dead = matches!(
                            service
                                .ports
                                .process
                                .is_group_alive(proc_ref.pid, &proc_ref.started_at),
                            Ok(false)
                        );
                        if dead {
                            exited_slots.push(*slot);
                        }
                        !dead
                    });
                    if !exited_slots.is_empty() {
                        let mut live = service.live.lock().await;
                        for slot in exited_slots {
                            live.blocked_slots.remove(&slot);
                            live.blocked_processes.remove(&slot);
                        }
                        drop(live);
                        let _ = service.schedule_local().await;
                    }
                }
            });
        }
        Ok(())
    }

    pub(crate) async fn reap_stale_uploads(&self) -> bool {
        let candidates: Vec<(String, Arc<Mutex<ActiveUpload>>)> = {
            let live = self.live.lock().await;
            live.uploads
                .iter()
                .map(|(id, arc)| (id.clone(), Arc::clone(arc)))
                .collect()
        };
        let mut expired_ids = Vec::new();
        for (id, arc) in candidates {
            let Ok(guard) = arc.try_lock() else {
                continue;
            };
            if guard.importing {
                continue;
            }
            if guard.last_progress.elapsed() >= UPLOAD_IDLE_TIMEOUT {
                expired_ids.push(id);
            }
        }
        if expired_ids.is_empty() {
            return false;
        }
        let mut dirs = Vec::new();
        {
            let mut live = self.live.lock().await;
            for id in &expired_ids {
                live.uploads.remove(id);
                live.upload_reservations.remove(id);
                if let Some(rt) = &self.runtime {
                    dirs.push(rt.workspaces.upload_dir(id));
                }
            }
            self.sync_awake_guard(&mut live);
        }
        if !dirs.is_empty() {
            let _ = tokio::task::spawn_blocking(move || {
                for dir in dirs {
                    let _ = fs::remove_dir_all(dir);
                }
            })
            .await;
        }
        true
    }

    pub(crate) async fn handle_accept_remote_disabled(&self) {
        let now = self.clock.now_ms();
        let (ended, pruned) = self
            .store
            .end_preparing_runner_jobs(
                JobOutcome::Stopped {
                    by: JobStopBy::User,
                },
                now,
            )
            .await
            .unwrap_or_default();
        self.remove_pruned_artifacts(&pruned);
        if ended.is_empty() {
            return;
        }
        let mut dirs = Vec::new();
        {
            let mut live = self.live.lock().await;
            for job in &ended {
                live.uploads.remove(&job.id);
                live.upload_reservations.remove(&job.id);
                live.leases.remove(&job.id);
                if let Some(rt) = &self.runtime {
                    dirs.push(rt.workspaces.upload_dir(&job.id));
                }
                if let Some(entry) = live.followers.get(&job.id) {
                    let _ = entry.tx.send(JobFollowEvent::Ended {
                        outcome: JobOutcome::Stopped {
                            by: JobStopBy::User,
                        },
                    });
                }
                if let Some(tx) = live.log_notifiers.remove(&job.id) {
                    let _ = tx.send(u64::MAX);
                }
            }
            self.sync_awake_guard(&mut live);
        }
        if !dirs.is_empty() {
            let _ = tokio::task::spawn_blocking(move || {
                for dir in dirs {
                    let _ = fs::remove_dir_all(dir);
                }
            })
            .await;
        }
    }
}
