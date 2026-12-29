use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures::StreamExt;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::jobs::{
    Job, JobAckParams, JobFilesGetParams, JobFilesGetResult, JobFilesListParams,
    JobFilesListResult, JobFollowEvent, JobFollowParams, JobLogChunk, JobLogParams, JobOutcome,
    JobStatus, JobsAck, JobsFilesGet, JobsFilesList, JobsFollowTopic, JobsLogTopic,
};
use minicode_protocol::{Method, Topic};
use serde_json::json;
use tokio::sync::Notify;
use tokio::time::Instant;

use super::{
    ORIGIN_LOG_FLUSH_INTERVAL, ORIGIN_POLL_INTERVAL, OriginStepError, RemoteLookup, pause_if_armed,
};
use crate::files::{validate_collected_manifest, validate_relative_path};
use crate::log::JobLog;
use crate::ports::JobResultNotice;
use crate::service::JobsService;
use crate::snapshot::sha256_file;
use crate::store::JobRecord;

impl JobsService {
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
        let mut poll = tokio::time::interval(ORIGIN_POLL_INTERVAL);
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        poll.tick().await;
        let mut last_flush = Instant::now() - ORIGIN_LOG_FLUSH_INTERVAL;
        let mut pending_log_flush: Option<(u64, u64)> = None;

