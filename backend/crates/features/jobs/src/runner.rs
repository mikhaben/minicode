mod exec;
mod lifecycle;

use std::collections::{HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{GuardConfig, LimitExceeded, testing};
use minicode_platform::process::LoginEnvironment;
use minicode_platform::process::git::GitRunner;
use minicode_protocol::jobs::{
    JobAckParams, JobAckResult, JobOutcome, JobPurpose, JobRemoteSpec, JobRole,
    JobSourceHaveParams, JobSourceHaveResult, JobSourcePutParams, JobSourcePutResult,
    JobStartParams, JobStartResult, TransferPartMeta,
};
use minicode_protocol::{AppId, ClientKind};
use minicode_runtime::storage::Storage;
use minicode_runtime::{CallContext, WorkLease};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, watch};
use tokio::time::Instant;

pub(crate) use self::exec::JobsLogHandler;
use crate::files::{validate_collect_patterns, validate_relative_path};
use crate::policy::JOB_BUNDLE_BYTES;
use crate::service::follow::{queue_position_of, validate_job_id};
use crate::service::{JobsService, WORK_JOBS};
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
    pub hasher: Sha256,
    pub verified: bool,
}

pub(crate) struct ActiveUpload {
    pub workspace_key: String,
    pub purpose: JobPurpose,
    pub commit: Option<String>,
    pub last_progress: Instant,
    pub parts: HashMap<String, UploadPartState>,
    pub lease: Option<WorkLease>,
    pub importing: bool,
    pub import_done: watch::Sender<bool>,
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

