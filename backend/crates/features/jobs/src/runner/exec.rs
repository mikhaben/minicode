use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use minicode_kernel::EnvMap;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::process::held::JOB_ID_ENV;
use minicode_platform::process::{CommandSpec, spawn};
use minicode_protocol::EndReason;
use minicode_protocol::jobs::{
    JobFilesGetParams, JobFilesGetResult, JobFilesListParams, JobFilesListResult, JobLogChunk,
    JobLogParams, JobLogReadParams, JobLogReadResult, JobOutcome, JobProjectGetParams,
    JobProjectResult, JobProjectSetParams, JobPurpose, JobStopBy, JobsLogTopic, ProcessRef,
};
use minicode_runtime::{
    CallContext, TopicHandler, TopicItem, TopicStep, TopicStream, topic_params,
};
use tokio::io::AsyncReadExt;
use tokio::sync::{broadcast, mpsc};

use super::{RunnerManifest, WORKSPACE_PLACEHOLDER, io_failed, sanitize_part};
use crate::files::{collect_outputs, read_file_chunk};
use crate::log::JobLog;
use crate::policy::LOG_TAIL_CAP_BYTES;
use crate::service::{Caller, JobsService};
use crate::store::{JobRecord, JobState};

const LOG_STREAM_CHUNK_BYTES: usize = 64 * 1024;
const STOP_ESCALATION_GRACE: Duration = Duration::from_secs(5);

pub(crate) struct JobsLogHandler {
    service: Arc<JobsService>,
}

impl JobsLogHandler {
    pub(crate) fn new(service: Arc<JobsService>) -> Arc<JobsLogHandler> {
        Arc::new(JobsLogHandler { service })
    }
}

#[async_trait::async_trait]
impl TopicHandler for JobsLogHandler {
    async fn open(
        &self,
        ctx: CallContext,
        params: serde_json::Value,
        _cursor: Option<String>,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        let params = topic_params::<JobsLogTopic>(params)?;
        self.service.open_log(&ctx, params).await
    }
}

struct LogStream {
    service: Arc<JobsService>,
    job_id: String,
    cursor: u64,
    rx: broadcast::Receiver<u64>,
    done: bool,
}

#[async_trait::async_trait]
impl TopicStream for LogStream {
    async fn next(&mut self) -> Option<TopicStep> {
        if self.done {
            return Some(TopicStep::End {
                reason: EndReason::Unsubscribed,
                resume_cursor: None,
            });
        }
        loop {
            if let Some(chunk) = self.read_next().await {
                if chunk.eof {
                    self.done = true;
                }
                let data = serde_json::to_value(&chunk)
                    .expect("JobLogChunk always serializes")
                    .into();
                return Some(TopicStep::Event(TopicItem {
                    data,
                    cursor: self.cursor.to_string(),
                }));
            }
            match self.rx.recv().await {
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => {
                    self.done = true;
                    return Some(TopicStep::End {
                        reason: EndReason::Unsubscribed,
                        resume_cursor: None,
                    });
                }
            }
        }
    }
}

impl LogStream {
    async fn read_next(&mut self) -> Option<JobLogChunk> {
        let ended = self
            .service
            .store
            .get(&self.job_id)
            .await
            .ok()
            .flatten()
            .is_some_and(|job| matches!(job.state, JobState::Ended { .. }));
        let log_dir = self.service.job_log_dir(&self.job_id)?;
        let log = JobLog::open(log_dir).ok()?;
        let slice = log.read_from(self.cursor, LOG_STREAM_CHUNK_BYTES).ok()?;
        let next_cursor = slice.offset + slice.bytes.len() as u64;
        let eof = ended && next_cursor >= slice.total_bytes;
        if slice.bytes.is_empty() && slice.dropped_before == 0 && !eof {
            return None;
        }
        self.cursor = next_cursor;
        Some(JobLogChunk {
            offset: slice.offset,
            dropped_before: slice.dropped_before,
            data_base64: BASE64.encode(&slice.bytes),
            eof,
        })
    }
}

