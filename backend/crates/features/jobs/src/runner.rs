mod exec;

use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{GuardConfig, ProcessIdentity};
use minicode_platform::process::git::GitRunner;
use minicode_platform::process::{LoginEnvironment, kill_if_same};
use minicode_protocol::jobs::{
    JobAckParams, JobAckResult, JobFollowEvent, JobOutcome, JobPurpose, JobRemoteSpec, JobRole,
    JobSourceHaveParams, JobSourceHaveResult, JobSourcePutParams, JobSourcePutResult,
    JobStartParams, JobStartResult, JobStopBy,
};
use minicode_protocol::{AppId, ClientKind};
use minicode_runtime::storage::Storage;
use minicode_runtime::{CallContext, WorkLease};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::time::Instant;

pub(crate) use self::exec::JobsLogHandler;
use crate::files::validate_collect_patterns;
use crate::policy::{RUNNER_REAP_GRACE, UPLOAD_IDLE_TIMEOUT};
use crate::service::follow::queue_position_of;
use crate::service::{JobsService, WORK_JOBS};
use crate::snapshot::sha256_file;
use crate::store::{InsertOutcome, JobState, NewJob, normalize_locks};
use crate::workspace::WorkspaceManager;

pub const WORKSPACE_PLACEHOLDER: &str = "__MINICODE_WORKSPACE__";

#[derive(Clone)]
pub struct RunnerRuntime {
    pub data_dir: PathBuf,
    pub git: GitRunner,
    pub guard: GuardConfig,
    pub login: Arc<LoginEnvironment>,
    pub storage: Storage,
    pub workspaces: WorkspaceManager,
}

impl RunnerRuntime {
    pub fn new(
        data_dir: PathBuf,
        git: GitRunner,
        guard: GuardConfig,
        login: Arc<LoginEnvironment>,
        storage: Storage,
    ) -> RunnerRuntime {
        let workspaces = WorkspaceManager::new(&data_dir, git.clone());
        RunnerRuntime {
            data_dir,
            git,
            guard,
            login,
            storage,
            workspaces,
        }
    }

