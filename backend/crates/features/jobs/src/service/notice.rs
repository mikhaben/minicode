use std::time::Duration;

use minicode_kernel::error::BackendError;
use minicode_protocol::jobs::{JobOutcome, JobRole};

use super::JobsService;
use crate::ports::JobResultNotice;
use crate::store::JobRecord;

const NOTICE_RETRY_START: Duration = Duration::from_secs(2);
const NOTICE_RETRY_MAX: Duration = Duration::from_secs(60);

impl JobsService {
    pub(super) async fn resume_stop_notices(&self) -> Result<(), BackendError> {
        for job_id in self.store.list_undelivered_local().await? {
            self.spawn_stop_notice(job_id);
        }
        Ok(())
    }

    pub(super) fn spawn_stop_notice(&self, job_id: String) {
        let service = self.clone();
        tokio::spawn(async move {
            let mut backoff = NOTICE_RETRY_START;
            while let Err(error) = service.deliver_stop_notice(&job_id).await {
                tracing::warn!(
                    event = "jobs.stop_notice",
                    subsystem = "jobs",
                    job_id = job_id.as_str(),
                    "cannot tell the session its job was stopped; retrying: {}",
                    error.message
                );
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(NOTICE_RETRY_MAX);
            }
        });
    }

    async fn deliver_stop_notice(&self, job_id: &str) -> Result<(), BackendError> {
        let Some(job) = self.store.get(job_id).await? else {
            return Ok(());
        };
        match job.state.outcome() {
            Some(outcome) if !job.delivered => self.deliver_result(&job, outcome).await,
            _ => Ok(()),
        }
    }

    pub(crate) async fn deliver_result(
        &self,
        job: &JobRecord,
        outcome: &JobOutcome,
    ) -> Result<(), BackendError> {
        if let Some(session_id) = &job.session_id {
            let duration_ms = match (job.state.started_at(), job.state.ended_at()) {
                (Some(started), Some(ended)) if ended >= started => {
                    Some(ended.saturating_sub(started))
                }
                _ => None,
            };
            let machine = (job.role == JobRole::Origin).then(|| {
                job.machine_name
                    .as_deref()
                    .or(job.machine_id.as_deref())
                    .unwrap_or("remote")
            });
            let missing_files = self.file_warnings_for(job);
            let ssh_command = self.failed_job_ssh(job, outcome);
            self.ports
                .delivery
                .job_ended(JobResultNotice {
                    app: job.app,
                    session_id,
                    job_id: &job.id,
                    title: &job.title,
                    machine,
                    outcome,
                    commit: job.commit_sha.as_deref(),
                    started: job.state.started_at().is_some(),
                    duration_ms,
                    missing_files: &missing_files,
                    user_stopped: job.user_stopped_with(outcome),
                    ssh_command: ssh_command.as_deref(),
                })
                .await?;
        }
        let pruned = self
            .store
            .mark_delivered(&job.id, self.clock.now_ms())
            .await?;
        self.remove_pruned_artifacts(&pruned);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
