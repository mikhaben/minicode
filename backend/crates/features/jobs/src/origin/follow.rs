use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures::StreamExt;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::testing;
use minicode_protocol::jobs::{
    Job, JobAckParams, JobFilesGetParams, JobFilesGetResult, JobFilesListParams,
    JobFilesListResult, JobFollowEvent, JobFollowParams, JobLogChunk, JobLogParams, JobOutcome,
    JobSourcePutParams, JobSourcePutResult, JobStatus, JobStopParams, JobsAck, JobsFilesGet,
    JobsFilesList, JobsFollowTopic, JobsLogTopic, JobsSourcePut, JobsStop,
};
use minicode_protocol::{Method, Topic};
use serde_json::json;
use tokio::sync::Notify;
use tokio::time::Instant;

use super::{ORIGIN_LOG_FLUSH_INTERVAL, ORIGIN_POLL_INTERVAL, OriginStepError, RemoteLookup};
use crate::files::{validate_collected_manifest, validate_relative_path};
use crate::log::JobLog;
use crate::policy::UPLOAD_CHUNK_BYTES;
use crate::ports::JobResultNotice;
use crate::service::JobsService;
use crate::snapshot::sha256_file;
use crate::store::JobRecord;

const DRAIN_LOG_TIMEOUT: Duration = Duration::from_secs(2);

pub(super) enum LinkWait {
    Changed,
    Closed,
}

pub(super) enum LogDrainResult {
    Eof,
    TimedOut,
    Cut,
}

