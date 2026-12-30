mod files;
mod follow;
#[cfg(test)]
mod tests;

pub(crate) use self::follow::is_log_complete;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::testing;
use minicode_protocol::Method;
use minicode_protocol::jobs::{
    JOBS_CAPABILITY, Job, JobAckParams, JobFollowEvent, JobGetParams, JobGetResult, JobOutcome,
    JobPurpose, JobRole, JobSourceHaveParams, JobSourceHaveResult, JobStartParams, JobStartResult,
    JobStatus, JobStopBy, JobStopParams, JobSubmitParams, JobSubmitResult, JobsAck, JobsGet,
    JobsSourceHave, JobsStart, JobsStop, TransferPartMeta,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::Notify;

use self::follow::{
    LOG_STILL_ARRIVING_WARNING, LogDrainResult, RunnerTiming, classify_transfer_error,
    pause_if_armed, wait_for_wake_or_link,
};
use crate::arguments::{prepare_includes, rewrite_arguments, validate_env, workspace_key};
use crate::files::validate_collect_patterns;
use crate::runner::WORKSPACE_PLACEHOLDER;
use crate::service::{Caller, JobsService};
use crate::snapshot::{bundle, snapshot};
use crate::store::{InsertOutcome, JobRecord, JobState, NewJob, normalize_locks};

const ORIGIN_POLL_INTERVAL: Duration = Duration::from_secs(2);
const ORIGIN_RETRY_BACKOFF: Duration = Duration::from_secs(2);
const ORIGIN_LOG_FLUSH_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OriginManifest {
    workspace_key: String,
    checkout_root: String,
    rewritten_argv: Vec<String>,
    includes: Vec<OriginIncludeRef>,
    collect: Vec<String>,
    fresh: bool,
    started_on_runner: bool,
    #[serde(default)]
    bundle_built: bool,
    #[serde(default)]
    bundle_path: Option<String>,
    #[serde(default)]
    bundle_bytes: Option<u64>,
    #[serde(default)]
    bundle_sha256: Option<String>,
    #[serde(default)]
    forced_full_bundle: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OriginIncludeRef {
    name: String,
    archive_path: String,
    bytes: u64,
    sha256: String,
}

enum RemoteLookup {
    Found(Box<Job>, Vec<String>),
    NotFound,
    MachineRemoved,
}

pub(super) enum OriginStepError {
    FatalTransfer(BackendError),
    Lost(String),
    Transient(BackendError),
    Shutdown,
}

impl From<BackendError> for OriginStepError {
    fn from(error: BackendError) -> OriginStepError {
        OriginStepError::Transient(error)
    }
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
        if self
            .ports
            .sessions
            .is_remote_child(app, &session_id)
            .await?
        {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "a remote child session cannot start remote jobs on another machine; run jobs locally here",
            )
            .with_reason("remote_child"));
        }
        if !self.ports.sessions.is_full_access(app, &session_id).await? {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "remote jobs require a session in full-access mode",
            )
            .with_reason("needs_full_access"));
        }

        let locks = normalize_locks(params.locks.clone());
        let fingerprint = crate::service::follow::submit_fingerprint(&params, &locks);
        if let Some(existing) = self.store.get(&params.job_id).await? {
            if existing.request_fingerprint == fingerprint
                && existing.app == app
                && existing.session_id.as_deref() == Some(session_id.as_str())
            {
                if existing.state.status().is_active() {
                    self.spawn_origin_driver(existing.id.clone()).await;
                }
                return Ok(JobSubmitResult {
                    job: existing.to_wire(None),
                    admitted: false,
                    position: None,
                    ahead: 0,
                    idle_machines: Vec::new(),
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
        if spec.keep_remote && spec.collect.is_empty() {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "--keep-remote requires at least one --collect pattern",
            ));
        }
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
        let cleanup_staging = |dir: PathBuf| {
            let _ = fs::remove_dir_all(dir);
        };

        let inc_list = spec.include.clone();
        let checkout_root = project.checkout_root.clone();
        let home_clone = home.clone();
        let staging_clone = staging_dir.clone();
        let prepared_includes = match tokio::task::spawn_blocking(move || {
            prepare_includes(
                &inc_list,
                &checkout_root,
                home_clone.as_deref(),
                &temp_dir,
                &staging_clone,
            )
        })
        .await
        .map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("include packing failed: {error}"),
            )
        })
        .and_then(|res| res)
        {
            Ok(includes) => includes,
            Err(error) => {
                cleanup_staging(staging_dir);
                return Err(error);
            }
        };

        let rewritten_argv = match rewrite_arguments(
            &spec.argv,
            &project.checkout_root,
            Path::new(&params.cwd),
            &prepared_includes,
            home.as_deref(),
            WORKSPACE_PLACEHOLDER,
        ) {
            Ok(argv) => argv,
            Err(error) => {
                cleanup_staging(staging_dir);
                return Err(error);
            }
        };

        let snap = match snapshot(&runtime.git, Path::new(&params.cwd), &params.job_id).await {
            Ok(snap) => snap,
            Err(error) => {
                cleanup_staging(staging_dir);
                return Err(error);
            }
        };
        let origin_env = self.ports.remote.local_environment_id();
        let ws_key = workspace_key(&origin_env, &project.id);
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
            bundle_built: false,
            bundle_path: None,
            bundle_bytes: None,
            bundle_sha256: None,
            forced_full_bundle: false,
        };
        let manifest_json = serde_json::to_string(&manifest).map_err(|error| {
            cleanup_staging(staging_dir.clone());
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot encode transfer manifest: {error}"),
            )
        })?;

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
            transfer_manifest: Some(manifest_json),
            detached: spec.detach,
            acknowledged: false,
            delivered: !spec.detach,
            request_fingerprint: fingerprint,
            created_at: now,
        };
        let record = match self.store.insert_or_match(new_job).await {
            Ok(InsertOutcome::Inserted(row) | InsertOutcome::Existing(row)) => row,
            Err(error) => {
                cleanup_staging(staging_dir);
                return Err(error);
            }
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
        let wake = {
            let mut live = self.live.lock().await;
            if !live.origin_tasks.insert(job_id.clone()) {
                if let Some(existing) = live.origin_wakes.get(&job_id) {
                    existing.notify_one();
                }
                return;
            }
            let wake = Arc::new(Notify::new());
            live.origin_wakes.insert(job_id.clone(), Arc::clone(&wake));
            wake
        };
        let service = self.clone();
        tokio::spawn(async move {
            service.drive_origin_job(&job_id, wake).await;
            let mut live = service.live.lock().await;
            live.origin_tasks.remove(&job_id);
            live.origin_wakes.remove(&job_id);
        });
    }

    async fn drive_origin_job(&self, job_id: &str, wake: Arc<Notify>) {
        let mut link_rx = self.ports.remote.on_link_change();
        loop {
            let Ok(Some(job)) = self.store.get(job_id).await else {
                return;
            };
            if job.role != JobRole::Origin {
                return;
            }
            if matches!(job.state, JobState::Ended { .. }) && job.acknowledged && job.delivered {
                self.cleanup_origin_staging(job_id);
                return;
            }
            let Some(env_id) = job.machine_id.clone() else {
                return;
            };

            let step_result = self
                .step_origin_job(&job, &env_id, &wake, &mut link_rx)
                .await;
            match step_result {
                Ok(OriginProgress::Complete) | Err(OriginStepError::Shutdown) => return,
                Ok(OriginProgress::Continue) => continue,
                Err(OriginStepError::FatalTransfer(error)) => {
                    let outcome = JobOutcome::NotStarted {
                        message: error.message,
                    };
                    if self
                        .finish_origin_ended(
                            &job,
                            &env_id,
                            outcome,
                            Vec::new(),
                            Vec::new(),
                            RunnerTiming::default(),
                            true,
                            true,
                        )
                        .await
                        .is_ok()
                    {
                        return;
                    }
                    if !wait_for_wake_or_link(&wake, &mut link_rx, ORIGIN_RETRY_BACKOFF).await {
                        return;
                    }
                }
                Err(OriginStepError::Lost(message)) => {
                    let outcome = JobOutcome::Lost { message };
                    if self
                        .finish_origin_ended(
                            &job,
                            &env_id,
                            outcome,
                            Vec::new(),
                            Vec::new(),
                            RunnerTiming::default(),
                            true,
                            true,
                        )
                        .await
                        .is_ok()
                    {
                        return;
                    }
                    if !wait_for_wake_or_link(&wake, &mut link_rx, ORIGIN_RETRY_BACKOFF).await {
                        return;
                    }
                }
                Err(OriginStepError::Transient(error)) => {
                    if error.reason.as_deref() == Some("update_reserved") {
                        let live = self.live.lock().await;
                        if let Some(entry) = live.followers.get(&job.id) {
                            let _ = entry.tx.send(JobFollowEvent::Queued {
                                position: 1,
                                ahead: 0,
                                idle_machines: Vec::new(),
                                wait_reason: Some(error.message),
                            });
                        }
                    }
                    if !wait_for_wake_or_link(&wake, &mut link_rx, ORIGIN_RETRY_BACKOFF).await {
                        return;
                    }
                }
            }
        }
    }

    fn cleanup_origin_staging(&self, job_id: &str) {
        let Some(rt) = &self.runtime else {
            return;
        };
        let upload_dir = rt.workspaces.upload_dir(job_id);
        let tmp_dir = rt.workspaces.tmp_dir(job_id);
        tokio::task::spawn_blocking(move || {
            let _ = fs::remove_dir_all(upload_dir);
            let _ = fs::remove_dir_all(tmp_dir);
        });
    }

    async fn forward_origin_stop_if_needed(
        &self,
        job_id: &str,
        app: minicode_protocol::AppId,
        env_id: &str,
    ) -> Result<(), OriginStepError> {
        let Some(current) = self.store.get(job_id).await? else {
            return Ok(());
        };
        if let Some(by) = current.stop_requested
            && !matches!(current.state, JobState::Ended { .. })
        {
            match self
                .ports
                .remote
                .call(
                    env_id,
                    app,
                    JobsStop::NAME,
                    json!(JobStopParams {
                        app: Some(app),
                        job_id: job_id.to_owned(),
                        by: Some(by),
                    }),
                )
                .await
            {
                Ok(_) => {}
                Err(error)
                    if error.code == ErrorCode::NotFound
                        && error.reason.as_deref() == Some("unknown_environment") =>
                {
                    return Err(OriginStepError::Lost(
                        "remote machine was removed before the job finished".to_owned(),
                    ));
                }
                Err(error) => return Err(OriginStepError::Transient(error)),
            }
        }
        Ok(())
    }

    async fn step_origin_job(
        &self,
        job: &JobRecord,
        env_id: &str,
        wake: &Arc<Notify>,
        link_rx: &mut Option<tokio::sync::watch::Receiver<()>>,
    ) -> Result<OriginProgress, OriginStepError> {
        self.forward_origin_stop_if_needed(&job.id, job.app, env_id)
            .await?;

        if let JobState::Ended { outcome, .. } = &job.state {
            self.finalize_origin_post_end(job, env_id, outcome.clone(), false, false)
                .await?;
            return Ok(OriginProgress::Complete);
        }

        let remote_state = self.fetch_remote_job(env_id, job).await?;
        match remote_state {
            RemoteLookup::MachineRemoved => {
                return Err(OriginStepError::Lost(
                    "remote machine was removed before the job finished".to_owned(),
                ));
            }
            RemoteLookup::Found(remote_job, mut runner_warnings)
                if remote_job.status == JobStatus::Ended =>
            {
                pause_if_armed("jobs.origin.before_result_read").await;
                let log_complete = match self.drain_remote_log_once(env_id, job).await? {
                    LogDrainResult::Eof => true,
                    LogDrainResult::Gone(why) => {
                        runner_warnings.push(format!("remote log incomplete: {why}"));
                        true
                    }
                    LogDrainResult::TimedOut => {
                        runner_warnings.push(LOG_STILL_ARRIVING_WARNING.to_owned());
                        false
                    }
                    LogDrainResult::Cut => {
                        return Err(OriginStepError::Transient(BackendError::new(
                            ErrorCode::Unavailable,
                            "remote log stream closed before EOF",
                        )));
                    }
                };
                let timing = RunnerTiming::from(remote_job.as_ref());
                let outcome = remote_job.outcome.unwrap_or_else(|| JobOutcome::Lost {
                    message: "runner ended job without an outcome".to_owned(),
                });
                self.finish_origin_ended(
                    job,
                    env_id,
                    outcome,
                    remote_job.files,
                    runner_warnings,
                    timing,
                    false,
                    log_complete,
                )
                .await?;
                return Ok(if log_complete {
                    OriginProgress::Complete
                } else {
                    OriginProgress::Continue
                });
            }
            RemoteLookup::Found(remote_job, _) if remote_job.status != JobStatus::Preparing => {
                self.mirror_active_remote(job, &remote_job).await?;
                self.follow_active_remote(env_id, job, wake, link_rx)
                    .await?;
                return Ok(OriginProgress::Continue);
            }
            RemoteLookup::NotFound => {
                let already_seen = job.state.queued_at().is_some()
                    || job.state.started_at().is_some()
                    || job
                        .transfer_manifest
                        .as_deref()
                        .and_then(|raw| serde_json::from_str::<OriginManifest>(raw).ok())
                        .is_some_and(|m| m.started_on_runner);
                if already_seen {
                    return Err(OriginStepError::Lost(
                        "runner no longer has this job".to_owned(),
                    ));
                }
            }
            RemoteLookup::Found(_, _) => {}
        }

        self.upload_and_start_on_runner(job, env_id).await?;
        Ok(OriginProgress::Continue)
    }

    async fn fetch_remote_job(
        &self,
        env_id: &str,
        job: &JobRecord,
    ) -> Result<RemoteLookup, BackendError> {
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
                Ok(RemoteLookup::Found(
                    Box::new(parsed.job),
                    parsed.file_warnings,
                ))
            }
            Err(error)
                if error.code == ErrorCode::NotFound
                    && error.reason.as_deref() == Some("unknown_environment") =>
            {
                Ok(RemoteLookup::MachineRemoved)
            }
            Err(error) if error.code == ErrorCode::NotFound => Ok(RemoteLookup::NotFound),
            Err(error) => Err(error),
        }
    }

    async fn upload_and_start_on_runner(
        &self,
        job: &JobRecord,
        env_id: &str,
    ) -> Result<(), OriginStepError> {
        let runtime = self.require_runtime()?;
        let Some(manifest_str) = &job.transfer_manifest else {
            return Err(OriginStepError::FatalTransfer(BackendError::new(
                ErrorCode::Internal,
                "origin job is missing its transfer manifest",
            )));
        };
        let mut manifest: OriginManifest = serde_json::from_str(manifest_str).map_err(|error| {
            OriginStepError::FatalTransfer(BackendError::new(
                ErrorCode::Internal,
                format!("cannot decode transfer manifest: {error}"),
            ))
        })?;
        let spec = job.command.clone().unwrap_or_default();
        let commit = job.commit_sha.clone().ok_or_else(|| {
            OriginStepError::FatalTransfer(BackendError::new(
                ErrorCode::Internal,
                "origin job is missing commit_sha",
            ))
        })?;

        let source_meta = if manifest.bundle_built {
            match (
                &manifest.bundle_path,
                manifest.bundle_bytes,
                &manifest.bundle_sha256,
            ) {
                (Some(path), Some(bytes), Some(sha256)) if Path::new(path).is_file() => {
                    Some(TransferPartMeta {
                        name: "bundle".to_owned(),
                        bytes,
                        sha256: sha256.clone(),
                    })
                }
                (Some(_), _, _) => {
                    manifest.bundle_built = false;
                    manifest.bundle_path = None;
                    manifest.bundle_bytes = None;
                    manifest.bundle_sha256 = None;
                    None
                }
                _ => None,
            }
        } else {
            None
        };

        let source_meta = if !manifest.bundle_built {
            let have_commits = if manifest.forced_full_bundle {
                Vec::new()
            } else {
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
                    .await
                    .map_err(classify_transfer_error)?;
                let have: JobSourceHaveResult =
                    serde_json::from_value(have_val).map_err(|error| {
                        BackendError::new(
                            ErrorCode::Internal,
                            format!("cannot decode jobs.source.have: {error}"),
                        )
                    })?;
                have.commits
            };

            let upload_dir = runtime.workspaces.upload_dir(&job.id);
            let snap = crate::snapshot::Snapshot {
                commit: commit.clone(),
                tree: String::new(),
                dirty: false,
                relative_cwd: job.rel_dir.clone(),
                repo_root: PathBuf::from(&manifest.checkout_root),
            };
            let bundled = bundle(&runtime.git, &snap, &job.id, &have_commits, &upload_dir)
                .await
                .map_err(OriginStepError::FatalTransfer)?;

            manifest.bundle_built = true;
            if let Some(b) = &bundled {
                manifest.bundle_path = Some(b.path.display().to_string());
                manifest.bundle_bytes = Some(b.bytes);
                manifest.bundle_sha256 = Some(b.sha256.clone());
            } else {
                manifest.bundle_path = None;
                manifest.bundle_bytes = None;
                manifest.bundle_sha256 = None;
            }
            if let Ok(encoded) = serde_json::to_string(&manifest) {
                let now = self.clock.now_ms();
                let _ = self
                    .store
                    .update_transfer_progress(&job.id, Some(encoded), job.transfer_offset, now)
                    .await;
            }
            bundled.map(|b| TransferPartMeta {
                name: "bundle".to_owned(),
                bytes: b.bytes,
                sha256: b.sha256,
            })
        } else {
            source_meta
        };

        for inc in &manifest.includes {
            if !Path::new(&inc.archive_path).is_file() {
                return Err(OriginStepError::FatalTransfer(BackendError::new(
                    ErrorCode::Internal,
                    format!(
                        "staged include archive {} is missing on origin",
                        inc.archive_path
                    ),
                )));
            }
        }
        let include_metas: Vec<TransferPartMeta> = manifest
            .includes
            .iter()
            .map(|inc| TransferPartMeta {
                name: inc.name.clone(),
                bytes: inc.bytes,
                sha256: inc.sha256.clone(),
            })
            .collect();

        pause_if_armed("jobs.origin.before_start").await;
        let skipped_bundle = source_meta.is_none();
        let start_res = self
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
            .await;
        let start_val = match start_res {
            Ok(val) => val,
            Err(error)
                if skipped_bundle
                    && !manifest.forced_full_bundle
                    && error.reason.as_deref() == Some("missing_commit") =>
            {
                manifest.forced_full_bundle = true;
                manifest.bundle_built = false;
                if let Ok(encoded) = serde_json::to_string(&manifest) {
                    let now = self.clock.now_ms();
                    let _ = self
                        .store
                        .update_transfer_progress(&job.id, Some(encoded), job.transfer_offset, now)
                        .await;
                }
                return Ok(());
            }
            Err(error) => return Err(classify_transfer_error(error)),
        };
        let started: JobStartResult = serde_json::from_value(start_val).map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot decode jobs.start: {error}"),
            )
        })?;
        if testing::fault("jobs.origin.drop_start_answer") {
            static DROPPED_ONCE: AtomicBool = AtomicBool::new(false);
            if !DROPPED_ONCE.swap(true, Ordering::SeqCst) {
                return Err(OriginStepError::Transient(BackendError::new(
                    ErrorCode::Unavailable,
                    "simulated lost jobs.start answer",
                )));
            }
        }
        if !started.accepted {
            let timing = RunnerTiming::from(&started.job);
            let outcome = started.job.outcome.unwrap_or(JobOutcome::Stopped {
                by: JobStopBy::User,
            });
            self.finish_origin_ended(
                job,
                env_id,
                outcome,
                Vec::new(),
                Vec::new(),
                timing,
                false,
                true,
            )
            .await?;
            return Ok(());
        }

        pause_if_armed("jobs.origin.after_start").await;

        if started.job.status != JobStatus::Preparing {
            if !manifest.started_on_runner {
                manifest.started_on_runner = true;
                if let Ok(encoded) = serde_json::to_string(&manifest) {
                    let now = self.clock.now_ms();
                    let _ = self
                        .store
                        .update_transfer_progress(&job.id, Some(encoded), job.transfer_offset, now)
                        .await;
                }
            }
            return Ok(());
        }

        let put_result: Result<(), OriginStepError> = async {
            if let Some(bundle_path) = &manifest.bundle_path {
                self.upload_part(
                    env_id,
                    job,
                    "bundle",
                    Path::new(bundle_path),
                    manifest.bundle_bytes.unwrap_or(0),
                )
                .await?;
            }
            for inc in &manifest.includes {
                self.upload_part(
                    env_id,
                    job,
                    &inc.name,
                    Path::new(&inc.archive_path),
                    inc.bytes,
                )
                .await?;
            }
            Ok(())
        }
        .await;

        if let Err(OriginStepError::FatalTransfer(error)) = put_result {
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
                        by: Some(JobStopBy::User),
                    }),
                )
                .await;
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
                .await;
            return Err(OriginStepError::FatalTransfer(error));
        }
        put_result?;

        manifest.started_on_runner = true;
        if let Ok(encoded) = serde_json::to_string(&manifest) {
            let now = self.clock.now_ms();
            let _ = self
                .store
                .update_transfer_progress(&job.id, Some(encoded), job.transfer_offset, now)
                .await;
        }
        Ok(())
    }
}

enum OriginProgress {
    Complete,
    Continue,
}
