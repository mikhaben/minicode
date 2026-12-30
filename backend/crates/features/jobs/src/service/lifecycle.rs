use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::testing;
use minicode_protocol::ClientKind;
use minicode_protocol::Method;
use minicode_protocol::jobs::{
    JobFollowEvent, JobOutcome, JobRole, JobStopBy, JobStopParams, JobStopResult,
};
use minicode_runtime::CallContext;

use super::follow::{queue_position_of, validate_job_id};
use super::{Caller, JobsService, USER_STOP_GRACE_MS};
use crate::store::{JobRecord, JobState};

impl JobsService {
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
                if testing::pause_armed("jobs.stop.before_end_waiting") {
                    let _ = tokio::task::spawn_blocking(|| {
                        testing::pause("jobs.stop.before_end_waiting")
                    })
                    .await;
                }
                let (record, recorded) = self
                    .finish_job_if_waiting(&job.id, JobOutcome::Stopped { by })
                    .await?;
                if recorded {
                    if job.role == JobRole::Runner {
                        let mut live = self.live.lock().await;
                        live.uploads.remove(&job.id);
                        live.upload_reservations.remove(&job.id);
                        drop(live);
                        if let Some(rt) = &self.runtime {
                            let dir = rt.workspaces.upload_dir(&job.id);
                            let _ =
                                tokio::task::spawn_blocking(move || std::fs::remove_dir_all(dir))
                                    .await;
                        }
                    }
                    record
                } else if matches!(
                    record.state,
                    JobState::Starting { .. } | JobState::Running { .. }
                ) {
                    self.request_active_stop(&record.id, by, now).await?
                } else {
                    record
                }
            }
            JobState::Starting { .. } | JobState::Running { .. } => {
                self.request_active_stop(&job.id, by, now).await?
            }
            JobState::Ended { .. } => job,
        };
        let all = self.store.list_summaries().await?;
        let pos = queue_position_of(&all, &updated.id);
        Ok(JobStopResult {
            job: updated.to_wire(pos),
        })
    }

    async fn request_active_stop(
        &self,
        job_id: &str,
        by: JobStopBy,
        now: i64,
    ) -> Result<JobRecord, BackendError> {
        let updated = self.store.set_stop_requested(job_id, by, now).await?;
        let live = self.live.lock().await;
        if let Some(entry) = live.followers.get(job_id) {
            let _ = entry.tx.send(JobFollowEvent::Stop {
                by,
                grace_ms: USER_STOP_GRACE_MS,
            });
        }
        if let Some(stop_tx) = live.runner_handles.get(job_id) {
            let _ = stop_tx.send(by);
        }
        drop(live);
        self.publish_active().await?;
        Ok(updated)
    }

    pub(crate) async fn finish_job(
        &self,
        job_id: &str,
        outcome: JobOutcome,
    ) -> Result<(JobRecord, bool), BackendError> {
        let log_writer = self.log_writer(job_id).await?;
        let mut writing = match &log_writer {
            Some(writer) => Some(writer.lock().await),
            None => None,
        };
        if let Some(writer) = writing.as_deref_mut() {
            self.save_log_progress(job_id, writer).await;
        }
        let now = self.clock.now_ms();
        let (record, recorded, pruned) = self.store.mark_ended(job_id, outcome, now).await?;
        drop(writing);
        self.apply_ended_side_effects(&record, recorded, pruned)
            .await?;
        Ok((record, recorded))
    }

    pub(crate) async fn finish_job_if_waiting(
        &self,
        job_id: &str,
        outcome: JobOutcome,
    ) -> Result<(JobRecord, bool), BackendError> {
        let now = self.clock.now_ms();
        let (record, recorded, pruned) = self.store.end_if_waiting(job_id, outcome, now).await?;
        self.apply_ended_side_effects(&record, recorded, pruned)
            .await?;
        Ok((record, recorded))
    }

    pub(crate) async fn finish_job_if_waiting_or_starting(
        &self,
        job_id: &str,
        outcome: JobOutcome,
    ) -> Result<(JobRecord, bool), BackendError> {
        let now = self.clock.now_ms();
        let (record, recorded, pruned) = self
            .store
            .end_if_waiting_or_starting(job_id, outcome, now)
            .await?;
        self.apply_ended_side_effects(&record, recorded, pruned)
            .await?;
        Ok((record, recorded))
    }

    async fn apply_ended_side_effects(
        &self,
        record: &JobRecord,
        recorded: bool,
        pruned: Vec<String>,
    ) -> Result<(), BackendError> {
        self.remove_pruned_artifacts(&pruned);
        if recorded {
            let job_id = record.id.as_str();
            let mut live = self.live.lock().await;
            live.leases.remove(job_id);
            live.disconnected_since.remove(job_id);
            live.abandoned_since.remove(job_id);
            live.pending_reconnect_on_boot.remove(job_id);
            live.log_writers.remove(job_id);
            self.sync_awake_guard(&mut live);
            if let Some(entry) = live.followers.get(job_id) {
                if let Some(outcome) = record.state.outcome() {
                    let _ = entry.tx.send(JobFollowEvent::Ended {
                        outcome: outcome.clone(),
                    });
                }
                if entry.subscribers == 0 {
                    live.followers.remove(job_id);
                }
            }
            if let Some(tx) = live.log_notifiers.remove(job_id) {
                let _ = tx.send(u64::MAX);
            }
            drop(live);
            if !record.delivered {
                self.spawn_stop_notice(record.id.clone());
            }
            self.schedule_local().await?;
        }
        Ok(())
    }
}
