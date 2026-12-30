use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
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
    Job, JobAckParams, JobFilesListParams, JobFilesListResult, JobFollowEvent, JobFollowParams,
    JobLogChunk, JobLogParams, JobOutcome, JobRole, JobSourcePutParams, JobSourcePutResult,
    JobStatus, JobStopParams, JobsAck, JobsFilesList, JobsFollowTopic, JobsLogTopic, JobsSourcePut,
    JobsStop,
};
use minicode_protocol::{Method, Topic};
use serde_json::json;
use tokio::sync::Notify;
use tokio::time::Instant;

use super::{ORIGIN_LOG_FLUSH_INTERVAL, ORIGIN_POLL_INTERVAL, OriginStepError, RemoteLookup};
use crate::log::JobLog;
use crate::policy::UPLOAD_CHUNK_BYTES;
use crate::ports::JobResultNotice;
use crate::service::JobsService;
use crate::store::{JobRecord, JobState};

fn drain_log_timeout() -> Duration {
    #[cfg(test)]
    {
        Duration::from_millis(50)
    }
    #[cfg(not(test))]
    {
        Duration::from_secs(2)
    }
}

pub(super) const LOG_STILL_ARRIVING_WARNING: &str =
    "remote log still arriving; check job log again shortly";

pub(crate) fn is_log_complete(job: &JobRecord) -> bool {
    matches!(job.state, JobState::Ended { .. }) && (job.role != JobRole::Origin || job.acknowledged)
}

pub(super) enum LinkWait {
    Changed,
    Closed,
}

pub(super) enum LogDrainResult {
    Eof,
    TimedOut,
    Cut,
    Gone(String),
}