impl JobsService {
    pub(crate) async fn open_log(
        self: &Arc<Self>,
        ctx: &CallContext,
        params: JobLogParams,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        let caller = self.resolve_caller(ctx, params.app.as_ref())?;
        let job = self.require_visible_job(&caller, &params.job_id).await?;
        let rx = {
            let mut live = self.live.lock().await;
            live.log_notifiers
                .entry(job.id.clone())
                .or_insert_with(|| broadcast::channel(64).0)
                .subscribe()
        };
        let ended = matches!(job.state, JobState::Ended { .. });
        let (initial, next_cursor) = if let Some(dir) = self.job_log_dir(&job.id) {
            let log = JobLog::open(dir).map_err(io_failed)?;
            let slice = log
                .read_from(params.offset, LOG_STREAM_CHUNK_BYTES)
                .map_err(io_failed)?;
            let next_cursor = slice.offset + slice.bytes.len() as u64;
            let eof = ended && next_cursor >= slice.total_bytes;
            (
                JobLogChunk {
                    offset: slice.offset,
                    dropped_before: slice.dropped_before,
                    data_base64: BASE64.encode(&slice.bytes),
                    eof,
                },
                next_cursor,
            )
        } else {
            (
                JobLogChunk {
                    offset: params.offset,
                    dropped_before: 0,
                    data_base64: String::new(),
                    eof: ended,
                },
                params.offset,
            )
        };
        let done = initial.eof;
        let item = TopicItem {
            data: serde_json::to_value(&initial)
                .expect("JobLogChunk always serializes")
                .into(),
            cursor: next_cursor.to_string(),
        };
        let stream: Box<dyn TopicStream> = Box::new(LogStream {
            service: Arc::clone(self),
            job_id: job.id,
            cursor: next_cursor,
            rx,
            done,
        });
        Ok((item, stream))
    }

    pub async fn read_log(
        &self,
        ctx: &CallContext,
        params: JobLogReadParams,
    ) -> Result<JobLogReadResult, BackendError> {
        let caller = self.resolve_caller(ctx, params.app.as_ref())?;
        let job = self.require_visible_job(&caller, &params.job_id).await?;
        let Some(dir) = self.job_log_dir(&job.id) else {
            return Ok(JobLogReadResult {
                text: String::new(),
                dropped_before: 0,
                truncated: false,
                total_bytes: 0,
            });
        };
        let log = JobLog::open(dir).map_err(io_failed)?;
        let lines = params.tail_lines.unwrap_or(40) as usize;
        let cap = params
            .max_bytes
            .map(|n| (n as usize).min(LOG_TAIL_CAP_BYTES))
            .unwrap_or(LOG_TAIL_CAP_BYTES);
        let tail = log.read_tail(lines, cap).map_err(io_failed)?;
        Ok(JobLogReadResult {
            text: tail.text,
            dropped_before: tail.dropped_before,
            truncated: tail.truncated,
            total_bytes: tail.total_bytes,
        })
    }

    pub async fn files_list(
        &self,
        ctx: &CallContext,
        params: JobFilesListParams,
    ) -> Result<JobFilesListResult, BackendError> {
        let caller = self.resolve_caller(ctx, params.app.as_ref())?;
        let job = self.require_visible_job(&caller, &params.job_id).await?;
        Ok(JobFilesListResult { files: job.files })
    }

    pub async fn files_get(
        &self,
        ctx: &CallContext,
        params: JobFilesGetParams,
    ) -> Result<JobFilesGetResult, BackendError> {
        let caller = self.resolve_caller(ctx, params.app.as_ref())?;
        let job = self.require_visible_job(&caller, &params.job_id).await?;
        let dir = self.job_files_dir(&job.id).ok_or_else(|| {
            BackendError::new(ErrorCode::NotFound, "no collected files directory")
        })?;
        let (bytes, eof, size, sha256) =
            read_file_chunk(&dir, &params.path, params.offset, params.max_bytes)?;
        Ok(JobFilesGetResult {
            offset: params.offset,
            bytes_base64: BASE64.encode(&bytes),
            eof,
            size,
            sha256,
        })
    }