    pub(crate) fn require_bridge(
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
        validate_job_id(&params.job_id)?;
        WorkspaceManager::validate_key(&params.workspace_key)?;
        validate_collect_patterns(&params.collect)?;
        if let Some(rel) = params.relative_cwd.as_deref()
            && !rel.is_empty()
        {
            let _ = validate_relative_path(rel)?;
        }
        validate_transfer_parts(params.source.as_ref(), &params.includes)?;
        if params.command.is_empty() {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "remote job command must not be empty",
            ));
        }

        let mut incoming_bytes: u64 = params.source.as_ref().map_or(0, |s| s.bytes);
        for inc in &params.includes {
            incoming_bytes = incoming_bytes.saturating_add(inc.bytes);
        }
        if incoming_bytes > JOB_BUNDLE_BYTES {
            return Err(BackendError::limit(
                LimitExceeded {
                    name: "job_bundle_bytes",
                    limit: JOB_BUNDLE_BYTES,
                    actual: incoming_bytes,
                },
                "remote job upload exceeds size limit:",
            ));
        }

        let locks = normalize_locks(params.locks.clone());
        let fingerprint = start_fingerprint(&params, &locks);
        let needs_upload = params.source.is_some() || !params.includes.is_empty();

        if let Some(existing) = self.store.get(&params.job_id).await? {
            if existing.request_fingerprint == "tombstone" {
                return Ok(JobStartResult {
                    job: existing.to_wire(None),
                    accepted: false,
                });
            }
            if existing.request_fingerprint != fingerprint || existing.app != app {
                return Err(BackendError::new(
                    ErrorCode::Conflict,
                    format!(
                        "job {} already exists with different parameters",
                        params.job_id
                    ),
                )
                .with_reason("job_id_conflict"));
            }
            if matches!(existing.state, JobState::Preparing) && needs_upload {
                let existing_upload = self.live.lock().await.uploads.get(&existing.id).cloned();
                if let Some(upload_arc) = existing_upload {
                    let wait_rx = {
                        let guard = upload_arc.lock().await;
                        guard.importing.then(|| guard.import_done.subscribe())
                    };
                    if let Some(mut rx) = wait_rx {
                        if testing::test_mode()
                            && let Ok(root) = testing::test_root()
                        {
                            let pause_dir = root.join("pause");
                            let _ = fs::create_dir_all(&pause_dir);
                            let _ = fs::write(
                                pause_dir.join("jobs.runner.start_waiting_import.reached"),
                                b"",
                            );
                        }
                        let _ = rx.wait_for(|done| *done).await;
                    }
                } else {
                    self.open_upload_for_job(runtime, &params, incoming_bytes)
                        .await?;
                }
            }
            let fresh = self.store.get(&params.job_id).await?.unwrap_or(existing);
            let all = self.store.list_summaries().await?;
            let pos = queue_position_of(&all, &fresh.id);
            return Ok(JobStartResult {
                job: fresh.to_wire(pos),
                accepted: true,
            });
        }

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

        let _admission_guard = self.upload_admission_lock.lock().await;
        if needs_upload {
            self.reserve_disk_for_upload(runtime, &params.job_id, incoming_bytes)
                .await?;
        }

        let lease = match self.fence.admit(WORK_JOBS, &params.job_id).await {
            Ok(lease) => lease,
            Err(_) => {
                if needs_upload {
                    self.live
                        .lock()
                        .await
                        .upload_reservations
                        .remove(&params.job_id);
                }
                return Err(BackendError::new(
                    ErrorCode::Unavailable,
                    "runner has an update reserved and cannot accept new jobs",
                )
                .with_reason("update_reserved"));
            }
        };

        let now = self.clock.now_ms();
        let manifest = RunnerManifest {
            workspace_key: params.workspace_key.clone(),
            purpose: params.purpose,
            includes: params.includes.iter().map(|i| i.name.clone()).collect(),
            collect: params.collect.clone(),
            fresh: params.fresh,
        };
        let manifest_json = serde_json::to_string(&manifest).map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot encode runner manifest: {error}"),
            )
        })?;
        let remote_spec = JobRemoteSpec {
            argv: params.command.clone(),
            env: params.env.clone(),
            inline_env: Vec::new(),
            include: params.includes.iter().map(|i| i.name.clone()).collect(),
            collect: params.collect.clone(),
            fresh: params.fresh,
            detach: false,
            keep_remote: false,
        };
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
            transfer_manifest: Some(manifest_json),
            detached: false,
            acknowledged: false,
            delivered: true,
            request_fingerprint: fingerprint,
            created_at: now,
        };
        let record = match self.store.insert_or_match(new_job).await {
            Ok(InsertOutcome::Inserted(row)) => row,
            Ok(InsertOutcome::Existing(row)) => {
                drop(lease);
                if needs_upload && !self.live.lock().await.uploads.contains_key(&row.id) {
                    self.live
                        .lock()
                        .await
                        .upload_reservations
                        .remove(&params.job_id);
                }
                let all = self.store.list_summaries().await?;
                let pos = queue_position_of(&all, &row.id);
                return Ok(JobStartResult {
                    job: row.to_wire(pos),
                    accepted: true,
                });
            }
            Err(error) => {
                drop(lease);
                if needs_upload {
                    self.live
                        .lock()
                        .await
                        .upload_reservations
                        .remove(&params.job_id);
                }
                return Err(error);
            }
        };

        if needs_upload {
            let upload_dir = runtime.workspaces.upload_dir(&record.id);
            let dir_create = upload_dir.clone();
            if let Err(error) = tokio::task::spawn_blocking(move || fs::create_dir_all(dir_create))
                .await
                .map_err(|err| {
                    BackendError::new(
                        ErrorCode::Internal,
                        format!("upload dir setup failed: {err}"),
                    )
                })
                .and_then(|res| res.map_err(io_failed))
            {
                self.live
                    .lock()
                    .await
                    .upload_reservations
                    .remove(&record.id);
                return Err(error);
            }
            let parts = build_upload_parts(&upload_dir, params.source.as_ref(), &params.includes);
            let active = Arc::new(Mutex::new(ActiveUpload {
                workspace_key: params.workspace_key,
                purpose: params.purpose,
                commit: params.commit,
                last_progress: Instant::now(),
                parts,
                lease: Some(lease),
                importing: false,
                import_done: watch::channel(false).0,
            }));
            let mut live = self.live.lock().await;
            live.has_unfinished = true;
            live.uploads.insert(record.id.clone(), active);
            drop(live);
            drop(_admission_guard);
            self.publish_active().await?;
        } else {
            drop(_admission_guard);
            {
                let mut live = self.live.lock().await;
                live.has_unfinished = true;
                live.leases.insert(record.id.clone(), lease);
                self.sync_awake_guard(&mut live);
            }
            self.schedule_local().await?;
        }

        let current = self.store.get(&record.id).await?.unwrap_or(record);
        let all = self.store.list_summaries().await?;
        let pos = queue_position_of(&all, &current.id);
        Ok(JobStartResult {
            job: current.to_wire(pos),
            accepted: true,
        })
    }

    async fn reserve_disk_for_upload(
        &self,
        runtime: &RunnerRuntime,
        job_id: &str,
        incoming_bytes: u64,
    ) -> Result<(), BackendError> {
        let (already_reserved, busy_workspaces) = {
            let live = self.live.lock().await;
            let reserved: u64 = live
                .upload_reservations
                .iter()
                .filter(|(id, _)| id.as_str() != job_id)
                .map(|(_, bytes)| *bytes)
                .sum();
            let busy: HashSet<PathBuf> = live
                .busy_slots
                .values()
                .map(|(_, path)| path.clone())
                .collect();
            (reserved, busy)
        };
        let rt = runtime.clone();
        tokio::task::spawn_blocking(move || {
            rt.workspaces.ensure_disk_space(
                rt.free_disk_bytes(),
                already_reserved,
                incoming_bytes,
                &busy_workspaces,
                || rt.free_disk_bytes(),
            )
        })
        .await
        .map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("disk space check failed: {error}"),
            )
        })??;
        let mut live = self.live.lock().await;
        live.upload_reservations
            .insert(job_id.to_owned(), incoming_bytes);
        Ok(())
    }

    async fn open_upload_for_job(
        &self,
        runtime: &RunnerRuntime,
        params: &JobStartParams,
        incoming_bytes: u64,
    ) -> Result<(), BackendError> {
        let _admission_guard = self.upload_admission_lock.lock().await;
        if self.live.lock().await.uploads.contains_key(&params.job_id) {
            return Ok(());
        }
        self.reserve_disk_for_upload(runtime, &params.job_id, incoming_bytes)
            .await?;
        let lease = match self.fence.admit(WORK_JOBS, &params.job_id).await {
            Ok(lease) => lease,
            Err(_) => {
                self.live
                    .lock()
                    .await
                    .upload_reservations
                    .remove(&params.job_id);
                return Err(BackendError::new(
                    ErrorCode::Unavailable,
                    "runner has an update reserved and cannot accept new jobs",
                )
                .with_reason("update_reserved"));
            }
        };
        let upload_dir = runtime.workspaces.upload_dir(&params.job_id);
        let dir_clean = upload_dir.clone();
        let created = tokio::task::spawn_blocking(move || -> Result<(), BackendError> {
            let _ = fs::remove_dir_all(&dir_clean);
            fs::create_dir_all(&dir_clean).map_err(io_failed)
        })
        .await
        .map_err(|err| BackendError::new(ErrorCode::Internal, format!("upload dir error: {err}")))
        .and_then(|res| res);
        if let Err(error) = created {
            self.live
                .lock()
                .await
                .upload_reservations
                .remove(&params.job_id);
            return Err(error);
        }
        let parts = build_upload_parts(&upload_dir, params.source.as_ref(), &params.includes);
        let active = Arc::new(Mutex::new(ActiveUpload {
            workspace_key: params.workspace_key.clone(),
            purpose: params.purpose,
            commit: params.commit.clone(),
            last_progress: Instant::now(),
            parts,
            lease: Some(lease),
            importing: false,
            import_done: watch::channel(false).0,
        }));
        let mut live = self.live.lock().await;
        live.has_unfinished = true;
        live.uploads.insert(params.job_id.clone(), active);
        Ok(())
    }

    pub async fn source_put(
        &self,
        ctx: &CallContext,
        params: JobSourcePutParams,
    ) -> Result<JobSourcePutResult, BackendError> {
        let _app = self.require_bridge(ctx, params.app.as_ref())?;
        validate_job_id(&params.job_id)?;
        let runtime = self.require_runtime()?;
        let data = BASE64.decode(&params.bytes_base64).map_err(|error| {
            BackendError::new(
                ErrorCode::BadRequest,
                format!("invalid base64 chunk: {error}"),
            )
        })?;

        let upload_arc = {
            let live = self.live.lock().await;
            live.uploads.get(&params.job_id).cloned().ok_or_else(|| {
                BackendError::new(
                    ErrorCode::NotFound,
                    format!("no active upload for job {}", params.job_id),
                )
                .with_reason("upload_not_found")
            })?
        };

        let (purpose, committed, verified, ready_to_queue, import_wait) = {
            let mut guard = upload_arc.lock().await;
            let upload = &mut *guard;
            if upload.importing {
                let wait_rx = upload.import_done.subscribe();
                let committed = upload
                    .parts
                    .get(&params.part)
                    .map_or(params.offset, |p| p.committed_offset);
                (upload.purpose, committed, true, false, Some(wait_rx))
            } else {
                let purpose = upload.purpose;
                self.check_runner_consent(purpose).await?;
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
                let prev_committed = part.committed_offset;
                let prev_verified = part.verified;
                if params.offset == part.committed_offset && !data.is_empty() {
                    let path = part.path.clone();
                    let write_offset = params.offset;
                    let chunk = data.clone();
                    tokio::task::spawn_blocking(move || -> Result<(), BackendError> {
                        let mut file = OpenOptions::new()
                            .create(true)
                            .truncate(false)
                            .write(true)
                            .open(&path)
                            .map_err(io_failed)?;
                        file.seek(SeekFrom::Start(write_offset))
                            .map_err(io_failed)?;
                        file.write_all(&chunk).map_err(io_failed)?;
                        Ok(())
                    })
                    .await
                    .map_err(|err| {
                        BackendError::new(
                            ErrorCode::Internal,
                            format!("chunk write task failed: {err}"),
                        )
                    })??;
                    part.hasher.update(&data);
                    part.committed_offset += data.len() as u64;
                }
                if part.committed_offset == part.expected_bytes && !part.verified {
                    let actual = hex::encode(part.hasher.clone().finalize());
                    if actual != part.expected_sha256 {
                        let rm_path = part.path.clone();
                        let _ = tokio::task::spawn_blocking(move || fs::remove_file(rm_path)).await;
                        part.committed_offset = 0;
                        part.hasher = Sha256::new();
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
                if part.committed_offset > prev_committed || (!prev_verified && part.verified) {
                    upload.last_progress = Instant::now();
                }
                let committed = part.committed_offset;
                let verified = part.verified;
                let all_verified = upload.parts.values().all(|p| p.verified);
                if all_verified {
                    upload.importing = true;
                }
                (purpose, committed, verified, all_verified, None)
            }
        };

        if let Some(mut rx) = import_wait {
            let _ = rx.wait_for(|done| *done).await;
            let queued = self
                .store
                .get(&params.job_id)
                .await?
                .is_some_and(|job| !matches!(job.state, JobState::Preparing));
            return Ok(JobSourcePutResult {
                committed_offset: committed,
                verified,
                queued,
            });
        }

        if !ready_to_queue {
            return Ok(JobSourcePutResult {
                committed_offset: committed,
                verified,
                queued: false,
            });
        }

        let (workspace_key, commit_opt, bundle_path, lease, import_done) = {
            let mut guard = upload_arc.lock().await;
            (
                guard.workspace_key.clone(),
                guard.commit.clone(),
                guard.parts.get("bundle").map(|b| b.path.clone()),
                guard.lease.take(),
                guard.import_done.clone(),
            )
        };

        if testing::pause_armed("jobs.runner.during_import") {
            let _ =
                tokio::task::spawn_blocking(|| testing::pause("jobs.runner.during_import")).await;
        }

        if let Err(error) = self.check_runner_consent(purpose).await {
            drop(lease);
            self.finish_upload_import(&params.job_id, &import_done)
                .await;
            return Err(error);
        }

        let resolved_commit = if let Some(bundle_path) = bundle_path {
            match runtime
                .workspaces
                .import_bundle(
                    &workspace_key,
                    &params.job_id,
                    &bundle_path,
                    commit_opt.as_deref(),
                )
                .await
            {
                Ok(sha) => sha,
                Err(error) => {
                    drop(lease);
                    let _ = self
                        .finish_job_if_waiting(
                            &params.job_id,
                            JobOutcome::NotStarted {
                                message: error.message.clone(),
                            },
                        )
                        .await;
                    let dir = runtime.workspaces.upload_dir(&params.job_id);
                    let _ = tokio::task::spawn_blocking(move || fs::remove_dir_all(dir)).await;
                    self.finish_upload_import(&params.job_id, &import_done)
                        .await;
                    return Err(error);
                }
            }
        } else if let Some(commit) = commit_opt.as_deref() {
            match runtime
                .workspaces
                .pin_existing_commit(&workspace_key, &params.job_id, commit)
                .await
            {
                Ok(()) => commit.to_owned(),
                Err(error) => {
                    drop(lease);
                    let _ = self
                        .finish_job_if_waiting(
                            &params.job_id,
                            JobOutcome::NotStarted {
                                message: error.message.clone(),
                            },
                        )
                        .await;
                    let dir = runtime.workspaces.upload_dir(&params.job_id);
                    let _ = tokio::task::spawn_blocking(move || fs::remove_dir_all(dir)).await;
                    self.finish_upload_import(&params.job_id, &import_done)
                        .await;
                    return Err(error);
                }
            }
        } else {
            drop(lease);
            let error = BackendError::new(
                ErrorCode::BadRequest,
                "remote job has neither bundle nor commit",
            );
            let _ = self
                .finish_job_if_waiting(
                    &params.job_id,
                    JobOutcome::NotStarted {
                        message: error.message.clone(),
                    },
                )
                .await;
            let dir = runtime.workspaces.upload_dir(&params.job_id);
            let _ = tokio::task::spawn_blocking(move || fs::remove_dir_all(dir)).await;
            self.finish_upload_import(&params.job_id, &import_done)
                .await;
            return Err(error);
        };

        let now = self.clock.now_ms();
        if let Err(error) = self
            .store
            .update_commit_sha(&params.job_id, &resolved_commit, now)
            .await
        {
            drop(lease);
            self.finish_upload_import(&params.job_id, &import_done)
                .await;
            return Err(error);
        }
        if let Err(error) = self.store.mark_queued(&params.job_id, now).await {
            drop(lease);
            self.finish_upload_import(&params.job_id, &import_done)
                .await;
            return Err(error);
        }
        self.finish_upload_import(&params.job_id, &import_done)
            .await;
        if let Some(lease) = lease {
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

    async fn finish_upload_import(&self, job_id: &str, import_done: &watch::Sender<bool>) {
        let mut live = self.live.lock().await;
        live.upload_reservations.remove(job_id);
        live.uploads.remove(job_id);
        drop(live);
        import_done.send_replace(true);
    }

    pub async fn ack_remote(
        &self,
        ctx: &CallContext,
        params: JobAckParams,
    ) -> Result<JobAckResult, BackendError> {
        let app = self.require_bridge(ctx, params.app.as_ref())?;
        validate_job_id(&params.job_id)?;
        let now = self.clock.now_ms();
        let pruned = self
            .store
            .mark_runner_acknowledged(&params.job_id, app, now)
            .await?;
        self.remove_pruned_artifacts(&pruned);
        Ok(JobAckResult { ok: true })
    }
}

fn build_upload_parts(
    upload_dir: &std::path::Path,
    source: Option<&TransferPartMeta>,
    includes: &[TransferPartMeta],
) -> HashMap<String, UploadPartState> {
    let mut parts = HashMap::new();
    if let Some(src) = source {
        parts.insert(
            src.name.clone(),
            UploadPartState {
                path: upload_dir.join("bundle.part"),
                expected_bytes: src.bytes,
                expected_sha256: src.sha256.clone(),
                committed_offset: 0,
                hasher: Sha256::new(),
                verified: false,
            },
        );
    }
    for inc in includes {
        parts.insert(
            inc.name.clone(),
            UploadPartState {
                path: upload_dir.join(format!("{}.part", sanitize_part(&inc.name))),
                expected_bytes: inc.bytes,
                expected_sha256: inc.sha256.clone(),
                committed_offset: 0,
                hasher: Sha256::new(),
                verified: false,
            },
        );
    }
    parts
}

fn validate_transfer_parts(
    source: Option<&TransferPartMeta>,
    includes: &[TransferPartMeta],
) -> Result<(), BackendError> {
    if let Some(src) = source
        && src.name != "bundle"
    {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            format!("source part name must be \"bundle\", got {:?}", src.name),
        )
        .with_reason("invalid_part_name"));
    }
    let mut seen = HashSet::new();
    for inc in includes {
        let valid = !inc.name.is_empty()
            && inc.name.len() <= 128
            && inc.name != "."
            && inc.name != ".."
            && inc.name != "bundle"
            && inc
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
        if !valid {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                format!("invalid include part name {:?}", inc.name),
            )
            .with_reason("invalid_part_name"));
        }
        if !seen.insert(inc.name.as_str()) {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                format!("duplicate include part name {:?}", inc.name),
            )
            .with_reason("invalid_part_name"));
        }
    }
    Ok(())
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
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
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
