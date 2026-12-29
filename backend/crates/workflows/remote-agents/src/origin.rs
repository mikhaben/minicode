pub(crate) mod follow;

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use minicode_jobs::arguments::workspace_key;
use minicode_jobs::policy::UPLOAD_CHUNK_BYTES;
use minicode_jobs::snapshot::{bundle, snapshot};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::jobs::TransferPartMeta;
use minicode_protocol::remote_agents::{
    REMOTE_AGENTS_CAPABILITY, RemoteAgentPreflightParams, RemoteAgentPreflightResult,
    RemoteAgentPrepareParams, RemoteAgentPrepareResult, RemoteAgentSourceHaveParams,
    RemoteAgentSourceHaveResult, RemoteAgentSourcePutParams, RemoteAgentSourcePutResult,
    RemoteChildState,
};
use minicode_protocol::sessions::{
    Actor, AgentMessage, AgentMessageKind, AgentMessageStatus, Block, HostSession, RuntimeMode,
    SessionSync, SessionTopic, SessionTopicParams, SessionView,
};
use minicode_protocol::{AppId, HarnessId, Method, Topic};
use serde_json::{Value, json};
use tokio::sync::Notify;
use uuid::Uuid;

use crate::changes::{pin_origin_start_ref, short_id};
use crate::service::RemoteAgentsService;
use crate::store::LinkRecord;

const DRIVER_RETRY_BACKOFF: Duration = Duration::from_secs(2);

#[derive(Debug, Clone)]
pub struct StartRemoteChildRequest {
    pub app: AppId,
    pub parent_session_id: String,
    pub project_id: String,
    pub checkout_root: PathBuf,
    pub repository_key: Option<String>,
    pub machine: String,
    pub title: String,
    pub prompt: String,
    pub harness: HarnessId,
    pub model: Option<String>,
    pub model_settings: BTreeMap<String, String>,
    pub runtime_mode: RuntimeMode,
    pub caller_is_remote_child: bool,
}

#[derive(Debug, Clone)]
pub struct StartRemoteChildReply {
    pub child_id: String,
    pub machine_name: String,
    pub harness: HarnessId,
    pub model: String,
}

pub(super) enum DriverStepError {
    Fatal(BackendError),
    Transient(BackendError),
    Shutdown,
}

impl From<BackendError> for DriverStepError {
    fn from(error: BackendError) -> DriverStepError {
        DriverStepError::Transient(error)
    }
}