    pub async fn project_get(
        &self,
        ctx: &CallContext,
        params: JobProjectGetParams,
    ) -> Result<JobProjectResult, BackendError> {
        let caller = self.resolve_caller(ctx, params.app.as_ref())?;
        if matches!(caller, Caller::Agent { .. }) {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "agents cannot read or change project job permissions directly",
            )
            .with_reason("agent_refused"));
        }
        let machines = self.store.allowed_machines(&params.project_id).await?;
        Ok(JobProjectResult {
            project_id: params.project_id,
            machines,
        })
    }

    pub async fn project_set(
        &self,
        ctx: &CallContext,
        params: JobProjectSetParams,
    ) -> Result<JobProjectResult, BackendError> {
        let caller = self.resolve_caller(ctx, params.app.as_ref())?;
        if matches!(caller, Caller::Agent { .. }) {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "agents cannot change which machines a project allows",
            )
            .with_reason("agent_refused"));
        }
        let now = self.clock.now_ms();
        let saved = self
            .store
            .set_project_machines(&params.project_id, params.machines, now)
            .await?;
        {
            let mut live = self.live.lock().await;
            live.project_permissions
                .insert(params.project_id.clone(), saved.clone());
        }
        Ok(JobProjectResult {
            project_id: params.project_id,
            machines: saved,
        })
    }

    pub(crate) fn spawn_runner_job(&self, job: JobRecord, slot: u32) {
        let service = self.clone();
        tokio::spawn(async move {
            service.run_runner_job(job, slot).await;
        });
    }

    async fn run_runner_job(&self, job: JobRecord, slot: u32) {
        let job_id = job.id.clone();
        let Some(runtime) = self.runtime.clone() else {
            let _ = self
                .finish_job(
                    &job_id,
                    JobOutcome::NotStarted {
                        message: "runner runtime unavailable".to_owned(),
                    },
                )
                .await;
            return;
        };
        let manifest: RunnerManifest = job
            .transfer_manifest
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok())
            .unwrap_or(RunnerManifest {
                workspace_key: job.cwd.clone(),
                purpose: JobPurpose::Job,
                includes: Vec::new(),
                collect: Vec::new(),
                fresh: false,
            });
        if self.check_runner_consent(manifest.purpose).await.is_err() {
            let _ = self
                .finish_job(
                    &job_id,
                    JobOutcome::Stopped {
                        by: JobStopBy::User,
                    },
                )
                .await;
            return;
        }
        let Some(spec) = job.command.clone() else {
            let _ = self
                .finish_job(
                    &job_id,
                    JobOutcome::NotStarted {
                        message: "missing command for remote job".to_owned(),
                    },
                )
                .await;
            return;
        };
        let Some(commit) = job.commit_sha.clone() else {
            let _ = self
                .finish_job(
                    &job_id,
                    JobOutcome::NotStarted {
                        message: "missing commit for remote job".to_owned(),
                    },
                )
                .await;
            return;
        };
        let upload_dir = runtime.workspaces.upload_dir(&job_id);
        let include_archives: Vec<(String, PathBuf)> = manifest
            .includes
            .iter()
            .map(|name| {
                (
                    name.clone(),
                    upload_dir.join(format!("{}.part", sanitize_part(name))),
                )
            })
            .collect();

        let ws_path = match runtime
            .workspaces
            .prepare_workspace(
                &manifest.workspace_key,
                slot,
                &commit,
                manifest.fresh,
                &include_archives,
            )
            .await
        {
            Ok(path) => path,
            Err(error) => {
                let _ = fs::remove_dir_all(&upload_dir);
                runtime
                    .workspaces
                    .unpin_and_prune(&manifest.workspace_key, &job_id, Some(&commit))
                    .await;
                let _ = self
                    .finish_job(
                        &job_id,
                        JobOutcome::NotStarted {
                            message: error.message,
                        },
                    )
                    .await;
                return;
            }
        };

        let (stop_tx, mut stop_rx) = mpsc::unbounded_channel::<JobStopBy>();
        {
            let mut live = self.live.lock().await;
            live.busy_slots
                .insert(slot, (job_id.clone(), ws_path.clone()));
            live.runner_handles.insert(job_id.clone(), stop_tx);
        }

        let ws_str = ws_path.to_string_lossy().into_owned();
        let resolved_argv: Vec<String> = spec
            .argv
            .iter()
            .map(|arg| arg.replace(WORKSPACE_PLACEHOLDER, &ws_str))
            .collect();
        let cwd = match &job.rel_dir {
            Some(rel) if !rel.is_empty() => ws_path.join(rel),
            _ => ws_path.clone(),
        };
        let mut env: EnvMap = runtime.login.get().await;
        for (k, v) in &spec.env {
            env.0.insert(k.into(), v.into());
        }
        env.0.insert(JOB_ID_ENV.into(), job_id.clone().into());

        let program = PathBuf::from(&resolved_argv[0]);
        let args = resolved_argv[1..].iter().map(Into::into).collect();
        let child = match spawn(
            CommandSpec {
                program,
                args,
                cwd,
                env,
            },
            &runtime.guard,
        ) {
            Ok(child) => child,
            Err(error) => {
                self.release_runner_slot(&job_id, slot, &manifest.workspace_key, Some(&commit))
                    .await;
                let _ = self
                    .finish_job(
                        &job_id,
                        JobOutcome::NotStarted {
                            message: error.to_string(),
                        },
                    )
                    .await;
                return;
            }
        };

        let identity = child.identity().clone();
        let now = self.clock.now_ms();
        let _ = self
            .store
            .mark_running(
                &job_id,
                ProcessRef {
                    pid: identity.pid,
                    started_at: identity.started_at,
                },
                now,
            )
            .await;
        let _ = self.publish_active().await;

        let (_stdin, mut stdout, mut stderr, mut handle) = child.into_parts();
        let log_dir = runtime.workspaces.log_dir(&job_id);
        let (log_tx, mut log_rx) = mpsc::channel::<Vec<u8>>(64);
        let tx_out = log_tx.clone();
        let out_reader = tokio::spawn(async move {
            let mut buf = [0_u8; 16 * 1024];
            loop {
                match stdout.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx_out.send(buf[..n].to_vec()).await.is_err() {
                            break;
                        }
                    }
                }
            }
        });
        let err_reader = tokio::spawn(async move {
            let mut buf = [0_u8; 16 * 1024];
            loop {
                match stderr.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if log_tx.send(buf[..n].to_vec()).await.is_err() {
                            break;
                        }
                    }
                }
            }
        });

        let log_service = self.clone();
        let log_job_id = job_id.clone();
        let log_writer = tokio::spawn(async move {
            let Ok(log) = JobLog::open(log_dir) else {
                return;
            };
            while let Some(chunk) = log_rx.recv().await {
                if let Ok(total) = log.append(&chunk) {
                    let now = log_service.clock.now_ms();
                    let _ = log_service
                        .store
                        .update_log_progress(&log_job_id, total, total, now)
                        .await;
                    let live = log_service.live.lock().await;
                    if let Some(tx) = live.log_notifiers.get(&log_job_id) {
                        let _ = tx.send(total);
                    }
                }
            }
        });

        let timeout = job
            .timeout_ms
            .map(|ms| tokio::time::Instant::now() + Duration::from_millis(ms));
        let mut stopped_by: Option<JobStopBy> = None;
        let exit = loop {
            tokio::select! {
                exit = handle.wait() => break exit,
                by = stop_rx.recv() => {
                    if let Some(by) = by && stopped_by.is_none() {
                        stopped_by = Some(by);
                        let term = handle.terminate();
                        if tokio::time::timeout(STOP_ESCALATION_GRACE, term).await.is_err() {
                            break handle.kill().await;
                        }
                        break handle.wait().await;
                    }
                }
                _ = sleep_until_opt(timeout), if stopped_by.is_none() => {
                    stopped_by = Some(JobStopBy::Timeout);
                    let term = handle.terminate();
                    if tokio::time::timeout(STOP_ESCALATION_GRACE, term).await.is_err() {
                        break handle.kill().await;
                    }
                    break handle.wait().await;
                }
            }
        };

        let _ = out_reader.await;
        let _ = err_reader.await;
        let _ = log_writer.await;

        let now = self.clock.now_ms();
        let _ = self.store.clear_command(&job_id, now).await;

        if !manifest.collect.is_empty() {
            let files_dir = runtime.workspaces.files_dir(&job_id);
            match collect_outputs(&ws_path, &manifest.collect, &files_dir) {
                Ok(entries) => {
                    let _ = self.store.update_files(&job_id, entries, now).await;
                }
                Err(error) => {
                    tracing::warn!(
                        event = "jobs.collect_failed",
                        subsystem = "jobs",
                        job_id = job_id.as_str(),
                        "failed to collect job outputs: {}",
                        error.message
                    );
                }
            }
        }

        let outcome = match stopped_by {
            Some(by) => JobOutcome::Stopped { by },
            None => match (exit.code, exit.signal) {
                (Some(code), _) => JobOutcome::Exited { code },
                (None, Some(signal)) => JobOutcome::Signaled { signal },
                (None, None) => JobOutcome::Lost {
                    message: "runner command exited without status".to_owned(),
                },
            },
        };

        self.release_runner_slot(&job_id, slot, &manifest.workspace_key, Some(&commit))
            .await;
        let _ = self.finish_job(&job_id, outcome).await;
        let live = self.live.lock().await;
        if let Some(tx) = live.log_notifiers.get(&job_id) {
            let _ = tx.send(u64::MAX);
        }
    }

    async fn release_runner_slot(
        &self,
        job_id: &str,
        slot: u32,
        workspace_key: &str,
        commit: Option<&str>,
    ) {
        if let Some(runtime) = &self.runtime {
            let _ = fs::remove_dir_all(runtime.workspaces.upload_dir(job_id));
            runtime
                .workspaces
                .unpin_and_prune(workspace_key, job_id, commit)
                .await;
        }
        let mut live = self.live.lock().await;
        live.busy_slots.remove(&slot);
        live.runner_handles.remove(job_id);
    }
}

async fn sleep_until_opt(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending::<()>().await,
    }
}
