use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{EnvMap, testing};
use minicode_platform::process::held::JOB_ID_ENV;
use minicode_platform::process::{CommandSpec, kill_group_if_same, spawn};
use minicode_protocol::jobs::{
    JobFilesGetParams, JobFilesGetResult, JobFilesListParams, JobFilesListResult, JobFollowEvent,
    JobLogChunk, JobLogParams, JobLogReadParams, JobLogReadResult, JobOutcome, JobProjectGetParams,
    JobProjectResult, JobProjectSetParams, JobStatus, JobStopBy, JobsLogTopic, ProcessRef,
};
use minicode_protocol::{ClientKind, EndReason};
use minicode_runtime::{
    CallContext, TopicHandler, TopicItem, TopicStep, TopicStream, topic_params,
};
use tokio::io::AsyncReadExt;
use tokio::sync::{broadcast, mpsc};
use tokio::time::Instant;

use super::{RunnerManifest, WORKSPACE_PLACEHOLDER, io_failed, sanitize_part};
use crate::arguments::workspace_key;
use crate::files::{collect_outputs, read_file_chunk};
use crate::log::JobLog;
use crate::origin::is_log_complete;
use crate::policy::LOG_TAIL_CAP_BYTES;
use crate::service::{Caller, JobsService};
use crate::store::{JobRecord, JobState};