impl RemoteAgentsService {
    pub async fn start_remote_child(
        &self,
        req: StartRemoteChildRequest,
    ) -> Result<StartRemoteChildReply, BackendError> {
        if req.caller_is_remote_child {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "a remote child session cannot start subagents on another machine",
            )
            .with_reason("remote_child"));
        }
        if req.runtime_mode != RuntimeMode::FullAccess {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "starting a subagent on another machine requires a full-access session",
            )
            .with_reason("needs_full_access"));
        }

        let machine = self.remote.resolve_machine(&req.machine).await?;
        let allowed = self
            .project_access
            .is_machine_allowed(&req.project_id, &machine.environment_id)
            .await?;
        if !allowed {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                format!(
                    "this project does not allow remote agents on {}; enable it in Settings > Machines",
                    machine.name
                ),
            )
            .with_reason("project_not_allowed"));
        }
        if !machine.connected {
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                format!("remote machine {} is offline", machine.name),
            )
            .with_reason("environment_offline"));
        }
        if !machine
            .capabilities
            .iter()
            .any(|cap| cap == REMOTE_AGENTS_CAPABILITY)
        {
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                format!(
                    "remote machine {} does not support remote subagents; update Minicode there",
                    machine.name
                ),
            )
            .with_reason("remote_agents_unsupported"));
        }

        let origin_env = self.remote.local_environment_id();
        let ws_key = workspace_key(&origin_env, &req.project_id);

        let preflight_val = self
            .remote
            .call(
                &machine.environment_id,
                req.app,
                minicode_protocol::remote_agents::RemoteAgentsPreflight::NAME,
                json!(RemoteAgentPreflightParams {
                    app: Some(req.app),
                    workspace_key: ws_key.clone(),
                    harness: req.harness,
                    model: req.model.clone(),
                    bundle_bytes: None,
                }),
            )
            .await?;
        let preflight: RemoteAgentPreflightResult =
            serde_json::from_value(preflight_val).map_err(|error| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("cannot decode remoteAgents.preflight: {error}"),
                )
            })?;

        let child_id = Uuid::now_v7().to_string();
        let snap = snapshot(&self.git, &req.checkout_root, &format!("agent-{child_id}")).await?;
        pin_origin_start_ref(&self.git, &req.checkout_root, &child_id, &snap.commit).await?;

        let now = self.clock.now_ms();
        let link = LinkRecord {
            child_id: child_id.clone(),
            app: req.app,
            parent_session_id: req.parent_session_id,
            origin_env,
            remote_env: machine.environment_id,
            machine_name: machine.name.clone(),
            remote_session_id: None,
            project_id: req.project_id,
            checkout_root: req.checkout_root.display().to_string(),
            workspace_key: ws_key,
            repository_key: req.repository_key,
            title: req.title,
            prompt: req.prompt,
            harness: req.harness,
            model: preflight.resolved_model.clone(),
            model_settings: req.model_settings,
            runtime_mode: req.runtime_mode,
            start_commit: snap.commit,
            dirty_start: snap.dirty,
            bundle_path: None,
            bundle_bytes: None,
            bundle_sha256: None,
            last_observed_turn: None,
            last_returned_commit: None,
            return_branch: None,
            return_branch_tip: None,
            pending_branch_name: None,
            state: RemoteChildState::Preparing,
            last_error: None,
            last_seen_at: Some(now),
            archive_force: false,
            archive_caller_is_user: false,
            created_at: now,
            updated_at: now,
        };
        self.store.insert_link(link).await?;
        self.publish_links(req.app).await;
        self.spawn_or_wake_driver(child_id.clone()).await;

        Ok(StartRemoteChildReply {
            child_id,
            machine_name: machine.name,
            harness: req.harness,
            model: preflight.resolved_model,
        })
    }

    pub async fn require_visible_link(
        &self,
        app: AppId,
        caller_session_id: &str,
        operator_mode: bool,
        child_id: &str,
    ) -> Result<LinkRecord, BackendError> {
        let Some(link) = self.store.get_link(child_id).await? else {
            return Err(BackendError::new(
                ErrorCode::NotFound,
                format!("remote child {child_id} was not found"),
            ));
        };
        if link.app != app {
            return Err(BackendError::new(
                ErrorCode::NotFound,
                format!("remote child {child_id} was not found"),
            ));
        }
        if !operator_mode && link.parent_session_id != caller_session_id {
            return Err(BackendError::new(
                ErrorCode::NotFound,
                format!("remote child {child_id} was not found"),
            ));
        }
        Ok(link)
    }

    pub async fn send_to_remote_child(
        &self,
        app: AppId,
        caller_session_id: &str,
        operator_mode: bool,
        child_id: &str,
        command_id: &str,
        prompt: &str,
        steer: bool,
    ) -> Result<Value, BackendError> {
        let link = self
            .require_visible_link(app, caller_session_id, operator_mode, child_id)
            .await?;
        if matches!(
            link.state,
            RemoteChildState::Archived | RemoteChildState::Archiving
        ) {
            return Err(
                BackendError::new(ErrorCode::Conflict, "remote child is archived")
                    .with_reason("session_archived"),
            );
        }
        let now = self.clock.now_ms();
        self.store
            .enqueue_send(child_id, command_id, prompt, steer, now)
            .await?;
        self.spawn_or_wake_driver(child_id.to_owned()).await;
        Ok(json!({
            "sessionId": child_id,
            "machine": link.machine_name,
            "submitted": true,
            "steered": steer,
            "next": "Message stored for the remote child; its outcome arrives automatically when the turn settles.",
        }))
    }

    pub async fn stop_remote_child(
        &self,
        app: AppId,
        caller_session_id: &str,
        operator_mode: bool,
        child_id: &str,
        command_id: &str,
    ) -> Result<Value, BackendError> {
        let link = self
            .require_visible_link(app, caller_session_id, operator_mode, child_id)
            .await?;
        let now = self.clock.now_ms();
        let target_turn = link.last_observed_turn.clone();
        self.store
            .enqueue_stop(child_id, command_id, target_turn, now)
            .await?;
        self.spawn_or_wake_driver(child_id.to_owned()).await;
        Ok(json!({
            "sessionId": child_id,
            "machine": link.machine_name,
            "stopped": true,
        }))
    }

    pub async fn archive_remote_child(
        &self,
        app: AppId,
        caller_session_id: &str,
        operator_mode: bool,
        child_id: &str,
        force: bool,
        caller_is_user: bool,
    ) -> Result<Value, BackendError> {
        let link = self
            .require_visible_link(app, caller_session_id, operator_mode, child_id)
            .await?;
        let allow_force = force && caller_is_user;
        if link.is_working() && !allow_force {
            return Err(BackendError::new(
                ErrorCode::Conflict,
                "remote child is still working; stop it first",
            )
            .with_reason("session_working"));
        }
        let now = self.clock.now_ms();
        self.store
            .request_archive(child_id, allow_force, caller_is_user, now)
            .await?;
        self.publish_links(app).await;
        self.spawn_or_wake_driver(child_id.to_owned()).await;
        Ok(json!({
            "sessionId": child_id,
            "machine": link.machine_name,
            "archived": true,
            "affected": 0,
            "pausedAutomations": [],
        }))
    }

    pub async fn read_remote_child(
        &self,
        app: AppId,
        caller_session_id: &str,
        operator_mode: bool,
        child_id: &str,
        limit: usize,
        max_chars: usize,
    ) -> Result<Value, BackendError> {
        let link = self
            .require_visible_link(app, caller_session_id, operator_mode, child_id)
            .await?;
        let Some(remote_sid) = &link.remote_session_id else {
            return Ok(json!({
                "sessionId": link.child_id,
                "machine": link.machine_name,
                "turns": [],
            }));
        };
        let mut stream = self
            .remote
            .subscribe(
                &link.remote_env,
                link.app,
                SessionTopic::NAME,
                json!(SessionTopicParams {
                    app: Some(link.app),
                    session_id: remote_sid.clone(),
                    view: SessionView::Full,
                    window: None,
                }),
            )
            .await?;
        use futures::StreamExt;
        let first = tokio::time::timeout(Duration::from_secs(5), stream.next())
            .await
            .map_err(|_| {
                BackendError::new(
                    ErrorCode::Timeout,
                    format!("timed out reading remote child on {}", link.machine_name),
                )
            })?
            .ok_or_else(|| {
                BackendError::new(
                    ErrorCode::Unavailable,
                    format!(
                        "remote machine {} disconnected while reading",
                        link.machine_name
                    ),
                )
            })?;
        let sync: SessionSync = serde_json::from_value(first).map_err(|e| {
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot decode remote session: {e}"),
            )
        })?;
        let host = match sync {
            SessionSync::Snapshot { value, .. } => value,
            _ => {
                return Err(BackendError::new(
                    ErrorCode::Internal,
                    "expected snapshot from remote session topic",
                ));
            }
        };
        Ok(format_turns(&link, &host, limit, max_chars))
    }

    pub fn describe_link(link: &LinkRecord) -> Value {
        let (work_state, work_reason, next_action) = match link.state {
            RemoteChildState::Preparing => (
                "working",
                "preparing_remote_child",
                "Uploading snapshot and starting child on the remote machine; do not poll.",
            ),
            RemoteChildState::Running => (
                "working",
                "running_turn",
                "Wait for the remote child turn to settle; outcome and branch arrive automatically.",
            ),
            RemoteChildState::Offline => (
                "working",
                "machine_offline",
                "Remote machine is offline; child still counts as working until the link returns.",
            ),
            RemoteChildState::WaitingForUser => (
                "waiting_for_input",
                "pending_interaction",
                "Remote child is waiting for the user on that machine.",
            ),
            RemoteChildState::Idle => (
                "idle",
                "settled",
                "Send a follow-up with sessions send, or archive when done.",
            ),
            RemoteChildState::Stopped => (
                "stopped",
                "stopped_by_agent",
                "Stopped; send a follow-up if more work is needed.",
            ),
            RemoteChildState::Failed => (
                "idle",
                "last_turn_failed",
                "Inspect the failure before retrying.",
            ),
            RemoteChildState::Archiving => (
                "working",
                "archiving",
                "Finishing return of changes and archiving on the remote machine.",
            ),
            RemoteChildState::Archived | RemoteChildState::Unknown => {
                ("idle", "archived", "Session is archived.")
            }
        };
        let mut out = json!({
            "sessionId": link.child_id,
            "name": link.title,
            "machine": link.machine_name,
            "remoteEnvironmentId": link.remote_env,
            "remoteSessionId": link.remote_session_id,
            "harness": link.harness,
            "model": link.model,
            "state": work_state,
            "workState": work_state,
            "workReason": work_reason,
            "nextAction": next_action,
            "parentId": link.parent_session_id,
            "startCommit": link.start_commit,
            "lastSeen": link.last_seen_at,
            "returnBranch": link.return_branch,
            "archived": link.state == RemoteChildState::Archived,
        });
        if let Some(err) = &link.last_error {
            out["lastError"] = json!(err);
        }
        out
    }

    pub(crate) async fn resume_origin_drivers(&self) {
        if let Ok(active) = self.store.list_active_links().await {
            for link in active {
                if link.state != RemoteChildState::Idle
                    || !self
                        .store
                        .pending_outbox(&link.child_id)
                        .await
                        .unwrap_or_default()
                        .is_empty()
                {
                    self.spawn_or_wake_driver(link.child_id).await;
                }
            }
        }
    }

    pub(crate) async fn spawn_or_wake_driver(&self, child_id: String) {
        let wake = {
            let mut live = self.live.lock().await;
            if !live.drivers.insert(child_id.clone()) {
                if let Some(existing) = live.wakes.get(&child_id) {
                    existing.notify_one();
                }
                return;
            }
            let wake = Arc::new(Notify::new());
            live.wakes.insert(child_id.clone(), Arc::clone(&wake));
            wake
        };
        let service = self.clone();
        tokio::spawn(async move {
            service.drive_child(&child_id, wake).await;
            let mut live = service.live.lock().await;
            live.drivers.remove(&child_id);
            live.wakes.remove(&child_id);
        });
    }

    async fn drive_child(&self, child_id: &str, wake: Arc<Notify>) {
        let mut link_rx = self.remote.on_link_change();
        loop {
            let Ok(Some(link)) = self.store.get_link(child_id).await else {
                return;
            };
            if link.state == RemoteChildState::Archived {
                return;
            }
            let step = match link.state {
                RemoteChildState::Preparing => self.step_prepare_child(&link).await,
                RemoteChildState::Archiving => self.step_archive_child(&link).await,
                _ => self.step_follow_child(&link, &wake, &mut link_rx).await,
            };
            match step {
                Ok(follow::DriverProgress::Done) | Err(DriverStepError::Shutdown) => return,
                Ok(follow::DriverProgress::Continue) => continue,
                Ok(follow::DriverProgress::Idle) => {
                    let has_outbox = !self
                        .store
                        .pending_outbox(child_id)
                        .await
                        .unwrap_or_default()
                        .is_empty();
                    if has_outbox {
                        continue;
                    }
                    if !follow::wait_wake_or_link(&wake, &mut link_rx, Duration::from_secs(30))
                        .await
                    {
                        return;
                    }
                }
                Err(DriverStepError::Fatal(error)) => {
                    let now = self.clock.now_ms();
                    let _ = self
                        .store
                        .update_link_state(
                            child_id,
                            RemoteChildState::Failed,
                            None,
                            Some(error.message.clone()),
                            now,
                        )
                        .await;
                    let msg = AgentMessage {
                        version: 1,
                        kind: AgentMessageKind::Outcome,
                        from: link.child_id.clone(),
                        to: link.parent_session_id.clone(),
                        origin: Some(Actor::daemon()),
                        status: Some(AgentMessageStatus::Failed),
                        delivery_id: Some(format!("remote:{}:start-failed", link.child_id)),
                        body: format!(
                            "Remote child `{}` on {} failed to start: {}",
                            link.title, link.machine_name, error.message
                        ),
                        ..AgentMessage::default()
                    };
                    let _ = self
                        .store
                        .record_turn_outcome_with_writer(
                            Arc::clone(&self.outcomes),
                            link.child_id.clone(),
                            link.parent_session_id.clone(),
                            "start-failed".to_owned(),
                            RemoteChildState::Failed,
                            None,
                            None,
                            None,
                            msg,
                            now,
                        )
                        .await;
                    self.sessions.reports_ready().await;
                    self.publish_links(link.app).await;
                    return;
                }
                Err(DriverStepError::Transient(_)) => {
                    if link.remote_session_id.is_some() && link.state != RemoteChildState::Archiving
                    {
                        let now = self.clock.now_ms();
                        let _ = self
                            .store
                            .update_link_state(child_id, RemoteChildState::Offline, None, None, now)
                            .await;
                        self.publish_links(link.app).await;
                    }
                    if !follow::wait_wake_or_link(&wake, &mut link_rx, DRIVER_RETRY_BACKOFF).await {
                        return;
                    }
                }
            }
        }
    }

    async fn step_prepare_child(
        &self,
        link: &LinkRecord,
    ) -> Result<follow::DriverProgress, DriverStepError> {
        let have_val = self
            .remote
            .call(
                &link.remote_env,
                link.app,
                minicode_protocol::remote_agents::RemoteAgentsSourceHave::NAME,
                json!(RemoteAgentSourceHaveParams {
                    app: Some(link.app),
                    workspace_key: link.workspace_key.clone(),
                }),
            )
            .await
            .map_err(classify_error)?;
        let have: RemoteAgentSourceHaveResult = serde_json::from_value(have_val).map_err(|e| {
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot decode remoteAgents.source.have: {e}"),
            )
        })?;

        let (bundle_path, bundle_meta) = if let (Some(path), Some(bytes), Some(sha)) =
            (&link.bundle_path, link.bundle_bytes, &link.bundle_sha256)
            && Path::new(path).is_file()
        {
            (
                Some(PathBuf::from(path)),
                Some(TransferPartMeta {
                    name: "bundle".to_owned(),
                    bytes,
                    sha256: sha.clone(),
                }),
            )
        } else if have.commits.iter().any(|c| c == &link.start_commit) {
            (None, None)
        } else {
            let staging = self.checkouts.upload_dir(&link.child_id);
            let snap = minicode_jobs::snapshot::Snapshot {
                commit: link.start_commit.clone(),
                tree: String::new(),
                dirty: link.dirty_start,
                relative_cwd: None,
                repo_root: PathBuf::from(&link.checkout_root),
            };
            let bundled = bundle(
                &self.git,
                &snap,
                &format!("agent-{}", link.child_id),
                &have.commits,
                &staging,
            )
            .await
            .map_err(DriverStepError::Fatal)?;
            if let Some(artifact) = bundled {
                let now = self.clock.now_ms();
                let _ = self
                    .store
                    .set_bundle_info(
                        &link.child_id,
                        Some(artifact.path.display().to_string()),
                        Some(artifact.bytes),
                        Some(artifact.sha256.clone()),
                        now,
                    )
                    .await;
                (
                    Some(artifact.path),
                    Some(TransferPartMeta {
                        name: "bundle".to_owned(),
                        bytes: artifact.bytes,
                        sha256: artifact.sha256,
                    }),
                )
            } else {
                (None, None)
            }
        };

        if let (Some(path), Some(meta)) = (bundle_path, bundle_meta) {
            self.upload_child_bundle(link, &path, &meta).await?;
        }

        let branch_name = format!("mc/{}", short_id(&link.child_id));
        let prep_val = self
            .remote
            .call(
                &link.remote_env,
                link.app,
                minicode_protocol::remote_agents::RemoteAgentsPrepare::NAME,
                json!(RemoteAgentPrepareParams {
                    app: Some(link.app),
                    child_id: link.child_id.clone(),
                    origin_env: link.origin_env.clone(),
                    workspace_key: link.workspace_key.clone(),
                    repository_key: link.repository_key.clone(),
                    start_commit: link.start_commit.clone(),
                    branch_name,
                    title: link.title.clone(),
                    prompt: link.prompt.clone(),
                    harness: link.harness,
                    model: link.model.clone(),
                    model_settings: link.model_settings.clone(),
                    runtime_mode: link.runtime_mode,
                    create_command_id: format!("remote-create:{}", link.child_id),
                    send_command_id: format!("remote-send:{}:0", link.child_id),
                }),
            )
            .await
            .map_err(classify_error)?;
        let prep: RemoteAgentPrepareResult = serde_json::from_value(prep_val).map_err(|e| {
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot decode remoteAgents.prepare: {e}"),
            )
        })?;
        let now = self.clock.now_ms();
        self.store
            .set_remote_started(&link.child_id, &prep.session_id, now)
            .await?;
        let staging = self.checkouts.upload_dir(&link.child_id);
        let _ = tokio::task::spawn_blocking(move || fs::remove_dir_all(staging)).await;
        self.publish_links(link.app).await;
        Ok(follow::DriverProgress::Continue)
    }

    async fn upload_child_bundle(
        &self,
        link: &LinkRecord,
        path: &Path,
        meta: &TransferPartMeta,
    ) -> Result<(), DriverStepError> {
        let mut offset = 0_u64;
        loop {
            let p = path.to_path_buf();
            let off = offset;
            let bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>, BackendError> {
                let mut file = File::open(&p).map_err(|e| {
                    BackendError::new(ErrorCode::Internal, format!("open bundle failed: {e}"))
                })?;
                file.seek(SeekFrom::Start(off)).map_err(|e| {
                    BackendError::new(ErrorCode::Internal, format!("seek bundle failed: {e}"))
                })?;
                let mut buf = vec![0_u8; UPLOAD_CHUNK_BYTES];
                let n = file.read(&mut buf).map_err(|e| {
                    BackendError::new(ErrorCode::Internal, format!("read bundle failed: {e}"))
                })?;
                buf.truncate(n);
                Ok(buf)
            })
            .await
            .map_err(|e| {
                BackendError::new(ErrorCode::Internal, format!("bundle read task failed: {e}"))
            })??;
            let eof = offset + (bytes.len() as u64) >= meta.bytes || bytes.is_empty();
            let val = self
                .remote
                .call(
                    &link.remote_env,
                    link.app,
                    minicode_protocol::remote_agents::RemoteAgentsSourcePut::NAME,
                    json!(RemoteAgentSourcePutParams {
                        app: Some(link.app),
                        child_id: link.child_id.clone(),
                        workspace_key: link.workspace_key.clone(),
                        source: meta.clone(),
                        offset,
                        data_base64: BASE64.encode(&bytes),
                        eof,
                    }),
                )
                .await
                .map_err(classify_error)?;
            let reply: RemoteAgentSourcePutResult = serde_json::from_value(val).map_err(|e| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("cannot decode remoteAgents.source.put: {e}"),
                )
            })?;
            offset = reply.next_offset;
            if reply.done || eof {
                break;
            }
        }
        Ok(())
    }
}

