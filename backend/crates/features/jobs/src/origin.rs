use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures::StreamExt;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::testing;
use minicode_protocol::jobs::{
    JOBS_CAPABILITY, Job, JobAckParams, JobFilesGetParams, JobFilesGetResult, JobFilesListParams,
    JobFilesListResult, JobFollowEvent, JobGetParams, JobGetResult, JobLogChunk, JobLogParams,
    JobOutcome, JobPurpose, JobRole, JobSourceHaveParams, JobSourceHaveResult, JobSourcePutParams,
    JobSourcePutResult, JobStartParams, JobStartResult, JobStatus, JobStopBy, JobStopParams,
    JobSubmitParams, JobSubmitResult, JobsAck, JobsFilesGet, JobsFilesList, JobsGet, JobsLogTopic,
    JobsSourceHave, JobsSourcePut, JobsStart, JobsStop, TransferPartMeta,
};
use minicode_protocol::{Method, Topic};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::arguments::{prepare_includes, rewrite_arguments, validate_env, workspace_key};
use crate::files::{validate_collect_patterns, validate_relative_path};
use crate::log::JobLog;
use crate::policy::UPLOAD_CHUNK_BYTES;
use crate::ports::JobResultNotice;
use crate::runner::WORKSPACE_PLACEHOLDER;
use crate::service::{Caller, JobsService};
use crate::snapshot::{bundle, sha256_file, snapshot};
use crate::store::{InsertOutcome, JobRecord, JobState, NewJob, normalize_locks};