    pub fn free_disk_bytes(&self) -> Option<u64> {
        self.storage.sample().map(|s| s.available_bytes)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct RunnerManifest {
    pub workspace_key: String,
    pub purpose: JobPurpose,
    pub includes: Vec<String>,
    pub collect: Vec<String>,
    pub fresh: bool,
}

pub(crate) struct UploadPartState {
    pub path: PathBuf,
    pub expected_bytes: u64,
    pub expected_sha256: String,
    pub committed_offset: u64,
    pub verified: bool,
}

pub(crate) struct ActiveUpload {
    pub workspace_key: String,
    pub purpose: JobPurpose,
    pub commit: Option<String>,
    pub bytes_reserved: u64,
    pub last_progress: Instant,
    pub parts: HashMap<String, UploadPartState>,
    pub lease: Option<WorkLease>,
}

impl JobsService {
    pub(crate) fn job_log_dir(&self, job_id: &str) -> Option<PathBuf> {
        self.runtime
            .as_ref()
            .map(|rt| rt.workspaces.log_dir(job_id))
    }

    pub(crate) fn job_files_dir(&self, job_id: &str) -> Option<PathBuf> {
        self.runtime
            .as_ref()
            .map(|rt| rt.workspaces.files_dir(job_id))
    }

    pub(crate) fn require_runtime(&self) -> Result<&RunnerRuntime, BackendError> {
        self.runtime.as_ref().ok_or_else(|| {
            BackendError::new(
                ErrorCode::Unavailable,
                "remote job runner runtime is not configured",
            )
        })
    }

    fn require_bridge(
        &self,
        ctx: &CallContext,
        call_app: Option<&AppId>,
    ) -> Result<AppId, BackendError> {
        if ctx.client.kind != ClientKind::Bridge || ctx.grant.is_some() {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "runner transfer methods accept only a bridged remote daemon",
            )
            .with_reason("bridge_only"));
        }
        let Some(app) = call_app.copied() else {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "bridged runner methods require an explicit app",
            )
            .with_reason("bridge_only"));
        };
        Ok(app)
    }

    pub(super) async fn check_runner_consent(
        &self,
        purpose: JobPurpose,
    ) -> Result<(), BackendError> {
        let live = self.live.lock().await;
        let allowed = match purpose {
            JobPurpose::Job => live.accept_remote,
            JobPurpose::Agent => live.accept_agents,
            JobPurpose::Unknown => false,
        };
        if !allowed {
            let what = match purpose {
                JobPurpose::Agent => "remote agents",
                _ => "remote jobs",
            };
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                format!("this machine does not accept {what}"),
            )
            .with_reason("runner_refused"));
        }
        Ok(())
    }

    pub async fn source_have(
        &self,
        ctx: &CallContext,
        params: JobSourceHaveParams,
    ) -> Result<JobSourceHaveResult, BackendError> {
        let _app = self.require_bridge(ctx, params.app.as_ref())?;
        self.check_runner_consent(params.purpose).await?;
        let runtime = self.require_runtime()?;
        let commits = runtime
            .workspaces
            .source_have(&params.workspace_key)
            .await?;
        Ok(JobSourceHaveResult { commits })
    }

    pub async fn start_remote(
        &self,
        ctx: &CallContext,
        params: JobStartParams,
    ) -> Result<JobStartResult, BackendError> {
        let app = self.require_bridge(ctx, params.app.as_ref())?;
        self.check_runner_consent(params.purpose).await?;
        let runtime = self.require_runtime()?;
        WorkspaceManager::validate_key(&params.workspace_key)?;
        validate_collect_patterns(&params.collect)?;
        if params.command.is_empty() {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "remote job command must not be empty",
            ));
        }
        let locks = normalize_locks(params.locks.clone());
        let fingerprint = start_fingerprint(&params, &locks);
        if let Some(existing) = self.store.get(&params.job_id).await? {
            if existing.request_fingerprint == "tombstone" {
                return Ok(JobStartResult {
                    job: existing.to_wire(None),
                    accepted: false,
                });
            }
            if existing.request_fingerprint == fingerprint && existing.app == app {
                let all = self.store.list_all().await?;
                let pos = queue_position_of(&all, &existing.id);
                return Ok(JobStartResult {
                    job: existing.to_wire(pos),
                    accepted: true,
                });
            }
            return Err(BackendError::new(
                ErrorCode::Conflict,
                format!(
                    "job {} already exists with different parameters",
                    params.job_id
                ),
            )
            .with_reason("job_id_conflict"));
        }

        let mut incoming_bytes: u64 = params.source.as_ref().map_or(0, |s| s.bytes);
        for inc in &params.includes {
            incoming_bytes = incoming_bytes.saturating_add(inc.bytes);
        }

        let (already_reserved, busy_workspaces) = {
            let live = self.live.lock().await;
            let reserved: u64 = live.uploads.values().map(|u| u.bytes_reserved).sum();
            let busy: HashSet<PathBuf> = live
                .busy_slots
                .values()
                .map(|(_, path)| path.clone())
                .collect();
            (reserved, busy)
        };
        runtime.workspaces.ensure_disk_space(
            runtime.free_disk_bytes(),
            already_reserved,
            incoming_bytes,
            &busy_workspaces,
            || runtime.free_disk_bytes(),
        )?;

        let lease = self
            .fence
            .admit(WORK_JOBS, &params.job_id)
            .await
            .map_err(|_| {
                BackendError::new(
                    ErrorCode::Unavailable,
                    "runner has an update reserved and cannot accept new jobs",
                )
                .with_reason("update_reserved")
            })?;

        let now = self.clock.now_ms();
        let manifest = RunnerManifest {
            workspace_key: params.workspace_key.clone(),
            purpose: params.purpose,
            includes: params.includes.iter().map(|i| i.name.clone()).collect(),
            collect: params.collect.clone(),
            fresh: params.fresh,
        };
        let manifest_json = serde_json::to_string(&manifest).ok();
        let remote_spec = JobRemoteSpec {
            argv: params.command.clone(),
            env: params.env.clone(),
            inline_env: Vec::new(),
            include: params.includes.iter().map(|i| i.name.clone()).collect(),
            collect: params.collect.clone(),
            fresh: params.fresh,
            detach: false,
        };
        let needs_upload = params.source.is_some() || !params.includes.is_empty();
        if !needs_upload {
            let Some(commit) = params.commit.as_deref() else {
                return Err(BackendError::new(
                    ErrorCode::BadRequest,
                    "commit is required when no source bundle is uploaded",
                ));
            };
            if !runtime
                .workspaces
                .has_commit(&params.workspace_key, commit)
                .await?
            {
                return Err(BackendError::new(
                    ErrorCode::BadRequest,
                    format!("runner mirror does not have commit {commit}"),
                )
                .with_reason("missing_commit"));
            }
            runtime
                .workspaces
                .pin_existing_commit(&params.workspace_key, &params.job_id, commit)
                .await?;
        }

        let initial_state = if needs_upload {
            JobState::Preparing
        } else {
            JobState::Queued { queued_at: now }
        };
        let title = if params.title.trim().is_empty() {
            params
                .command
                .first()
                .cloned()
                .unwrap_or_else(|| "remote job".to_owned())
        } else {
            params.title.clone()
        };
        let new_job = NewJob {
            id: params.job_id.clone(),
            role: JobRole::Runner,
            app,
            machine_id: None,
            machine_name: None,
            origin_env: Some(params.origin.clone()),
            session_id: None,
            project_id: Some(params.workspace_key.clone()),
            cwd: params.workspace_key.clone(),
            rel_dir: params.relative_cwd.clone(),
            title,
            command: Some(remote_spec),
            locks,
            timeout_ms: params.timeout_ms,
            max_wait_ms: params.max_wait_ms,
            commit_sha: params.commit.clone(),
            base_commit: None,
            initial_state,
            owner: None,
            detached: false,
            acknowledged: false,
            delivered: true,
            request_fingerprint: fingerprint,
            created_at: now,
        };
        let record = match self.store.insert_or_match(new_job).await? {
            InsertOutcome::Inserted(row) => row,
            InsertOutcome::Existing(row) => {
                drop(lease);
                let all = self.store.list_all().await?;
                let pos = queue_position_of(&all, &row.id);
                return Ok(JobStartResult {
                    job: row.to_wire(pos),
                    accepted: true,
                });
            }
        };
        if let Some(m) = manifest_json {
            let _ = self
                .store
                .update_transfer_progress(&record.id, Some(m), 0, now)
                .await;
        }

        if needs_upload {
            let upload_dir = runtime.workspaces.upload_dir(&record.id);
            fs::create_dir_all(&upload_dir).map_err(io_failed)?;
            let mut parts = HashMap::new();
            if let Some(src) = &params.source {
                parts.insert(
                    src.name.clone(),
                    UploadPartState {
                        path: upload_dir.join(format!("{}.part", sanitize_part(&src.name))),
                        expected_bytes: src.bytes,
                        expected_sha256: src.sha256.clone(),
                        committed_offset: 0,
                        verified: false,
                    },
                );
            }
            for inc in &params.includes {
                parts.insert(
                    inc.name.clone(),
                    UploadPartState {
                        path: upload_dir.join(format!("{}.part", sanitize_part(&inc.name))),
                        expected_bytes: inc.bytes,
                        expected_sha256: inc.sha256.clone(),
                        committed_offset: 0,
                        verified: false,
                    },
                );
            }
            let mut live = self.live.lock().await;
            live.has_unfinished = true;
            live.uploads.insert(
                record.id.clone(),
                ActiveUpload {
                    workspace_key: params.workspace_key,
                    purpose: params.purpose,
                    commit: params.commit,
                    bytes_reserved: incoming_bytes,
                    last_progress: Instant::now(),
                    parts,
                    lease: Some(lease),
                },
            );
            drop(live);
            self.publish_active().await?;
        } else {
            {
                let mut live = self.live.lock().await;
                live.has_unfinished = true;
                live.leases.insert(record.id.clone(), lease);
                self.sync_awake_guard(&mut live);
            }
            self.schedule_local().await?;
        }

        let current = self.store.get(&record.id).await?.unwrap_or(record);
        let all = self.store.list_all().await?;
        let pos = queue_position_of(&all, &current.id);
        Ok(JobStartResult {
            job: current.to_wire(pos),
            accepted: true,
        })
    }

    pub async fn source_put(
        &self,
        ctx: &CallContext,
        params: JobSourcePutParams,
    ) -> Result<JobSourcePutResult, BackendError> {
        let _app = self.require_bridge(ctx, params.app.as_ref())?;
        let runtime = self.require_runtime()?;
        let data = BASE64.decode(&params.bytes_base64).map_err(|error| {
            BackendError::new(
                ErrorCode::BadRequest,
                format!("invalid base64 chunk: {error}"),
            )
        })?;

        let (purpose, committed, verified, ready_to_queue) = {
            let mut live = self.live.lock().await;
            let upload = live.uploads.get_mut(&params.job_id).ok_or_else(|| {
                BackendError::new(
                    ErrorCode::NotFound,
                    format!("no active upload for job {}", params.job_id),
                )
                .with_reason("upload_not_found")
            })?;
            let purpose = upload.purpose;
            let allowed = match purpose {
                JobPurpose::Job => live.accept_remote,
                JobPurpose::Agent => live.accept_agents,
                JobPurpose::Unknown => false,
            };
            if !allowed {
                return Err(BackendError::new(
                    ErrorCode::Forbidden,
                    "this machine stopped accepting remote transfers",
                )
                .with_reason("runner_refused"));
            }
            let part = upload.parts.get_mut(&params.part).ok_or_else(|| {
                BackendError::new(
                    ErrorCode::BadRequest,
                    format!("unknown upload part {:?}", params.part),
                )
            })?;
            if params.offset > part.committed_offset {
                return Err(BackendError::new(
                    ErrorCode::Conflict,
                    format!(
                        "upload offset {} is ahead of committed offset {}",
                        params.offset, part.committed_offset
                    ),
                )
                .with_reason("upload_offset_gap"));
            }
            if params.offset + (data.len() as u64) > part.expected_bytes {
                return Err(BackendError::new(
                    ErrorCode::BadRequest,
                    "upload chunk exceeds declared part length",
                )
                .with_reason("upload_size_exceeded"));
            }
            if params.offset == part.committed_offset && !data.is_empty() {
                let mut file = OpenOptions::new()
                    .create(true)
                    .write(true)
                    .open(&part.path)
                    .map_err(io_failed)?;
                file.seek(SeekFrom::Start(params.offset))
                    .map_err(io_failed)?;
                file.write_all(&data).map_err(io_failed)?;
                part.committed_offset += data.len() as u64;
            }
            upload.last_progress = Instant::now();
            if part.committed_offset == part.expected_bytes && !part.verified {
                let actual = sha256_file(&part.path)?;
                if actual != part.expected_sha256 {
                    let _ = fs::remove_file(&part.path);
                    part.committed_offset = 0;
                    return Err(BackendError::new(
                        ErrorCode::BadRequest,
                        format!(
                            "upload digest mismatch for part {}: expected {}, got {}",
                            params.part, part.expected_sha256, actual
                        ),
                    )
                    .with_reason("upload_digest_mismatch"));
                }
                part.verified = true;
            }
            let committed = part.committed_offset;
            let verified = part.verified;
            let all_verified = upload.parts.values().all(|p| p.verified);
            (purpose, committed, verified, all_verified)
        };

        if !ready_to_queue {
            return Ok(JobSourcePutResult {
                committed_offset: committed,
                verified,
                queued: false,
            });
        }

        self.check_runner_consent(purpose).await?;
        let upload = {
            let mut live = self.live.lock().await;
            live.uploads.remove(&params.job_id)
        };
        let Some(upload) = upload else {
            return Ok(JobSourcePutResult {
                committed_offset: committed,
                verified,
                queued: true,
            });
        };

        let bundle_part = upload.parts.get("bundle");
        let resolved_commit = if let Some(bundle) = bundle_part {
            runtime
                .workspaces
                .import_bundle(
                    &upload.workspace_key,
                    &params.job_id,
                    &bundle.path,
                    upload.commit.as_deref(),
                )
                .await?
        } else if let Some(commit) = upload.commit.as_deref() {
            runtime
                .workspaces
                .pin_existing_commit(&upload.workspace_key, &params.job_id, commit)
                .await?;
            commit.to_owned()
        } else {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "remote job has neither bundle nor commit",
            ));
        };

        let now = self.clock.now_ms();
        self.store
            .update_commit_sha(&params.job_id, &resolved_commit, now)
            .await?;
        self.store.mark_queued(&params.job_id, now).await?;
        if let Some(lease) = upload.lease {
            let mut live = self.live.lock().await;
            live.leases.insert(params.job_id.clone(), lease);
            self.sync_awake_guard(&mut live);
        }
        self.schedule_local().await?;
        Ok(JobSourcePutResult {
            committed_offset: committed,
            verified,
            queued: true,
        })
    }

    pub async fn ack_remote(
        &self,
        ctx: &CallContext,
        params: JobAckParams,
    ) -> Result<JobAckResult, BackendError> {
        let _app = self.require_bridge(ctx, params.app.as_ref())?;
        let now = self.clock.now_ms();
        let pruned = self.store.mark_acknowledged(&params.job_id, now).await?;
        self.remove_pruned_artifacts(&pruned);
        Ok(JobAckResult { ok: true })
    }

    pub(crate) fn remove_pruned_artifacts(&self, ids: &[String]) {
        let Some(runtime) = &self.runtime else {
            return;
        };
        for id in ids {
            let _ = fs::remove_dir_all(runtime.workspaces.files_dir(id));
            let _ = fs::remove_dir_all(runtime.workspaces.log_dir(id));
            let _ = fs::remove_dir_all(runtime.workspaces.upload_dir(id));
        }
    }

    pub(crate) async fn recover_runner_on_boot(&self) -> Result<(), BackendError> {
        let now = self.clock.now_ms();
        let previous = self
            .store
            .mark_runner_jobs_lost_on_boot("the machine restarted", now)
            .await?;
        if previous.is_empty() {
            return Ok(());
        }
        for (idx, job) in previous.into_iter().enumerate() {
            let Some(process) = job.state.process() else {
                continue;
            };
            let identity = ProcessIdentity {
                pid: process.pid,
                pgid: process.pid,
                started_at: process.started_at.clone(),
            };
            let _ = kill_if_same(&identity);
            let deadline = Instant::now() + RUNNER_REAP_GRACE;
            let mut still_alive = true;
            while Instant::now() < deadline {
                match self
                    .ports
                    .process
                    .is_alive(process.pid, &process.started_at)
                {
                    Ok(false) => {
                        still_alive = false;
                        break;
                    }
                    _ => tokio::time::sleep(Duration::from_millis(100)).await,
                }
            }
            if still_alive {
                let mut live = self.live.lock().await;
                live.blocked_slots.insert(
                    idx as u32,
                    format!(
                        "slot closed: previous job {} process {} did not exit after restart",
                        job.id, process.pid
                    ),
                );
            }
        }
        Ok(())
    }

    pub(crate) async fn reap_stale_uploads(&self) -> bool {
        let expired: Vec<(String, PathBuf)> = {
            let mut live = self.live.lock().await;
            let ids: Vec<String> = live
                .uploads
                .iter()
                .filter(|(_, upload)| upload.last_progress.elapsed() >= UPLOAD_IDLE_TIMEOUT)
                .map(|(id, _)| id.clone())
                .collect();
            let mut out = Vec::new();
            for id in ids {
                if let Some(_upload) = live.uploads.remove(&id)
                    && let Some(rt) = &self.runtime
                {
                    out.push((id.clone(), rt.workspaces.upload_dir(&id)));
                }
            }
            out
        };
        if expired.is_empty() {
            return false;
        }
        for (id, dir) in expired {
            let _ = fs::remove_dir_all(dir);
            let _ = self
                .finish_job(
                    &id,
                    JobOutcome::Lost {
                        message: "upload timed out without progress".to_owned(),
                    },
                )
                .await;
        }
        true
    }

    pub(crate) async fn handle_accept_remote_disabled(&self) {
        let now = self.clock.now_ms();
        let ended = self
            .store
            .end_preparing_runner_jobs(
                JobOutcome::Stopped {
                    by: JobStopBy::User,
                },
                now,
            )
            .await
            .unwrap_or_default();
        if ended.is_empty() {
            return;
        }
        let mut live = self.live.lock().await;
        for job in &ended {
            live.uploads.remove(&job.id);
            live.leases.remove(&job.id);
            if let Some(rt) = &self.runtime {
                let _ = fs::remove_dir_all(rt.workspaces.upload_dir(&job.id));
            }
            if let Some(entry) = live.followers.get(&job.id) {
                let _ = entry.tx.send(JobFollowEvent::Ended {
                    outcome: JobOutcome::Stopped {
                        by: JobStopBy::User,
                    },
                });
            }
        }
        self.sync_awake_guard(&mut live);
    }
}

fn start_fingerprint(params: &JobStartParams, locks: &[String]) -> String {
    let payload = serde_json::json!({
        "purpose": params.purpose,
        "origin": params.origin,
        "workspaceKey": params.workspace_key,
        "commit": params.commit,
        "source": params.source,
        "includes": params.includes,
        "collect": params.collect,
        "relativeCwd": params.relative_cwd,
        "command": params.command,
        "env": params.env,
        "locks": locks,
        "timeoutMs": params.timeout_ms,
        "maxWaitMs": params.max_wait_ms,
        "fresh": params.fresh,
    });
    hex::encode(Sha256::digest(payload.to_string().as_bytes()))
}

pub(super) fn sanitize_part(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

pub(super) fn io_failed(error: std::io::Error) -> BackendError {
    BackendError::new(ErrorCode::Internal, format!("runner I/O error: {error}"))
}