        let result: Result<(), OriginStepError> = loop {
            tokio::select! {
                () = wake.notified() => {
                    let _ = self.forward_origin_stop_if_needed(&job.id, job.app, env_id).await;
                }
                changed = wait_link_change_opt(link_rx) => {
                    if changed {
                        break Ok(());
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
                    let _ = self.forward_origin_stop_if_needed(&job.id, job.app, env_id).await;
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

    pub(super) async fn drain_remote_log_once(&self, env_id: &str, job: &JobRecord) {
        let current = self
            .store
            .get(&job.id)
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| job.clone());
        let Ok(mut stream) = self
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
        else {
            return;
        };
        let log_dir = self.job_log_dir(&job.id);
        let log = log_dir.and_then(|dir| JobLog::open(dir).ok());
        let mut latest: Option<(u64, u64)> = None;
        while let Some(item) = stream.next().await {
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
                break;
            }
        }
        if let Some((offset, total)) = latest {
            let now = self.clock.now_ms();
            let _ = self
                .store
                .update_log_progress(&job.id, offset, total, now)
                .await;
        }
    }

    pub(super) async fn finish_origin_ended(
        &self,
        job: &JobRecord,
        env_id: &str,
        outcome: JobOutcome,
        mut files: Vec<minicode_protocol::jobs::JobFileEntry>,
        skip_remote_calls: bool,
    ) -> Result<(), BackendError> {
        if !skip_remote_calls
            && files.is_empty()
            && let Ok(val) = self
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
            && let Ok(listed) = serde_json::from_value::<JobFilesListResult>(val)
        {
            files = listed.files;
        }
        if !skip_remote_calls && !files.is_empty() {
            self.download_collected_files(env_id, job, &files).await?;
        }

        let now = self.clock.now_ms();
        let (updated, _, pruned) = self
            .store
            .mirror_origin_state(
                &job.id,
                JobStatus::Ended,
                job.commit_sha.clone(),
                Some(outcome.clone()),
                Some(files),
                None,
                None,
                None,
                Some(now),
                now,
            )
            .await?;
        self.remove_pruned_artifacts(&pruned);
        self.finalize_origin_post_end(&updated, env_id, outcome.clone(), skip_remote_calls)
            .await?;

        {
            let mut live = self.live.lock().await;
            if let Some(entry) = live.followers.get(&job.id) {
                let _ = entry.tx.send(JobFollowEvent::Ended { outcome });
                if entry.subscribers == 0 {
                    live.followers.remove(&job.id);
                }
            }
            if let Some(tx) = live.log_notifiers.remove(&job.id) {
                let _ = tx.send(u64::MAX);
            }
        }
        self.publish_active().await?;
        Ok(())
    }

    async fn download_collected_files(
        &self,
        env_id: &str,
        job: &JobRecord,
        files: &[minicode_protocol::jobs::JobFileEntry],
    ) -> Result<(), BackendError> {
        validate_collected_manifest(files)?;
        let Some(rt) = &self.runtime else {
            return Ok(());
        };
        let files_dir = rt.workspaces.files_dir(&job.id);
        let tmp_dir = rt.workspaces.tmp_dir(&job.id);
        let f_dir = files_dir.clone();
        let t_dir = tmp_dir.clone();
        tokio::task::spawn_blocking(move || -> Result<(), BackendError> {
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
        })??;

        let mut downloaded_total: u64 = 0;
        for (idx, entry) in files.iter().enumerate() {
            let rel = validate_relative_path(&entry.path)?;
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
                downloaded_total = downloaded_total.saturating_add(entry.size);
                continue;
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
                    .await?;
                let chunk: JobFilesGetResult = serde_json::from_value(val).map_err(|error| {
                    BackendError::new(
                        ErrorCode::Internal,
                        format!("cannot decode jobs.files.get: {error}"),
                    )
                })?;
                let bytes = BASE64.decode(&chunk.bytes_base64).map_err(|error| {
                    BackendError::new(
                        ErrorCode::Internal,
                        format!("invalid base64 in jobs.files.get: {error}"),
                    )
                })?;
                let bytes_len = bytes.len() as u64;
                downloaded_total = downloaded_total.saturating_add(bytes_len);
                if downloaded_total > crate::policy::JOB_FILES_BYTES {
                    let rm_tmp = tmp.clone();
                    let _ = tokio::task::spawn_blocking(move || fs::remove_file(rm_tmp)).await;
                    return Err(BackendError::limit(
                        minicode_kernel::LimitExceeded {
                            name: "job_files_bytes",
                            limit: crate::policy::JOB_FILES_BYTES,
                            actual: downloaded_total,
                        },
                        "collected files exceed size limit:",
                    ));
                }
                if !bytes.is_empty() {
                    let write_tmp = tmp.clone();
                    let write_off = offset;
                    tokio::task::spawn_blocking(move || -> Result<(), BackendError> {
                        let mut file = OpenOptions::new()
                            .create(true)
                            .write(true)
                            .truncate(write_off == 0)
                            .open(&write_tmp)
                            .map_err(|error| {
                                BackendError::new(
                                    ErrorCode::Internal,
                                    format!("cannot create temp file: {error}"),
                                )
                            })?;
                        file.seek(SeekFrom::Start(write_off)).map_err(|error| {
                            BackendError::new(ErrorCode::Internal, format!("seek failed: {error}"))
                        })?;
                        file.write_all(&bytes).map_err(|error| {
                            BackendError::new(
                                ErrorCode::Internal,
                                format!("cannot write collected file: {error}"),
                            )
                        })
                    })
                    .await
                    .map_err(|error| {
                        BackendError::new(
                            ErrorCode::Internal,
                            format!("write task failed: {error}"),
                        )
                    })??;
                    offset += bytes_len;
                } else if offset == 0 {
                    let touch_tmp = tmp.clone();
                    tokio::task::spawn_blocking(move || {
                        fs::write(&touch_tmp, []).map_err(|error| {
                            BackendError::new(
                                ErrorCode::Internal,
                                format!("cannot create empty collected file: {error}"),
                            )
                        })
                    })
                    .await
                    .map_err(|error| {
                        BackendError::new(
                            ErrorCode::Internal,
                            format!("write task failed: {error}"),
                        )
                    })??;
                }
                if chunk.eof || bytes_len == 0 {
                    break;
                }
            }
            let verify_tmp = tmp.clone();
            let move_target = target.clone();
            let expected = entry.sha256.clone();
            let entry_path = entry.path.clone();
            tokio::task::spawn_blocking(move || -> Result<(), BackendError> {
                let actual = sha256_file(&verify_tmp)?;
                if actual != expected {
                    let _ = fs::remove_file(&verify_tmp);
                    return Err(BackendError::new(
                        ErrorCode::Internal,
                        format!(
                            "collected file {entry_path} digest mismatch: expected {expected}, got {actual}"
                        ),
                    ));
                }
                if let Some(parent) = move_target.parent() {
                    fs::create_dir_all(parent).map_err(|error| {
                        BackendError::new(
                            ErrorCode::Internal,
                            format!("cannot create parent dir: {error}"),
                        )
                    })?;
                }
                fs::rename(&verify_tmp, &move_target).map_err(|error| {
                    BackendError::new(ErrorCode::Internal, format!("rename failed: {error}"))
                })
            })
            .await
            .map_err(|error| {
                BackendError::new(ErrorCode::Internal, format!("verify task failed: {error}"))
            })??;
        }
        let _ = tokio::task::spawn_blocking(move || fs::remove_dir_all(tmp_dir)).await;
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
                    })
                    .await?;
            }
            let pruned = self.store.mark_delivered(&job.id, now).await?;
            self.remove_pruned_artifacts(&pruned);
        }
        if !job.acknowledged {
            pause_if_armed("jobs.origin.before_ack").await;
            if !skip_remote_ack {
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

pub(super) async fn wait_link_change_opt(
    link_rx: &mut Option<tokio::sync::watch::Receiver<()>>,
) -> bool {
    match link_rx {
        Some(rx) => rx.changed().await.is_ok(),
        None => std::future::pending::<bool>().await,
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