const ORIGIN_POLL_INTERVAL: Duration = Duration::from_secs(2);
const ORIGIN_RETRY_BACKOFF: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OriginManifest {
    workspace_key: String,
    checkout_root: String,
    rewritten_argv: Vec<String>,
    includes: Vec<OriginIncludeRef>,
    collect: Vec<String>,
    fresh: bool,
    started_on_runner: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OriginIncludeRef {
    name: String,
    archive_path: String,
    bytes: u64,
    sha256: String,
}

impl JobsService {
    pub(crate) async fn submit_remote(
        &self,
        caller: Caller,
        params: JobSubmitParams,
        on: String,
    ) -> Result<JobSubmitResult, BackendError> {
        let Caller::Agent { app, session_id } = caller else {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "remote jobs require a live Minicode agent session; bare terminals get local jobs only",
            )
            .with_reason("needs_session"));
        };
        if !self.ports.sessions.is_full_access(app, &session_id).await? {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "remote jobs require a session in full-access mode",
            )
            .with_reason("needs_full_access"));
        }

        let machine = self.ports.remote.resolve_machine(&on).await?;
        if !machine.connected {
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                format!("machine {} is offline", machine.name),
            )
            .with_reason("environment_offline"));
        }
        if let Some(actual) = &machine.actual_environment_id
            && actual != &machine.environment_id
        {
            return Err(BackendError::new(
                ErrorCode::Conflict,
                format!(
                    "machine {} now answers with environment {actual} instead of {}",
                    machine.name, machine.environment_id
                ),
            )
            .with_reason("machine_changed"));
        }
        if !machine.capabilities.iter().any(|c| c == JOBS_CAPABILITY) {
            return Err(BackendError::new(
                ErrorCode::Unsupported,
                format!(
                    "machine {} does not advertise {JOBS_CAPABILITY}; update Minicode there first",
                    machine.name
                ),
            )
            .with_reason("runner_update_required"));
        }
        if machine.accept_remote == Some(false) {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                format!("machine {} does not accept remote jobs", machine.name),
            )
            .with_reason("runner_refused"));
        }

        let project = self
            .ports
            .projects
            .resolve_cwd(&params.cwd, Some(&session_id))
            .await?
            .ok_or_else(|| {
                BackendError::new(
                    ErrorCode::Forbidden,
                    format!(
                        "{} is not inside a registered Minicode project allowed on {}",
                        params.cwd, machine.name
                    ),
                )
                .with_reason("project_not_allowed")
            })?;
        let allowed = self.store.allowed_machines(&project.id).await?;
        if !allowed.iter().any(|env| env == &machine.environment_id) {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                format!(
                    "project {} does not allow remote jobs on {}; enable it in Settings > Machines",
                    project.id, machine.name
                ),
            )
            .with_reason("project_not_allowed"));
        }

        let spec = params.remote.clone().ok_or_else(|| {
            BackendError::new(
                ErrorCode::BadRequest,
                "remote job submission requires remote command details",
            )
        })?;
        if spec.argv.is_empty() {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "remote command must not be empty",
            ));
        }
        validate_env(&spec.env, &spec.inline_env)?;
        validate_collect_patterns(&spec.collect)?;

        let runtime = self.require_runtime()?;
        let home = testing::user_home().ok().flatten();
        let temp_dir = std::env::temp_dir();
        let staging_dir = runtime.workspaces.upload_dir(&params.job_id);
        let prepared_includes = prepare_includes(
            &spec.include,
            &project.checkout_root,
            home.as_deref(),
            &temp_dir,
            &staging_dir,
        )?;
        let rewritten_argv = rewrite_arguments(
            &spec.argv,
            &project.checkout_root,
            &prepared_includes,
            home.as_deref(),
            WORKSPACE_PLACEHOLDER,
        )?;

        let snap = snapshot(&runtime.git, Path::new(&params.cwd), &params.job_id).await?;
        let origin_env = self.ports.remote.local_environment_id();
        let ws_key = workspace_key(&origin_env, &project.id);
        let locks = normalize_locks(params.locks.clone());
        let fingerprint = crate::service::follow::submit_fingerprint(&params, &locks);
        let now = self.clock.now_ms();
        let manifest = OriginManifest {
            workspace_key: ws_key,
            checkout_root: snap.repo_root.display().to_string(),
            rewritten_argv,
            includes: prepared_includes
                .iter()
                .map(|inc| OriginIncludeRef {
                    name: inc.name.clone(),
                    archive_path: inc.archive_path.display().to_string(),
                    bytes: inc.bytes,
                    sha256: inc.sha256.clone(),
                })
                .collect(),
            collect: spec.collect.clone(),
            fresh: spec.fresh,
            started_on_runner: false,
        };
        let manifest_json = serde_json::to_string(&manifest).ok();

        let new_job = NewJob {
            id: params.job_id.clone(),
            role: JobRole::Origin,
            app,
            machine_id: Some(machine.environment_id.clone()),
            machine_name: Some(machine.name.clone()),
            origin_env: Some(origin_env),
            session_id: Some(session_id),
            project_id: Some(project.id),
            cwd: params.cwd.clone(),
            rel_dir: snap.relative_cwd,
            title: params.title.clone(),
            command: Some(spec.clone()),
            locks,
            timeout_ms: params.timeout_ms,
            max_wait_ms: params.max_wait_ms,
            commit_sha: Some(snap.commit),
            base_commit: None,
            initial_state: JobState::Preparing,
            owner: Some(params.owner),
            detached: spec.detach,
            acknowledged: false,
            delivered: !spec.detach,
            request_fingerprint: fingerprint,
            created_at: now,
        };
        let record = match self.store.insert_or_match(new_job).await? {
            InsertOutcome::Inserted(row) => {
                if let Some(m) = manifest_json {
                    let _ = self
                        .store
                        .update_transfer_progress(&row.id, Some(m), 0, now)
                        .await;
                }
                row
            }
            InsertOutcome::Existing(row) => row,
        };
        {
            let mut live = self.live.lock().await;
            live.has_unfinished = true;
        }
        self.publish_active().await?;
        self.spawn_origin_driver(record.id.clone()).await;

        Ok(JobSubmitResult {
            job: record.to_wire(None),
            admitted: false,
            position: None,
            ahead: 0,
            idle_machines: Vec::new(),
        })
    }

    pub(crate) async fn resume_origin_jobs(&self) {
        let Ok(rows) = self.store.list_unfinished_origin().await else {
            return;
        };
        for row in rows {
            self.spawn_origin_driver(row.id).await;
        }
    }

    pub(crate) async fn spawn_origin_driver(&self, job_id: String) {
        {
            let mut live = self.live.lock().await;
            if !live.origin_tasks.insert(job_id.clone()) {
                return;
            }
        }
        let service = self.clone();
        tokio::spawn(async move {
            service.drive_origin_job(&job_id).await;
            let mut live = service.live.lock().await;
            live.origin_tasks.remove(&job_id);
        });
    }

    async fn drive_origin_job(&self, job_id: &str) {
        let mut link_rx = self.ports.remote.on_link_change();
        loop {
            let Ok(Some(job)) = self.store.get(job_id).await else {
                return;
            };
            if job.role != JobRole::Origin {
                return;
            }
            if matches!(job.state, JobState::Ended { .. }) && job.acknowledged && job.delivered {
                if let Some(rt) = &self.runtime {
                    let _ = fs::remove_dir_all(rt.workspaces.upload_dir(job_id));
                }
                return;
            }
            let Some(env_id) = job.machine_id.clone() else {
                return;
            };

            let step_result = self.step_origin_job(&job, &env_id).await;
            match step_result {
                Ok(OriginProgress::Complete) => return,
                Ok(OriginProgress::Continue) => continue,
                Ok(OriginProgress::Wait) => {
                    wait_or_link_change(&mut link_rx, ORIGIN_POLL_INTERVAL).await;
                }
                Err(error) if is_fatal_remote_error(&error) => {
                    let outcome = JobOutcome::NotStarted {
                        message: error.message,
                    };
                    let _ = self
                        .finish_origin_ended(&job, &env_id, outcome, Vec::new())
                        .await;
                    return;
                }
                Err(_) => {
                    wait_or_link_change(&mut link_rx, ORIGIN_RETRY_BACKOFF).await;
                }
            }
        }
    }

    async fn step_origin_job(
        &self,
        job: &JobRecord,
        env_id: &str,
    ) -> Result<OriginProgress, BackendError> {
        if let Some(by) = job.stop_requested
            && !matches!(job.state, JobState::Ended { .. })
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
                .await?;
        }

        if let JobState::Ended { outcome, .. } = &job.state {
            self.finalize_origin_post_end(job, env_id, outcome.clone())
                .await?;
            return Ok(OriginProgress::Complete);
        }

        let remote_state = self.fetch_remote_job(env_id, job).await?;
        match remote_state {
            Some(remote_job) if remote_job.status == JobStatus::Ended => {
                self.drain_remote_log_once(env_id, job).await;
                let outcome = remote_job.outcome.unwrap_or_else(|| JobOutcome::Lost {
                    message: "runner ended job without an outcome".to_owned(),
                });
                self.finish_origin_ended(job, env_id, outcome, remote_job.files)
                    .await?;
                return Ok(OriginProgress::Complete);
            }
            Some(remote_job) if remote_job.status != JobStatus::Preparing => {
                self.mirror_active_remote(job, &remote_job).await?;
                self.stream_remote_log(env_id, job).await?;
                return Ok(OriginProgress::Wait);
            }
            _ => {}
        }

        self.upload_and_start_on_runner(job, env_id).await?;
        Ok(OriginProgress::Continue)
    }

    async fn fetch_remote_job(
        &self,
        env_id: &str,
        job: &JobRecord,
    ) -> Result<Option<Job>, BackendError> {
        let res = self
            .ports
            .remote
            .call(
                env_id,
                job.app,
                JobsGet::NAME,
                json!(JobGetParams {
                    app: Some(job.app),
                    job_id: job.id.clone(),
                }),
            )
            .await;
        match res {
            Ok(value) => {
                let parsed: JobGetResult = serde_json::from_value(value).map_err(|error| {
                    BackendError::new(
                        ErrorCode::Internal,
                        format!("cannot decode runner jobs.get response: {error}"),
                    )
                })?;
                Ok(Some(parsed.job))
            }
            Err(error) if error.code == ErrorCode::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    async fn upload_and_start_on_runner(
        &self,
        job: &JobRecord,
        env_id: &str,
    ) -> Result<(), BackendError> {
        let runtime = self.require_runtime()?;
        let Some(manifest_str) = &job.transfer_manifest else {
            return Err(BackendError::new(
                ErrorCode::Internal,
                "origin job is missing its transfer manifest",
            ));
        };
        let manifest: OriginManifest = serde_json::from_str(manifest_str).map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot decode transfer manifest: {error}"),
            )
        })?;
        let spec = job.command.clone().unwrap_or_default();
        let commit = job.commit_sha.clone().ok_or_else(|| {
            BackendError::new(ErrorCode::Internal, "origin job is missing commit_sha")
        })?;

        let have_val = self
            .ports
            .remote
            .call(
                env_id,
                job.app,
                JobsSourceHave::NAME,
                json!(JobSourceHaveParams {
                    app: Some(job.app),
                    workspace_key: manifest.workspace_key.clone(),
                    purpose: JobPurpose::Job,
                }),
            )
            .await?;
        let have: JobSourceHaveResult = serde_json::from_value(have_val).map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot decode jobs.source.have: {error}"),
            )
        })?;

        let upload_dir = runtime.workspaces.upload_dir(&job.id);
        let snap = crate::snapshot::Snapshot {
            commit: commit.clone(),
            tree: String::new(),
            dirty: false,
            relative_cwd: job.rel_dir.clone(),
            repo_root: PathBuf::from(&manifest.checkout_root),
        };
        let bundled = bundle(&runtime.git, &snap, &job.id, &have.commits, &upload_dir).await?;

        let source_meta = bundled.as_ref().map(|b| TransferPartMeta {
            name: "bundle".to_owned(),
            bytes: b.bytes,
            sha256: b.sha256.clone(),
        });
        let include_metas: Vec<TransferPartMeta> = manifest
            .includes
            .iter()
            .map(|inc| TransferPartMeta {
                name: inc.name.clone(),
                bytes: inc.bytes,
                sha256: inc.sha256.clone(),
            })
            .collect();

        let start_val = self
            .ports
            .remote
            .call(
                env_id,
                job.app,
                JobsStart::NAME,
                json!(JobStartParams {
                    app: Some(job.app),
                    job_id: job.id.clone(),
                    purpose: JobPurpose::Job,
                    origin: job.origin_env.clone().unwrap_or_default(),
                    workspace_key: manifest.workspace_key.clone(),
                    title: job.title.clone(),
                    commit: Some(commit),
                    source: source_meta,
                    includes: include_metas,
                    collect: manifest.collect.clone(),
                    relative_cwd: job.rel_dir.clone(),
                    command: manifest.rewritten_argv.clone(),
                    env: spec.env,
                    locks: job.locks.clone(),
                    timeout_ms: job.timeout_ms,
                    max_wait_ms: job.max_wait_ms,
                    fresh: manifest.fresh,
                }),
            )
            .await?;
        let started: JobStartResult = serde_json::from_value(start_val).map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot decode jobs.start: {error}"),
            )
        })?;
        if !started.accepted {
            let outcome = started.job.outcome.unwrap_or(JobOutcome::Stopped {
                by: JobStopBy::User,
            });
            self.finish_origin_ended(job, env_id, outcome, Vec::new())
                .await?;
            return Ok(());
        }

        if let Some(bundle_file) = bundled {
            self.upload_part(env_id, job, "bundle", &bundle_file.path)
                .await?;
        }
        for inc in &manifest.includes {
            self.upload_part(env_id, job, &inc.name, Path::new(&inc.archive_path))
                .await?;
        }
        Ok(())
    }

    async fn upload_part(
        &self,
        env_id: &str,
        job: &JobRecord,
        part_name: &str,
        path: &Path,
    ) -> Result<(), BackendError> {
        let mut file = File::open(path).map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot open upload part {}: {error}", path.display()),
            )
        })?;
        let mut offset: u64 = 0;
        let mut buf = vec![0_u8; UPLOAD_CHUNK_BYTES];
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
            file.seek(SeekFrom::Start(offset)).map_err(|error| {
                BackendError::new(ErrorCode::Internal, format!("seek failed: {error}"))
            })?;
            let n = file.read(&mut buf).map_err(|error| {
                BackendError::new(ErrorCode::Internal, format!("read failed: {error}"))
            })?;
            if n == 0 && offset > 0 {
                break;
            }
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
                        bytes_base64: BASE64.encode(&buf[..n]),
                    }),
                )
                .await?;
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

    async fn mirror_active_remote(
        &self,
        local: &JobRecord,
        remote: &Job,
    ) -> Result<(), BackendError> {
        let now = self.clock.now_ms();
        let (updated, _) = self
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

    async fn stream_remote_log(&self, env_id: &str, job: &JobRecord) -> Result<(), BackendError> {
        let current = self
            .store
            .get(&job.id)
            .await?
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
        while let Some(item) = stream.next().await {
            let Ok(chunk) = serde_json::from_value::<JobLogChunk>(item) else {
                continue;
            };
            if let Ok(bytes) = BASE64.decode(&chunk.data_base64)
                && !bytes.is_empty()
                && let Some(log) = &log
                && let Ok(total) = log.append(&bytes)
            {
                let next_remote_offset = chunk.offset + bytes.len() as u64;
                let now = self.clock.now_ms();
                let _ = self
                    .store
                    .update_log_progress(&job.id, next_remote_offset, total, now)
                    .await;
                let live = self.live.lock().await;
                if let Some(tx) = live.log_notifiers.get(&job.id) {
                    let _ = tx.send(total);
                }
            }
            if chunk.eof {
                break;
            }
        }
        Ok(())
    }

    async fn drain_remote_log_once(&self, env_id: &str, job: &JobRecord) {
        let _ = self.stream_remote_log(env_id, job).await;
    }

    async fn finish_origin_ended(
        &self,
        job: &JobRecord,
        env_id: &str,
        outcome: JobOutcome,
        mut files: Vec<minicode_protocol::jobs::JobFileEntry>,
    ) -> Result<(), BackendError> {
        if files.is_empty()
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
        if !files.is_empty() {
            self.download_collected_files(env_id, job, &files).await?;
        }

        let now = self.clock.now_ms();
        let (updated, _) = self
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
        self.finalize_origin_post_end(&updated, env_id, outcome.clone())
            .await?;

        {
            let mut live = self.live.lock().await;
            if let Some(entry) = live.followers.get(&job.id) {
                let _ = entry.tx.send(JobFollowEvent::Ended { outcome });
                if entry.subscribers == 0 {
                    live.followers.remove(&job.id);
                }
            }
            if let Some(tx) = live.log_notifiers.get(&job.id) {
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
        let Some(files_dir) = self.job_files_dir(&job.id) else {
            return Ok(());
        };
        fs::create_dir_all(&files_dir).map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot create files directory: {error}"),
            )
        })?;
        for entry in files {
            let rel = validate_relative_path(&entry.path)?;
            let target = files_dir.join(&rel);
            if target.is_file() && sha256_file(&target).ok().as_deref() == Some(&entry.sha256) {
                continue;
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|error| {
                    BackendError::new(
                        ErrorCode::Internal,
                        format!("cannot create parent dir: {error}"),
                    )
                })?;
            }
            let tmp = target.with_extension("part");
            let mut file = OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&tmp)
                .map_err(|error| {
                    BackendError::new(ErrorCode::Internal, format!("cannot create file: {error}"))
                })?;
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
                if !bytes.is_empty() {
                    file.write_all(&bytes).map_err(|error| {
                        BackendError::new(
                            ErrorCode::Internal,
                            format!("cannot write collected file: {error}"),
                        )
                    })?;
                    offset += bytes.len() as u64;
                }
                if chunk.eof || bytes.is_empty() {
                    break;
                }
            }
            drop(file);
            let actual = sha256_file(&tmp)?;
            if actual != entry.sha256 {
                let _ = fs::remove_file(&tmp);
                return Err(BackendError::new(
                    ErrorCode::Internal,
                    format!(
                        "collected file {} digest mismatch: expected {}, got {}",
                        entry.path, entry.sha256, actual
                    ),
                ));
            }
            fs::rename(&tmp, &target).map_err(|error| {
                BackendError::new(ErrorCode::Internal, format!("rename failed: {error}"))
            })?;
        }
        Ok(())
    }

    async fn finalize_origin_post_end(
        &self,
        job: &JobRecord,
        env_id: &str,
        outcome: JobOutcome,
    ) -> Result<(), BackendError> {
        let now = self.clock.now_ms();
        if !job.delivered {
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
            let _ = self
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
                .await?;
            let pruned = self.store.mark_acknowledged(&job.id, now).await?;
            self.remove_pruned_artifacts(&pruned);
        }
        if let Some(rt) = &self.runtime {
            let _ = fs::remove_dir_all(rt.workspaces.upload_dir(&job.id));
        }
        Ok(())
    }
}

enum OriginProgress {
    Complete,
    Continue,
    Wait,
}

fn is_fatal_remote_error(error: &BackendError) -> bool {
    matches!(
        error.code,
        ErrorCode::BadRequest
            | ErrorCode::Forbidden
            | ErrorCode::Conflict
            | ErrorCode::LimitExceeded
            | ErrorCode::Unsupported
    )
}

async fn wait_or_link_change(rx: &mut Option<tokio::sync::watch::Receiver<()>>, delay: Duration) {
    match rx {
        Some(watch_rx) => {
            tokio::select! {
                _ = tokio::time::sleep(delay) => {}
                _ = watch_rx.changed() => {}
            }
        }
        None => tokio::time::sleep(delay).await,
    }
}