const LOG_STREAM_CHUNK_BYTES: usize = 64 * 1024;
const STOP_ESCALATION_GRACE: Duration = Duration::from_secs(5);
const PIPE_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);
const LOG_PROGRESS_FLUSH_INTERVAL: Duration = Duration::from_secs(1);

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
        let complete = self
            .service
            .store
            .get(&self.job_id)
            .await
            .ok()
            .flatten()
            .is_some_and(|job| is_log_complete(&job));
        let log_dir = self.service.job_log_dir(&self.job_id)?;
        let log = JobLog::open(log_dir).ok()?;
        let slice = log.read_from(self.cursor, LOG_STREAM_CHUNK_BYTES).ok()?;
        let next_cursor = slice.offset + slice.bytes.len() as u64;
        let eof = complete && next_cursor >= slice.total_bytes;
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
        let mut complete = is_log_complete(&job);
        let rx = if complete {
            let (tx, rx) = broadcast::channel(1);
            drop(tx);
            rx
        } else {
            let rx = {
                let mut live = self.live.lock().await;
                live.log_notifiers
                    .entry(job.id.clone())
                    .or_insert_with(|| broadcast::channel(64).0)
                    .subscribe()
            };
            if let Ok(Some(fresh)) = self.store.get(&job.id).await
                && is_log_complete(&fresh)
            {
                complete = true;
                let mut live = self.live.lock().await;
                if let Some(tx) = live.log_notifiers.remove(&job.id) {
                    let _ = tx.send(u64::MAX);
                }
            }
            rx
        };
        let (initial, next_cursor) = if let Some(dir) = self.job_log_dir(&job.id) {
            let log = JobLog::open(dir).map_err(io_failed)?;
            let slice = log
                .read_from(params.offset, LOG_STREAM_CHUNK_BYTES)
                .map_err(io_failed)?;
            let next_cursor = slice.offset + slice.bytes.len() as u64;
            let eof = complete && next_cursor >= slice.total_bytes;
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
                    eof: complete,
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
        let files_dir = (!job.files.is_empty())
            .then(|| self.job_files_dir(&job.id))
            .flatten()
            .filter(|dir| dir.exists())
            .map(|dir| dir.display().to_string());
        Ok(JobFilesListResult {
            files: job.files,
            files_dir,
        })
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
        let rel = params.path.clone();
        let offset = params.offset;
        let max_bytes = params.max_bytes;
        let (bytes, eof, size) =
            tokio::task::spawn_blocking(move || read_file_chunk(&dir, &rel, offset, max_bytes))
                .await
                .map_err(|error| {
                    BackendError::new(
                        ErrorCode::Internal,
                        format!("file read task failed: {error}"),
                    )
                })??;
        Ok(JobFilesGetResult {
            offset: params.offset,
            bytes_base64: BASE64.encode(&bytes),
            eof,
            size,
        })
    }

    fn project_workspace_paths(&self, project_id: &str) -> (Option<String>, Option<String>) {
        let origin_env = self.ports.remote.local_environment_id();
        if origin_env.is_empty() {
            return (None, None);
        }
        let ws_key = workspace_key(&origin_env, project_id);
        let local_files = format!("jobs/local-files/{ws_key}");
        (Some(ws_key), Some(local_files))
    }

    pub async fn project_get(
        &self,
        ctx: &CallContext,
        params: JobProjectGetParams,
    ) -> Result<JobProjectResult, BackendError> {
        let caller = self.resolve_caller(ctx, params.app.as_ref())?;
        if matches!(caller, Caller::Agent { .. }) || ctx.client.kind == ClientKind::Bridge {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "agents and bridged daemons cannot read project job permissions",
            )
            .with_reason("agent_refused"));
        }
        let machines = self.store.allowed_machines(&params.project_id).await?;
        let (workspace_key, local_files_dir) = self.project_workspace_paths(&params.project_id);
        Ok(JobProjectResult {
            project_id: params.project_id,
            machines,
            workspace_key,
            local_files_dir,
        })
    }

    pub async fn project_set(
        &self,
        ctx: &CallContext,
        params: JobProjectSetParams,
    ) -> Result<JobProjectResult, BackendError> {
        let caller = self.resolve_caller(ctx, params.app.as_ref())?;
        if matches!(caller, Caller::Agent { .. }) || ctx.client.kind == ClientKind::Bridge {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "agents and bridged daemons cannot change which machines a project allows",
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
        let (workspace_key, local_files_dir) = self.project_workspace_paths(&params.project_id);
        Ok(JobProjectResult {
            project_id: params.project_id,
            machines: saved,
            workspace_key,
            local_files_dir,
        })
    }

    pub(crate) fn spawn_runner_job(
        &self,
        job: JobRecord,
        slot: u32,
        stop_rx: mpsc::UnboundedReceiver<JobStopBy>,
    ) {
        let service = self.clone();
        tokio::spawn(async move {
            service.run_runner_job(job, slot, stop_rx).await;
        });
    }

    async fn check_pending_stop(
        &self,
        job_id: &str,
        stop_rx: &mut mpsc::UnboundedReceiver<JobStopBy>,
    ) -> Option<JobStopBy> {
        if let Ok(by) = stop_rx.try_recv() {
            return Some(by);
        }
        self.store
            .get(job_id)
            .await
            .ok()
            .flatten()
            .and_then(|row| row.stop_requested)
    }

    async fn run_runner_job(
        &self,
        job: JobRecord,
        slot: u32,
        mut stop_rx: mpsc::UnboundedReceiver<JobStopBy>,
    ) {
        let job_id = job.id.clone();
        let Some(runtime) = self.runtime.clone() else {
            self.release_runner_slot(&job_id, slot, &job.cwd, job.commit_sha.as_deref())
                .await;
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
        let Some(manifest) = job
            .transfer_manifest
            .as_deref()
            .and_then(|raw| serde_json::from_str::<RunnerManifest>(raw).ok())
        else {
            self.release_runner_slot(&job_id, slot, &job.cwd, job.commit_sha.as_deref())
                .await;
            let _ = self
                .finish_job(
                    &job_id,
                    JobOutcome::NotStarted {
                        message: "runner job is missing its transfer manifest".to_owned(),
                    },
                )
                .await;
            return;
        };
        let commit = match job.commit_sha.clone() {
            Some(commit) => commit,
            None => {
                self.release_runner_slot(&job_id, slot, &manifest.workspace_key, None)
                    .await;
                let _ = self
                    .finish_job(
                        &job_id,
                        JobOutcome::NotStarted {
                            message: "missing commit for remote job".to_owned(),
                        },
                    )
                    .await;
                return;
            }
        };
        if let Some(by) = self.check_pending_stop(&job_id, &mut stop_rx).await {
            self.release_runner_slot(&job_id, slot, &manifest.workspace_key, Some(&commit))
                .await;
            let _ = self.finish_job(&job_id, JobOutcome::Stopped { by }).await;
            return;
        }
        if self.check_runner_consent(manifest.purpose).await.is_err() {
            self.release_runner_slot(&job_id, slot, &manifest.workspace_key, Some(&commit))
                .await;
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
            self.release_runner_slot(&job_id, slot, &manifest.workspace_key, Some(&commit))
                .await;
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
                self.release_runner_slot(&job_id, slot, &manifest.workspace_key, Some(&commit))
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

        if let Some(by) = self.check_pending_stop(&job_id, &mut stop_rx).await {
            self.release_runner_slot(&job_id, slot, &manifest.workspace_key, Some(&commit))
                .await;
            let _ = self.finish_job(&job_id, JobOutcome::Stopped { by }).await;
            return;
        }
        if self.check_runner_consent(manifest.purpose).await.is_err() {
            self.release_runner_slot(&job_id, slot, &manifest.workspace_key, Some(&commit))
                .await;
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
        if testing::pause_armed("jobs.runner.before_mark_running") {
            let _ =
                tokio::task::spawn_blocking(|| testing::pause("jobs.runner.before_mark_running"))
                    .await;
        }
        let now = self.clock.now_ms();
        let marked = self
            .store
            .mark_running(
                &job_id,
                ProcessRef {
                    pid: identity.pid,
                    started_at: identity.started_at.clone(),
                },
                now,
            )
            .await;
        if !matches!(marked, Ok(ref rec) if rec.state.status() == JobStatus::Running) {
            let _ = kill_group_if_same(&identity);
            let (_, _, _, mut handle) = child.into_parts();
            let _ = tokio::time::timeout(STOP_ESCALATION_GRACE, handle.wait()).await;
            self.release_runner_slot(&job_id, slot, &manifest.workspace_key, Some(&commit))
                .await;
            let outcome = match marked {
                Ok(rec) => match rec.state {
                    JobState::Ended { outcome, .. } => outcome,
                    _ => JobOutcome::Lost {
                        message: "job left starting state before running".to_owned(),
                    },
                },
                Err(error) => JobOutcome::Lost {
                    message: error.message,
                },
            };
            let _ = self.finish_job(&job_id, outcome).await;
            return;
        }
        let _ = self.publish_active().await;
        {
            let live = self.live.lock().await;
            if let Some(entry) = live.followers.get(&job_id) {
                let _ = entry.tx.send(JobFollowEvent::Admitted);
            }
        }

        let (stdin, mut stdout, mut stderr, mut handle) = child.into_parts();
        drop(stdin);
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
        let log_dir_writer = log_dir.clone();
        let mut log_writer = tokio::spawn(async move {
            let log = match JobLog::open(log_dir_writer) {
                Ok(log) => log,
                Err(error) => {
                    return Some(format!(
                        "runner could not open job log; log output may be incomplete: {error}"
                    ));
                }
            };
            let mut last_flush = Instant::now() - LOG_PROGRESS_FLUSH_INTERVAL;
            let mut latest_total: Option<u64> = None;
            let mut write_warning: Option<String> = None;
            static RUNNER_LOG_FAULT_FIRED: std::sync::atomic::AtomicBool =
                std::sync::atomic::AtomicBool::new(false);
            while let Some(chunk) = log_rx.recv().await {
                if write_warning.is_some() {
                    continue;
                }
                let appended =
                    if minicode_kernel::testing::fault("jobs.runner.fail_log_append_once")
                        && !RUNNER_LOG_FAULT_FIRED.swap(true, std::sync::atomic::Ordering::SeqCst)
                    {
                        Err(std::io::Error::other("injected runner log append failure"))
                    } else {
                        log.append(&chunk)
                    };
                match appended {
                    Ok(total) => {
                        latest_total = Some(total);
                        if last_flush.elapsed() >= LOG_PROGRESS_FLUSH_INTERVAL {
                            let now = log_service.clock.now_ms();
                            let _ = log_service
                                .store
                                .update_log_progress(&log_job_id, total, total, now)
                                .await;
                            last_flush = Instant::now();
                        }
                        let live = log_service.live.lock().await;
                        if let Some(tx) = live.log_notifiers.get(&log_job_id) {
                            let _ = tx.send(total);
                        }
                    }
                    Err(error) => {
                        write_warning = Some(format!(
                            "runner log write failed; log output may be incomplete: {error}"
                        ));
                    }
                }
            }
            if let Some(total) = latest_total {
                let now = log_service.clock.now_ms();
                let _ = log_service
                    .store
                    .update_log_progress(&log_job_id, total, total, now)
                    .await;
            }
            write_warning
        });

        let mut stopped_by: Option<JobStopBy> = marked
            .ok()
            .and_then(|row| row.stop_requested)
            .or_else(|| stop_rx.try_recv().ok());
        if stopped_by.is_none() && self.check_runner_consent(manifest.purpose).await.is_err() {
            stopped_by = Some(JobStopBy::User);
        }

        let timeout = job
            .timeout_ms
            .map(|ms| Instant::now() + Duration::from_millis(ms));
        let exit = if stopped_by.is_some() {
            let term = handle.terminate();
            if tokio::time::timeout(STOP_ESCALATION_GRACE, term)
                .await
                .is_err()
            {
                handle.kill().await
            } else {
                handle.wait().await
            }
        } else {
            loop {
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
            }
        };

        let out_abort = out_reader.abort_handle();
        let err_abort = err_reader.abort_handle();
        let drain_all = async {
            let _ = out_reader.await;
            let _ = err_reader.await;
        };
        if tokio::time::timeout(PIPE_DRAIN_TIMEOUT, drain_all)
            .await
            .is_err()
        {
            out_abort.abort();
            err_abort.abort();
        }
        let log_writer_abort = log_writer.abort_handle();
        let log_warning = match tokio::time::timeout(PIPE_DRAIN_TIMEOUT, &mut log_writer).await {
            Ok(Ok(warning)) => warning,
            Ok(Err(error)) => Some(format!(
                "runner log writer failed before EOF; log output may be incomplete: {error}"
            )),
            Err(_) => {
                log_writer_abort.abort();
                let _ = log_writer.await;
                Some(
                    "runner log writer timed out before EOF; log output may be incomplete"
                        .to_owned(),
                )
            }
        };

        let now = self.clock.now_ms();
        let _ = self.store.clear_command(&job_id, now).await;

        let mut runner_warnings = Vec::new();
        if let Some(warning) = log_warning {
            runner_warnings.push(warning);
        }

        if !manifest.collect.is_empty() {
            let files_dir = runtime.workspaces.files_dir(&job_id);
            let ws_collect = ws_path.clone();
            let patterns = manifest.collect.clone();
            let collected = tokio::task::spawn_blocking(move || {
                collect_outputs(&ws_collect, &patterns, &files_dir)
            })
            .await
            .map_err(|error| {
                BackendError::new(ErrorCode::Internal, format!("collect task failed: {error}"))
            })
            .and_then(|res| res);
            match collected {
                Ok(out) => {
                    if let Err(error) = self.store.update_files(&job_id, out.entries, now).await {
                        let msg =
                            format!("failed to store collected file manifest: {}", error.message);
                        tracing::warn!(
                            event = "jobs.collect_manifest_failed",
                            subsystem = "jobs",
                            job_id = job_id.as_str(),
                            "{msg}"
                        );
                        runner_warnings.push(msg.clone());
                        self.append_runner_log_note(
                            &job_id,
                            &log_dir,
                            &format!("minicode: {msg}\n"),
                        )
                        .await;
                    }
                    for missing in out.unmatched_patterns {
                        let msg = format!("--collect pattern {missing:?} matched no files");
                        runner_warnings.push(msg.clone());
                        self.append_runner_log_note(
                            &job_id,
                            &log_dir,
                            &format!("minicode: {msg}\n"),
                        )
                        .await;
                    }
                }
                Err(error) => {
                    let msg = format!("failed to collect outputs: {}", error.message);
                    tracing::warn!(
                        event = "jobs.collect_failed",
                        subsystem = "jobs",
                        job_id = job_id.as_str(),
                        "{msg}"
                    );
                    runner_warnings.push(msg.clone());
                    self.append_runner_log_note(&job_id, &log_dir, &format!("minicode: {msg}\n"))
                        .await;
                }
            }
        }
        if !runner_warnings.is_empty() {
            let capped = crate::policy::cap_file_warnings(&runner_warnings);
            let _ = self.store.update_file_warnings(&job_id, capped, now).await;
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
    }

    async fn append_runner_log_note(&self, job_id: &str, log_dir: &Path, line: &str) {
        let dir = log_dir.to_path_buf();
        let bytes = line.as_bytes().to_vec();
        if let Ok(Ok(total)) = tokio::task::spawn_blocking(move || {
            let log = JobLog::open(dir)?;
            log.append(&bytes)
        })
        .await
        {
            let now = self.clock.now_ms();
            let _ = self
                .store
                .update_log_progress(job_id, total, total, now)
                .await;
            let live = self.live.lock().await;
            if let Some(tx) = live.log_notifiers.get(job_id) {
                let _ = tx.send(total);
            }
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
            let upload_dir = runtime.workspaces.upload_dir(job_id);
            let _ = tokio::task::spawn_blocking(move || fs::remove_dir_all(upload_dir)).await;
            runtime
                .workspaces
                .unpin_and_prune(workspace_key, job_id, commit)
                .await;
        }
        let mut live = self.live.lock().await;
        if live
            .busy_slots
            .get(&slot)
            .is_some_and(|(owner_id, _)| owner_id == job_id)
        {
            live.busy_slots.remove(&slot);
        }
        live.runner_handles.remove(job_id);
    }
}

async fn sleep_until_opt(deadline: Option<Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending::<()>().await,
    }
}