impl JobsService {
    pub(super) async fn upload_part(
        &self,
        env_id: &str,
        job: &JobRecord,
        part_name: &str,
        path: &Path,
    ) -> Result<(), OriginStepError> {
        let mut offset: u64 = 0;
        loop {
            if let Ok(Some(current)) = self.store.get(&job.id).await
                && let Some(by) = current.stop_requested
            {
                let _ = self
                    .ports
                    .remote
                    .call(
                        env_id,
                        job.app,
                        JobsStop::NAME,
                        json!(JobStopParams {
                            app: Some(job.app),
                            job_id: job.id.clone(),
                            by: Some(by),
                        }),
                    )
                    .await;
                return Ok(());
            }
            let read_path = path.to_path_buf();
            let read_offset = offset;
            let bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, BackendError> {
                let mut file = File::open(&read_path).map_err(|error| {
                    BackendError::new(
                        ErrorCode::Internal,
                        format!("cannot open upload part {}: {error}", read_path.display()),
                    )
                })?;
                file.seek(SeekFrom::Start(read_offset)).map_err(|error| {
                    BackendError::new(ErrorCode::Internal, format!("seek failed: {error}"))
                })?;
                let mut buf = vec![0_u8; UPLOAD_CHUNK_BYTES];
                let n = file.read(&mut buf).map_err(|error| {
                    BackendError::new(ErrorCode::Internal, format!("read failed: {error}"))
                })?;
                buf.truncate(n);
                Ok(buf)
            })
            .await
            .map_err(|error| {
                BackendError::new(ErrorCode::Internal, format!("read task failed: {error}"))
            })??;

            if bytes.is_empty() && offset > 0 {
                break;
            }
            let n = bytes.len();
            let val = self
                .ports
                .remote
                .call(
                    env_id,
                    job.app,
                    JobsSourcePut::NAME,
                    json!(JobSourcePutParams {
                        app: Some(job.app),
                        job_id: job.id.clone(),
                        part: part_name.to_owned(),
                        offset,
                        bytes_base64: BASE64.encode(&bytes),
                    }),
                )
                .await
                .map_err(classify_transfer_error)?;
            let reply: JobSourcePutResult = serde_json::from_value(val).map_err(|error| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("cannot decode jobs.source.put: {error}"),
                )
            })?;
            offset = reply.committed_offset;
            let now = self.clock.now_ms();
            let _ = self
                .store
                .update_transfer_progress(&job.id, None, offset, now)
                .await;
            if reply.verified || n == 0 {
                break;
            }
        }
        Ok(())
    }

    pub(super) async fn mirror_active_remote(
        &self,
        local: &JobRecord,
        remote: &Job,
    ) -> Result<(), BackendError> {
        let now = self.clock.now_ms();
        let (updated, _, pruned) = self
            .store
            .mirror_origin_state(
                &local.id,
                remote.status,
                remote.commit_sha.clone(),
                None,
                None,
                None,
                Some(remote.log_bytes),
                remote.queued_at,
                remote.started_at,
                None,
                now,
            )
            .await?;
        self.remove_pruned_artifacts(&pruned);
        if updated.state.status() != local.state.status() {
            let live = self.live.lock().await;
            if let Some(entry) = live.followers.get(&local.id) {
                let event = match updated.state.status() {
                    JobStatus::Queued => JobFollowEvent::Queued {
                        position: remote.queue_position.unwrap_or(1),
                        ahead: remote.queue_position.unwrap_or(1).saturating_sub(1),
                        idle_machines: Vec::new(),
                        wait_reason: None,
                    },
                    JobStatus::Starting | JobStatus::Running => JobFollowEvent::Admitted,
                    _ => JobFollowEvent::Unknown,
                };
                if event != JobFollowEvent::Unknown {
                    let _ = entry.tx.send(event);
                }
            }
        }
        self.publish_active().await?;
        Ok(())
    }

    pub(super) async fn follow_active_remote(
        &self,
        env_id: &str,
        job: &JobRecord,
        wake: &Arc<Notify>,
        link_rx: &mut Option<tokio::sync::watch::Receiver<()>>,
    ) -> Result<(), OriginStepError> {
        let mut current = self
            .store
            .get(&job.id)
            .await?
            .unwrap_or_else(|| job.clone());
        let mut log_stream = self
            .ports
            .remote
            .subscribe(
                env_id,
                job.app,
                JobsLogTopic::NAME,
                json!(JobLogParams {
                    app: Some(job.app),
                    job_id: job.id.clone(),
                    offset: current.log_offset,
                }),
            )
            .await?;
        let mut follow_stream = self
            .ports
            .remote
            .subscribe(
                env_id,
                job.app,
                JobsFollowTopic::NAME,
                json!(JobFollowParams {
                    app: Some(job.app),
                    job_id: job.id.clone(),
                }),
            )
            .await
            .ok();

        let log_dir = self.job_log_dir(&job.id);
        let log = log_dir.and_then(|dir| JobLog::open(dir).ok());
        if let Some(log) = &log {
            let _ = log.truncate_to(current.log_bytes);
        }
        let mut poll = tokio::time::interval(ORIGIN_POLL_INTERVAL);
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        poll.tick().await;
        let mut last_flush = Instant::now() - ORIGIN_LOG_FLUSH_INTERVAL;
        let mut pending_log_flush: Option<(u64, u64)> = None;

        let result: Result<(), OriginStepError> = loop {
            tokio::select! {
                () = wake.notified() => {
                    if let Err(OriginStepError::Lost(msg)) =
                        self.forward_origin_stop_if_needed(&job.id, job.app, env_id).await
                    {
                        break Err(OriginStepError::Lost(msg));
                    }
                }
                link_state = wait_link_change_opt(link_rx) => {
                    match link_state {
                        LinkWait::Changed => break Ok(()),
                        LinkWait::Closed => break Err(OriginStepError::Shutdown),
                    }
                }
                item = log_stream.next() => match item {
                    Some(value) => {
                        let Ok(chunk) = serde_json::from_value::<JobLogChunk>(value) else {
                            continue;
                        };
                        if let Some(log) = &log {
                            if chunk.dropped_before > 0 {
                                let _ = log.record_remote_dropped(chunk.dropped_before);
                            }
                            if let Ok(bytes) = BASE64.decode(&chunk.data_base64)
                                && !bytes.is_empty()
                                && let Ok(total) = log.append(&bytes)
                            {
                                let next_remote_offset = chunk.offset + bytes.len() as u64;
                                pending_log_flush = Some((next_remote_offset, total));
                                if last_flush.elapsed() >= ORIGIN_LOG_FLUSH_INTERVAL {
                                    let now = self.clock.now_ms();
                                    let _ = self
                                        .store
                                        .update_log_progress(&job.id, next_remote_offset, total, now)
                                        .await;
                                    pending_log_flush = None;
                                    last_flush = Instant::now();
                                }
                                let live = self.live.lock().await;
                                if let Some(tx) = live.log_notifiers.get(&job.id) {
                                    let _ = tx.send(total);
                                }
                            } else if chunk.dropped_before > 0 {
                                let live = self.live.lock().await;
                                if let Some(tx) = live.log_notifiers.get(&job.id) {
                                    let _ = tx.send(chunk.offset);
                                }
                            }
                        }
                        if chunk.eof {
                            break Ok(());
                        }
                    }
                    None => break Ok(()),
                },
                item = next_opt_stream(&mut follow_stream), if follow_stream.is_some() => match item {
                    Some(value) => {
                        if let Ok(event) = serde_json::from_value::<JobFollowEvent>(value) {
                            match event {
                                JobFollowEvent::Ended { .. } => break Ok(()),
                                JobFollowEvent::Admitted => {
                                    if let Ok(RemoteLookup::Found(remote_job)) =
                                        self.fetch_remote_job(env_id, &current).await
                                    {
                                        if remote_job.status == JobStatus::Ended {
                                            break Ok(());
                                        }
                                        let _ = self.mirror_active_remote(&current, &remote_job).await;
                                        if let Ok(Some(fresh)) = self.store.get(&job.id).await {
                                            current = fresh;
                                        }
                                    }
                                }
                                JobFollowEvent::Queued { position, ahead, .. } => {
                                    let live = self.live.lock().await;
                                    if let Some(entry) = live.followers.get(&job.id) {
                                        let _ = entry.tx.send(JobFollowEvent::Queued {
                                            position,
                                            ahead,
                                            idle_machines: Vec::new(),
                                            wait_reason: None,
                                        });
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    None => {
                        follow_stream = None;
                    }
                },
                _ = poll.tick() => {
                    if let Err(OriginStepError::Lost(msg)) =
                        self.forward_origin_stop_if_needed(&job.id, job.app, env_id).await
                    {
                        break Err(OriginStepError::Lost(msg));
                    }
                    match self.fetch_remote_job(env_id, &current).await {
                        Ok(RemoteLookup::MachineRemoved) => {
                            break Err(OriginStepError::Lost(
                                "remote machine was removed before the job finished".to_owned(),
                            ));
                        }
                        Ok(RemoteLookup::NotFound) => {
                            break Err(OriginStepError::Lost(
                                "runner no longer has this job".to_owned(),
                            ));
                        }
                        Ok(RemoteLookup::Found(remote_job)) => {
                            if remote_job.status == JobStatus::Ended {
                                break Ok(());
                            }
                            let _ = self.mirror_active_remote(&current, &remote_job).await;
                            if let Ok(Some(fresh)) = self.store.get(&job.id).await {
                                current = fresh;
                            }
                        }
                        Err(_) => break Ok(()),
                    }
                }
            }
        };

        if let Some((offset, total)) = pending_log_flush {
            let now = self.clock.now_ms();
            let _ = self
                .store
                .update_log_progress(&job.id, offset, total, now)
                .await;
        }
        result
    }

    pub(super) async fn drain_remote_log_once(
        &self,
        env_id: &str,
        job: &JobRecord,
    ) -> Result<LogDrainResult, BackendError> {
        let current = self
            .store
            .get(&job.id)
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| job.clone());
        let mut stream = self
            .ports
            .remote
            .subscribe(
                env_id,
                job.app,
                JobsLogTopic::NAME,
                json!(JobLogParams {
                    app: Some(job.app),
                    job_id: job.id.clone(),
                    offset: current.log_offset,
                }),
            )
            .await?;
        let log_dir = self.job_log_dir(&job.id);
        let log = log_dir.and_then(|dir| JobLog::open(dir).ok());
        if let Some(log) = &log {
            let _ = log.truncate_to(current.log_bytes);
        }
        let mut latest: Option<(u64, u64)> = None;
        let outcome = loop {
            let next = tokio::time::timeout(DRAIN_LOG_TIMEOUT, stream.next()).await;
            let item = match next {
                Ok(Some(item)) => item,
                Ok(None) => break LogDrainResult::Cut,
                Err(_) => break LogDrainResult::TimedOut,
            };
            let Ok(chunk) = serde_json::from_value::<JobLogChunk>(item) else {
                continue;
            };
            if let Some(log) = &log {
                if chunk.dropped_before > 0 {
                    let _ = log.record_remote_dropped(chunk.dropped_before);
                }
                if let Ok(bytes) = BASE64.decode(&chunk.data_base64)
                    && !bytes.is_empty()
                    && let Ok(total) = log.append(&bytes)
                {
                    let next_offset = chunk.offset + bytes.len() as u64;
                    latest = Some((next_offset, total));
                    let live = self.live.lock().await;
                    if let Some(tx) = live.log_notifiers.get(&job.id) {
                        let _ = tx.send(total);
                    }
                }
            }
            if chunk.eof {
                break LogDrainResult::Eof;
            }
        };
        if let Some((offset, total)) = latest {
            let now = self.clock.now_ms();
            let _ = self
                .store
                .update_log_progress(&job.id, offset, total, now)
                .await;
        }
        Ok(outcome)
    }

    pub(super) async fn finish_origin_ended(
        &self,
        job: &JobRecord,
        env_id: &str,
        outcome: JobOutcome,
        mut files: Vec<minicode_protocol::jobs::JobFileEntry>,
        skip_remote_calls: bool,
    ) -> Result<(), BackendError> {
        if !skip_remote_calls && files.is_empty() {
            match self
                .ports
                .remote
                .call(
                    env_id,
                    job.app,
                    JobsFilesList::NAME,
                    json!(JobFilesListParams {
                        app: Some(job.app),
                        job_id: job.id.clone(),
                    }),
                )
                .await
            {
                Ok(val) => {
                    if let Ok(listed) = serde_json::from_value::<JobFilesListResult>(val) {
                        files = listed.files;
                    }
                }
                Err(error) if is_link_failure(&error) => return Err(error),
                Err(_) => {}
            }
        }
        let keep_remote = job.command.as_ref().is_some_and(|spec| spec.keep_remote);
        let (arrived_files, file_warnings) =
            if !skip_remote_calls && !keep_remote && !files.is_empty() {
                self.download_collected_files(env_id, job, &files).await?
            } else {
                (files, Vec::new())
            };
        if !file_warnings.is_empty() {
            self.write_file_warnings(&job.id, &file_warnings).await;
        }

        let now = self.clock.now_ms();
        let (updated, _, pruned) = self
            .store
            .mirror_origin_state(
                &job.id,
                JobStatus::Ended,
                job.commit_sha.clone(),
                Some(outcome.clone()),
                Some(arrived_files),
                (!file_warnings.is_empty()).then_some(file_warnings),
                None,
                None,
                None,
                Some(now),
                now,
            )
            .await?;
        self.remove_pruned_artifacts(&pruned);

        {
            let mut live = self.live.lock().await;
            if let Some(entry) = live.followers.get(&job.id) {
                let _ = entry.tx.send(JobFollowEvent::Ended {
                    outcome: outcome.clone(),
                });
                if entry.subscribers == 0 {
                    live.followers.remove(&job.id);
                }
            }
            if let Some(tx) = live.log_notifiers.remove(&job.id) {
                let _ = tx.send(u64::MAX);
            }
        }
        self.publish_active().await?;

        self.finalize_origin_post_end(&updated, env_id, outcome, skip_remote_calls)
            .await?;
        Ok(())
    }

    pub(crate) fn read_file_warnings(&self, job_id: &str) -> Vec<String> {
        let Some(log_dir) = self.job_log_dir(job_id) else {
            return Vec::new();
        };
        let path = log_dir.join("missing-files.json");
        fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
            .map(|list| crate::policy::cap_file_warnings(&list))
            .unwrap_or_default()
    }

    pub(crate) fn file_warnings_for(&self, job: &JobRecord) -> Vec<String> {
        if !job.file_warnings.is_empty() {
            return crate::policy::cap_file_warnings(&job.file_warnings);
        }
        self.read_file_warnings(&job.id)
    }

    async fn write_file_warnings(&self, job_id: &str, warnings: &[String]) {
        let Some(log_dir) = self.job_log_dir(job_id) else {
            return;
        };
        let encoded = match serde_json::to_string(warnings) {
            Ok(encoded) => encoded,
            Err(_) => return,
        };
        let _ = tokio::task::spawn_blocking(move || {
            let _ = fs::create_dir_all(&log_dir);
            let _ = fs::write(log_dir.join("missing-files.json"), encoded);
        })
        .await;
    }

    async fn download_collected_files(
        &self,
        env_id: &str,
        job: &JobRecord,
        files: &[minicode_protocol::jobs::JobFileEntry],
    ) -> Result<(Vec<minicode_protocol::jobs::JobFileEntry>, Vec<String>), BackendError> {
        let mut warnings = Vec::new();
        let mut overflow = 0_usize;
        if let Err(error) = validate_collected_manifest(files) {
            push_file_warning(
                &mut warnings,
                &mut overflow,
                format!("collected files refused: {}", error.message),
            );
            for entry in files {
                push_file_warning(
                    &mut warnings,
                    &mut overflow,
                    format!("{}: skipped ({})", entry.path, error.message),
                );
            }
            return Ok((Vec::new(), finish_file_warnings(warnings, overflow)));
        }
        let Some(rt) = &self.runtime else {
            return Ok((files.to_vec(), Vec::new()));
        };
        let files_dir = rt.workspaces.files_dir(&job.id);
        let tmp_dir = rt.workspaces.tmp_dir(&job.id);
        let f_dir = files_dir.clone();
        let t_dir = tmp_dir.clone();
        let setup = tokio::task::spawn_blocking(move || -> Result<(), BackendError> {
            fs::create_dir_all(&f_dir).map_err(|error| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("cannot create files directory: {error}"),
                )
            })?;
            fs::create_dir_all(&t_dir).map_err(|error| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("cannot create tmp directory: {error}"),
                )
            })
        })
        .await
        .map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("dir setup task failed: {error}"),
            )
        });
        if let Err(error) | Ok(Err(error)) = setup {
            for entry in files {
                push_file_warning(
                    &mut warnings,
                    &mut overflow,
                    format!("{}: {}", entry.path, error.message),
                );
            }
            return Ok((Vec::new(), finish_file_warnings(warnings, overflow)));
        }

        let mut downloaded_total: u64 = 0;
        let mut arrived = Vec::new();
        for (idx, entry) in files.iter().enumerate() {
            match self
                .download_one_collected_file(
                    env_id,
                    job,
                    entry,
                    idx,
                    &files_dir,
                    &tmp_dir,
                    &mut downloaded_total,
                )
                .await
            {
                Ok(()) => arrived.push(entry.clone()),
                Err(DownloadFileError::Link(error)) => return Err(error),
                Err(DownloadFileError::LocalDisk(message)) => {
                    push_file_warning(
                        &mut warnings,
                        &mut overflow,
                        format!("{}: {message}", entry.path),
                    );
                    for remaining in &files[idx + 1..] {
                        push_file_warning(
                            &mut warnings,
                            &mut overflow,
                            format!("{}: skipped ({message})", remaining.path),
                        );
                    }
                    break;
                }
                Err(DownloadFileError::File(message)) => {
                    push_file_warning(
                        &mut warnings,
                        &mut overflow,
                        format!("{}: {message}", entry.path),
                    );
                }
            }
        }
        let _ = tokio::task::spawn_blocking(move || fs::remove_dir_all(tmp_dir)).await;
        Ok((arrived, finish_file_warnings(warnings, overflow)))
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "per-file download tracks destination directories and shared byte cap"
    )]
    async fn download_one_collected_file(
        &self,
        env_id: &str,
        job: &JobRecord,
        entry: &minicode_protocol::jobs::JobFileEntry,
        idx: usize,
        files_dir: &Path,
        tmp_dir: &Path,
        downloaded_total: &mut u64,
    ) -> Result<(), DownloadFileError> {
        let rel = validate_relative_path(&entry.path)
            .map_err(|error| DownloadFileError::File(error.message))?;
        let target = files_dir.join(&rel);
        let target_check = target.clone();
        let expected_hash = entry.sha256.clone();
        let already_present = tokio::task::spawn_blocking(move || {
            target_check.is_file()
                && sha256_file(&target_check).ok().as_deref() == Some(expected_hash.as_str())
        })
        .await
        .unwrap_or(false);
        if already_present {
            *downloaded_total = downloaded_total.saturating_add(entry.size);
            return Ok(());
        }
        let tmp = tmp_dir.join(format!("file-{idx}.part"));
        let mut offset = 0_u64;
        loop {
            let val = self
                .ports
                .remote
                .call(
                    env_id,
                    job.app,
                    JobsFilesGet::NAME,
                    json!(JobFilesGetParams {
                        app: Some(job.app),
                        job_id: job.id.clone(),
                        path: entry.path.clone(),
                        offset,
                        max_bytes: None,
                    }),
                )
                .await
                .map_err(|error| {
                    if is_link_failure(&error) {
                        DownloadFileError::Link(error)
                    } else {
                        DownloadFileError::File(error.message)
                    }
                })?;
            let chunk: JobFilesGetResult = serde_json::from_value(val).map_err(|error| {
                DownloadFileError::File(format!("cannot decode jobs.files.get: {error}"))
            })?;
            let bytes = BASE64.decode(&chunk.bytes_base64).map_err(|error| {
                DownloadFileError::File(format!("invalid base64 in jobs.files.get: {error}"))
            })?;
            let bytes_len = bytes.len() as u64;
            *downloaded_total = downloaded_total.saturating_add(bytes_len);
            if *downloaded_total > crate::policy::JOB_FILES_BYTES {
                let rm_tmp = tmp.clone();
                let _ = tokio::task::spawn_blocking(move || fs::remove_file(rm_tmp)).await;
                return Err(DownloadFileError::File(format!(
                    "collected files exceed size limit: job_files_bytes={}, asked for {}",
                    crate::policy::JOB_FILES_BYTES,
                    *downloaded_total
                )));
            }
            if !bytes.is_empty() {
                let write_tmp = tmp.clone();
                let write_off = offset;
                tokio::task::spawn_blocking(move || -> Result<(), String> {
                    let mut file = OpenOptions::new()
                        .create(true)
                        .write(true)
                        .truncate(write_off == 0)
                        .open(&write_tmp)
                        .map_err(|error| format!("cannot create temp file: {error}"))?;
                    file.seek(SeekFrom::Start(write_off))
                        .map_err(|error| format!("seek failed: {error}"))?;
                    file.write_all(&bytes)
                        .map_err(|error| format!("cannot write collected file: {error}"))
                })
                .await
                .map_err(|error| {
                    DownloadFileError::LocalDisk(format!("write task failed: {error}"))
                })?
                .map_err(DownloadFileError::LocalDisk)?;
                offset += bytes_len;
            } else if offset == 0 {
                let touch_tmp = tmp.clone();
                tokio::task::spawn_blocking(move || {
                    fs::write(&touch_tmp, [])
                        .map_err(|error| format!("cannot create empty collected file: {error}"))
                })
                .await
                .map_err(|error| {
                    DownloadFileError::LocalDisk(format!("write task failed: {error}"))
                })?
                .map_err(DownloadFileError::LocalDisk)?;
            }
            if chunk.eof || bytes_len == 0 {
                break;
            }
        }
        let verify_tmp = tmp.clone();
        let move_target = target.clone();
        let expected = entry.sha256.clone();
        let entry_path = entry.path.clone();
        tokio::task::spawn_blocking(move || -> Result<(), DownloadFileError> {
            let actual = sha256_file(&verify_tmp)
                .map_err(|error| DownloadFileError::LocalDisk(error.message))?;
            if actual != expected {
                let _ = fs::remove_file(&verify_tmp);
                return Err(DownloadFileError::File(format!(
                    "digest mismatch: expected {expected}, got {actual} for {entry_path}"
                )));
            }
            if let Some(parent) = move_target.parent() {
                fs::create_dir_all(parent).map_err(|error| {
                    DownloadFileError::LocalDisk(format!("cannot create parent dir: {error}"))
                })?;
            }
            fs::rename(&verify_tmp, &move_target)
                .map_err(|error| DownloadFileError::LocalDisk(format!("rename failed: {error}")))
        })
        .await
        .map_err(|error| DownloadFileError::LocalDisk(format!("verify task failed: {error}")))??;
        Ok(())
    }

    pub(super) async fn finalize_origin_post_end(
        &self,
        job: &JobRecord,
        env_id: &str,
        outcome: JobOutcome,
        skip_remote_ack: bool,
    ) -> Result<(), BackendError> {
        let now = self.clock.now_ms();
        if !job.delivered {
            pause_if_armed("jobs.origin.before_deliver").await;
            if let Some(session_id) = &job.session_id {
                let duration_ms = match (job.state.started_at(), job.state.ended_at()) {
                    (Some(s), Some(e)) => Some(e.saturating_sub(s)),
                    _ => None,
                };
                let machine = job
                    .machine_name
                    .as_deref()
                    .or(job.machine_id.as_deref())
                    .unwrap_or("remote");
                let missing_files = self.file_warnings_for(job);
                self.ports
                    .delivery
                    .job_ended(JobResultNotice {
                        app: job.app,
                        session_id,
                        job_id: &job.id,
                        title: &job.title,
                        machine,
                        outcome: &outcome,
                        commit: job.commit_sha.as_deref(),
                        duration_ms,
                        missing_files: &missing_files,
                    })
                    .await?;
            }
            let pruned = self.store.mark_delivered(&job.id, now).await?;
            self.remove_pruned_artifacts(&pruned);
        }
        if !job.acknowledged {
            pause_if_armed("jobs.origin.before_ack").await;
            if !skip_remote_ack {
                if testing::fault("jobs.origin.fail_ack_once") {
                    static FAILED_ONCE: AtomicBool = AtomicBool::new(false);
                    if !FAILED_ONCE.swap(true, Ordering::SeqCst) {
                        return Err(BackendError::new(
                            ErrorCode::Unavailable,
                            "simulated one-shot ack refusal",
                        ));
                    }
                }
                match self
                    .ports
                    .remote
                    .call(
                        env_id,
                        job.app,
                        JobsAck::NAME,
                        json!(JobAckParams {
                            app: Some(job.app),
                            job_id: job.id.clone(),
                        }),
                    )
                    .await
                {
                    Ok(_) => {}
                    Err(error) if error.code == ErrorCode::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
            let pruned = self.store.mark_acknowledged(&job.id, now).await?;
            self.remove_pruned_artifacts(&pruned);
        }
        self.cleanup_origin_staging(&job.id);
        Ok(())
    }
}

enum DownloadFileError {
    Link(BackendError),
    LocalDisk(String),
    File(String),
}

fn push_file_warning(warnings: &mut Vec<String>, overflow: &mut usize, message: String) {
    if warnings.len() < crate::policy::MAX_REPORTED_FILE_WARNINGS {
        warnings.push(message);
    } else {
        *overflow += 1;
    }
}

fn finish_file_warnings(mut warnings: Vec<String>, overflow: usize) -> Vec<String> {
    if overflow > 0 {
        warnings.push(format!("and {overflow} more"));
    }
    warnings
}

fn is_link_failure(error: &BackendError) -> bool {
    matches!(error.code, ErrorCode::Unavailable | ErrorCode::Timeout)
        || error.reason.as_deref() == Some("environment_offline")
}

pub(super) fn classify_transfer_error(error: BackendError) -> OriginStepError {
    let fatal = matches!(
        error.code,
        ErrorCode::Forbidden | ErrorCode::BadRequest | ErrorCode::LimitExceeded
    ) || error.reason.as_deref() == Some("runner_disk_low")
        || (error.code == ErrorCode::Conflict
            && !matches!(error.reason.as_deref(), Some("upload_offset_gap")));
    if fatal {
        OriginStepError::FatalTransfer(error)
    } else {
        OriginStepError::Transient(error)
    }
}

pub(super) async fn pause_if_armed(point: &'static str) {
    if testing::pause_armed(point) {
        let _ = tokio::task::spawn_blocking(move || testing::pause(point)).await;
    }
}

pub(super) async fn wait_for_wake_or_link(
    wake: &Arc<Notify>,
    link_rx: &mut Option<tokio::sync::watch::Receiver<()>>,
    delay: Duration,
) -> bool {
    tokio::select! {
        () = wake.notified() => true,
        state = wait_link_change_opt(link_rx) => matches!(state, LinkWait::Changed),
        _ = tokio::time::sleep(delay) => true,
    }
}

pub(super) async fn wait_link_change_opt(
    link_rx: &mut Option<tokio::sync::watch::Receiver<()>>,
) -> LinkWait {
    match link_rx {
        Some(rx) => {
            if rx.changed().await.is_ok() {
                LinkWait::Changed
            } else {
                LinkWait::Closed
            }
        }
        None => std::future::pending::<LinkWait>().await,
    }
}

async fn next_opt_stream(
    stream: &mut Option<crate::ports::RemoteTopicStream>,
) -> Option<serde_json::Value> {
    match stream {
        Some(s) => s.next().await,
        None => std::future::pending().await,
    }
}