impl JobsService {
    pub(super) async fn upload_part(
        &self,
        env_id: &str,
        job: &JobRecord,
        part_name: &str,
        path: &Path,
        expected_bytes: u64,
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
                    BackendError::new(
                        ErrorCode::Internal,
                        format!("seek failed for {}: {error}", read_path.display()),
                    )
                })?;
                let mut buf = vec![0_u8; UPLOAD_CHUNK_BYTES];
                let n = file.read(&mut buf).map_err(|error| {
                    BackendError::new(
                        ErrorCode::Internal,
                        format!("read failed for {}: {error}", read_path.display()),
                    )
                })?;
                buf.truncate(n);
                Ok(buf)
            })
            .await
            .map_err(|error| {
                OriginStepError::FatalTransfer(BackendError::new(
                    ErrorCode::Internal,
                    format!("read task failed: {error}"),
                ))
            })?
            .map_err(OriginStepError::FatalTransfer)?;

            if bytes.is_empty() && offset < expected_bytes {
                return Err(OriginStepError::FatalTransfer(
                    BackendError::new(
                        ErrorCode::Internal,
                        format!(
                            "staged upload part {part_name} ended early: read {offset} of {expected_bytes} bytes"
                        ),
                    )
                    .with_reason("upload_truncated"),
                ));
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
            if reply.verified {
                break;
            }
            if n == 0 {
                return Err(OriginStepError::FatalTransfer(
                    BackendError::new(
                        ErrorCode::Internal,
                        format!(
                            "staged upload part {part_name} was not verified at EOF: read {offset} of {expected_bytes} bytes"
                        ),
                    )
                    .with_reason("upload_unverified"),
                ));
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
                None,
                remote.queued_at,
                remote.started_at,
                None,
                false,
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
        let mut expected_remote_offset = current.log_offset;
        static ORIGIN_LOG_FAULT_FIRED: std::sync::atomic::AtomicBool =
            std::sync::atomic::AtomicBool::new(false);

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
                        let chunk = serde_json::from_value::<JobLogChunk>(value).map_err(|error| {
                            OriginStepError::Transient(BackendError::new(
                                ErrorCode::Internal,
                                format!("cannot decode remote jobs.log chunk: {error}"),
                            ))
                        })?;
                        if let Some(log) = &log {
                            if chunk.dropped_before > 0 {
                                if let Err(error) = log.record_remote_dropped(chunk.dropped_before) {
                                    break Err(OriginStepError::Transient(io_failed(error)));
                                }
                                if chunk.offset > expected_remote_offset {
                                    expected_remote_offset = chunk.offset;
                                }
                            } else if chunk.offset > expected_remote_offset {
                                break Err(OriginStepError::Transient(BackendError::new(
                                    ErrorCode::Unavailable,
                                    format!(
                                        "remote log gap at offset {}, expected {expected_remote_offset}",
                                        chunk.offset
                                    ),
                                )));
                            }
                            let bytes = match BASE64.decode(&chunk.data_base64) {
                                Ok(bytes) => bytes,
                                Err(error) => {
                                    break Err(OriginStepError::Transient(BackendError::new(
                                        ErrorCode::Internal,
                                        format!("invalid base64 in remote jobs.log chunk: {error}"),
                                    )));
                                }
                            };
                            let skip = expected_remote_offset
                                .saturating_sub(chunk.offset)
                                .min(bytes.len() as u64) as usize;
                            let fresh_bytes = &bytes[skip..];
                            if !fresh_bytes.is_empty() {
                                let append_res = if testing::fault("jobs.origin.fail_log_append_once")
                                    && !ORIGIN_LOG_FAULT_FIRED.swap(true, Ordering::SeqCst)
                                {
                                    Err(std::io::Error::other("injected origin log append failure"))
                                } else {
                                    log.append(fresh_bytes)
                                };
                                let total = match append_res {
                                    Ok(total) => total,
                                    Err(error) => {
                                        break Err(OriginStepError::Transient(io_failed(error)));
                                    }
                                };
                                expected_remote_offset = expected_remote_offset
                                    .saturating_add(fresh_bytes.len() as u64);
                                pending_log_flush = Some((expected_remote_offset, total));
                                if last_flush.elapsed() >= ORIGIN_LOG_FLUSH_INTERVAL {
                                    let now = self.clock.now_ms();
                                    let _ = self
                                        .store
                                        .update_log_progress(
                                            &job.id,
                                            expected_remote_offset,
                                            total,
                                            now,
                                        )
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
                                    let _ = tx.send(expected_remote_offset);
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
                        let event = serde_json::from_value::<JobFollowEvent>(value).map_err(|error| {
                            OriginStepError::Transient(BackendError::new(
                                ErrorCode::Internal,
                                format!("cannot decode remote jobs.follow event: {error}"),
                            ))
                        })?;
                        match event {
                            JobFollowEvent::Ended { .. } => break Ok(()),
                            JobFollowEvent::Admitted => {
                                if let Ok(RemoteLookup::Found(remote_job, _)) =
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
                        Ok(RemoteLookup::Found(remote_job, _)) => {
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
            .await?
            .unwrap_or_else(|| job.clone());
        let mut stream = match self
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
            .await
        {
            Ok(stream) => stream,
            Err(error)
                if error.code == ErrorCode::NotFound
                    || error.reason.as_deref() == Some("unknown_environment") =>
            {
                return Ok(LogDrainResult::Gone(error.message));
            }
            Err(error) => return Err(error),
        };
        let log = match self.job_log_dir(&job.id) {
            Some(dir) => {
                let opened = JobLog::open(dir).map_err(io_failed)?;
                opened.truncate_to(current.log_bytes).map_err(io_failed)?;
                Some(opened)
            }
            None => None,
        };
        let mut latest: Option<(u64, u64)> = None;
        let mut expected_remote_offset = current.log_offset;
        let outcome = loop {
            let next = tokio::time::timeout(drain_log_timeout(), stream.next()).await;
            let item = match next {
                Ok(Some(item)) => item,
                Ok(None) => break LogDrainResult::Cut,
                Err(_) => break LogDrainResult::TimedOut,
            };
            let chunk = serde_json::from_value::<JobLogChunk>(item).map_err(|error| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("cannot decode remote jobs.log chunk: {error}"),
                )
            })?;
            if let Some(log) = &log {
                if chunk.dropped_before > 0 {
                    log.record_remote_dropped(chunk.dropped_before)
                        .map_err(io_failed)?;
                    if chunk.offset > expected_remote_offset {
                        expected_remote_offset = chunk.offset;
                    }
                } else if chunk.offset > expected_remote_offset {
                    break LogDrainResult::Cut;
                }
                let bytes = BASE64.decode(&chunk.data_base64).map_err(|error| {
                    BackendError::new(
                        ErrorCode::Internal,
                        format!("invalid base64 in remote jobs.log chunk: {error}"),
                    )
                })?;
                let skip = expected_remote_offset
                    .saturating_sub(chunk.offset)
                    .min(bytes.len() as u64) as usize;
                let fresh_bytes = &bytes[skip..];
                if !fresh_bytes.is_empty() {
                    let total = log.append(fresh_bytes).map_err(io_failed)?;
                    expected_remote_offset =
                        expected_remote_offset.saturating_add(fresh_bytes.len() as u64);
                    latest = Some((expected_remote_offset, total));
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
            self.store
                .update_log_progress(&job.id, offset, total, now)
                .await?;
        }
        Ok(outcome)
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "ending an origin job carries files, runner warnings, and log completion state"
    )]
    pub(super) async fn finish_origin_ended(
        &self,
        job: &JobRecord,
        env_id: &str,
        outcome: JobOutcome,
        mut files: Vec<minicode_protocol::jobs::JobFileEntry>,
        extra_warnings: Vec<String>,
        skip_remote_calls: bool,
        log_complete: bool,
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
                    let listed: JobFilesListResult =
                        serde_json::from_value(val).map_err(|error| {
                            BackendError::new(
                                ErrorCode::Internal,
                                format!("cannot decode jobs.files.list: {error}"),
                            )
                        })?;
                    files = listed.files;
                }
                Err(error) if is_link_failure(&error) => return Err(error),
                Err(_) => {}
            }
        }
        let keep_remote = job.command.as_ref().is_some_and(|spec| spec.keep_remote);
        let (arrived_files, download_warnings) =
            if !skip_remote_calls && !keep_remote && !files.is_empty() {
                self.download_collected_files(env_id, job, &files).await?
            } else {
                (files, Vec::new())
            };
        let mut combined_warnings = extra_warnings;
        combined_warnings.extend(download_warnings);
        let file_warnings = crate::policy::cap_file_warnings(&combined_warnings);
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
                skip_remote_calls,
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
            if skip_remote_calls && let Some(tx) = live.log_notifiers.remove(&job.id) {
                let _ = tx.send(u64::MAX);
            }
        }
        self.publish_active().await?;

        self.finalize_origin_post_end(&updated, env_id, outcome, skip_remote_calls, log_complete)
            .await?;
        Ok(())
    }

    pub(super) async fn finalize_origin_post_end(
        &self,
        job: &JobRecord,
        env_id: &str,
        outcome: JobOutcome,
        skip_remote_ack: bool,
        log_already_complete: bool,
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
                let ssh_command = self.failed_job_ssh(job, &outcome);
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
                        ssh_command: ssh_command.as_deref(),
                    })
                    .await?;
            }
            let pruned = self.store.mark_delivered(&job.id, now).await?;
            self.remove_pruned_artifacts(&pruned);
        }
        if !job.acknowledged {
            if !skip_remote_ack && !log_already_complete {
                match self.drain_remote_log_once(env_id, job).await? {
                    LogDrainResult::Eof => {
                        let mut warnings = self.file_warnings_for(job);
                        let before = warnings.len();
                        warnings.retain(|w| w != LOG_STILL_ARRIVING_WARNING);
                        if warnings.len() != before {
                            let _ = self
                                .store
                                .update_file_warnings(&job.id, warnings.clone(), now)
                                .await;
                            self.write_file_warnings(&job.id, &warnings).await;
                        }
                    }
                    LogDrainResult::Gone(why) => {
                        let mut warnings = self.file_warnings_for(job);
                        warnings.retain(|w| w != LOG_STILL_ARRIVING_WARNING);
                        warnings.push(format!("remote log incomplete: {why}"));
                        let capped = crate::policy::cap_file_warnings(&warnings);
                        let _ = self
                            .store
                            .update_file_warnings(&job.id, capped.clone(), now)
                            .await;
                        self.write_file_warnings(&job.id, &capped).await;
                    }
                    LogDrainResult::TimedOut | LogDrainResult::Cut => {
                        return Err(BackendError::new(
                            ErrorCode::Unavailable,
                            "remote log has not reached EOF yet",
                        ));
                    }
                }
            }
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
                    Err(error)
                        if error.code == ErrorCode::NotFound
                            || error.reason.as_deref() == Some("unknown_environment") => {}
                    Err(error) => return Err(error),
                }
            }
            let pruned = self.store.mark_acknowledged(&job.id, now).await?;
            self.remove_pruned_artifacts(&pruned);
            let mut live = self.live.lock().await;
            if let Some(tx) = live.log_notifiers.remove(&job.id) {
                let _ = tx.send(u64::MAX);
            }
        }
        self.cleanup_origin_staging(&job.id);
        Ok(())
    }
}

pub(super) fn is_link_failure(error: &BackendError) -> bool {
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

fn io_failed(error: std::io::Error) -> BackendError {
    BackendError::new(ErrorCode::Internal, format!("job log I/O error: {error}"))
}
