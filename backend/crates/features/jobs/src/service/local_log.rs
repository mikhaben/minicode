use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::Method;
use minicode_protocol::jobs::{
    JobLogAppendParams, JobLogAppendResult, JobRole, JobStatus, JobsLogAppend,
};
use minicode_runtime::CallContext;
use tokio::sync::Mutex;
use tokio::time::Instant;

use super::JobsService;
use super::follow::check_local_owner;
use crate::log::{JobLog, LogAppend};
use crate::policy::LOG_APPEND_BYTES;
use crate::store::JobState;

const LOG_PROGRESS_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct LogWriter {
    unsaved_total: Option<u64>,
    saved_at: Option<Instant>,
}

impl JobsService {
    pub async fn append_log(
        &self,
        ctx: &CallContext,
        params: JobLogAppendParams,
    ) -> Result<JobLogAppendResult, BackendError> {
        let caller = self.resolve_caller(ctx, params.app.as_ref())?;
        let job = self.require_owned_job(&caller, &params.job_id).await?;
        if job.role != JobRole::Local {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                format!("{} applies only to local jobs", JobsLogAppend::NAME),
            )
            .with_reason("not_local_job"));
        }
        check_local_owner(&caller, &job)?;
        let data = decode_output(&params.data_base64)?;
        let dir = self.job_log_dir(&job.id).ok_or_else(|| {
            BackendError::new(ErrorCode::Unavailable, "job logs are not configured")
        })?;

        let Some(writer) = self.log_writer(&job.id).await? else {
            return Err(not_running(&job.id));
        };
        let mut writer = writer.lock_owned().await;
        let running = self
            .store
            .get(&job.id)
            .await?
            .is_some_and(|job| job.state.status() == JobStatus::Running);
        if !running {
            return Err(not_running(&job.id));
        }
        let offset = params.offset;
        let (mut writer, appended) = tokio::task::spawn_blocking(move || {
            let appended = JobLog::open(dir).and_then(|log| log.append_at(offset, &data));
            if let Ok(LogAppend::Stored { total_bytes }) = &appended {
                writer.unsaved_total = Some(*total_bytes);
            }
            (writer, appended)
        })
        .await
        .map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot store job output: {error}"),
            )
        })?;
        let total_bytes = match appended {
            Ok(LogAppend::Stored { total_bytes }) => total_bytes,
            Ok(LogAppend::Gap { total_bytes }) => {
                return Err(BackendError::new(
                    ErrorCode::Conflict,
                    format!(
                        "job {} has {total_bytes} bytes of output stored, not {offset}",
                        job.id
                    ),
                )
                .with_reason("log_gap"));
            }
            Err(error) => {
                return Err(BackendError::new(
                    ErrorCode::Internal,
                    format!("cannot store job output: {error}"),
                ));
            }
        };
        if let Some(tx) = self.live.lock().await.log_notifiers.get(&job.id) {
            let _ = tx.send(total_bytes);
        }
        if writer
            .saved_at
            .is_none_or(|saved| saved.elapsed() >= LOG_PROGRESS_INTERVAL)
        {
            self.save_writer(&job.id, &mut writer).await?;
        }
        Ok(JobLogAppendResult { total_bytes })
    }

    pub(super) async fn log_writer(
        &self,
        job_id: &str,
    ) -> Result<Option<Arc<Mutex<LogWriter>>>, BackendError> {
        let mut live = self.live.lock().await;
        if let Some(writer) = live.log_writers.get(job_id) {
            return Ok(Some(Arc::clone(writer)));
        }
        let may_log = self.store.get(job_id).await?.is_some_and(|job| {
            job.role == JobRole::Local && !matches!(job.state, JobState::Ended { .. })
        });
        Ok(may_log.then(|| Arc::clone(live.log_writers.entry(job_id.to_owned()).or_default())))
    }

    pub(super) async fn save_log_progress(&self, job_id: &str, writer: &mut LogWriter) {
        if let Err(error) = self.save_writer(job_id, writer).await {
            tracing::warn!(
                event = "jobs.log_progress",
                subsystem = "jobs",
                job_id,
                "cannot save the size of a job's log: {}",
                error.message
            );
        }
    }

    async fn save_writer(&self, job_id: &str, writer: &mut LogWriter) -> Result<(), BackendError> {
        if let Some(total) = writer.unsaved_total {
            self.store
                .update_log_progress(job_id, total, total, self.clock.now_ms())
                .await?;
            writer.unsaved_total = None;
            writer.saved_at = Some(Instant::now());
        }
        Ok(())
    }
}

fn not_running(job_id: &str) -> BackendError {
    BackendError::new(ErrorCode::Conflict, format!("job {job_id} is not running"))
        .with_reason("job_not_running")
}

fn decode_output(encoded: &str) -> Result<Vec<u8>, BackendError> {
    let actual = base64::decoded_len_estimate(encoded.len());
    let data = if actual <= LOG_APPEND_BYTES + 2 {
        BASE64.decode(encoded).map_err(|error| {
            BackendError::new(
                ErrorCode::BadRequest,
                format!("invalid base64 output: {error}"),
            )
        })?
    } else {
        let padding = encoded
            .bytes()
            .rev()
            .take(2)
            .take_while(|&b| b == b'=')
            .count();
        return Err(output_too_large(actual - padding));
    };
    if data.len() > LOG_APPEND_BYTES {
        return Err(output_too_large(data.len()));
    }
    Ok(data)
}

fn output_too_large(actual: usize) -> BackendError {
    BackendError::limit(
        LimitExceeded {
            name: "job_log_append_bytes",
            limit: LOG_APPEND_BYTES as u64,
            actual: actual as u64,
        },
        "job output chunk is too large:",
    )
}

#[cfg(test)]
mod tests;