fn classify_error(error: BackendError) -> DriverStepError {
    let fatal = matches!(
        error.code,
        ErrorCode::Forbidden | ErrorCode::BadRequest | ErrorCode::LimitExceeded
    ) || matches!(
        error.reason.as_deref(),
        Some(
            "runner_agents_refused"
                | "runner_disk_low"
                | "harness_unavailable"
                | "model_unavailable"
                | "remote_agent_limit"
                | "remote_agent_checkouts_full"
                | "checkout_released"
        )
    );
    if fatal {
        DriverStepError::Fatal(error)
    } else {
        DriverStepError::Transient(error)
    }
}

fn format_turns(link: &LinkRecord, host: &HostSession, limit: usize, max_chars: usize) -> Value {
    let mut turns = Vec::new();
    let mut current_turn_id = None::<String>;
    let mut current_user = String::new();
    let mut current_assistant = String::new();
    for block in &host.session.blocks {
        match &**block {
            Block::User(u) => {
                if let Some(id) = current_turn_id.take() {
                    turns.push(json!({
                        "turnId": id,
                        "user": clip(&current_user, max_chars),
                        "assistant": clip(&current_assistant, max_chars),
                    }));
                }
                current_turn_id = Some(u.id.clone());
                current_user = u.text.clone();
                current_assistant.clear();
            }
            Block::Assistant(a) => {
                if !a.text.is_empty() {
                    if !current_assistant.is_empty() {
                        current_assistant.push('\n');
                    }
                    current_assistant.push_str(&a.text);
                }
            }
            _ => {}
        }
    }
    if let Some(id) = current_turn_id {
        turns.push(json!({
            "turnId": id,
            "user": clip(&current_user, max_chars),
            "assistant": clip(&current_assistant, max_chars),
        }));
    }
    let start = turns.len().saturating_sub(limit.max(1));
    json!({
        "sessionId": link.child_id,
        "machine": link.machine_name,
        "turns": &turns[start..],
    })
}

fn clip(text: &str, max_chars: usize) -> Value {
    let count = text.chars().count();
    if count <= max_chars {
        json!({ "text": text, "truncated": false })
    } else {
        let short: String = text.chars().take(max_chars).collect();
        json!({ "text": short, "truncated": true })
    }
}
