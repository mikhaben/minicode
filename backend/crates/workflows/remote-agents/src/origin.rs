mod archive;
pub(crate) mod follow;
mod prepare;
mod return_flow;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use minicode_jobs::arguments::workspace_key;
use minicode_jobs::snapshot::snapshot;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::remote_agents::{
    REMOTE_AGENTS_CAPABILITY, RemoteAgentPreflightParams, RemoteAgentPreflightResult,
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

use crate::changes::{pin_origin_start_ref, remove_origin_start_ref};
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
    MachineRemoved(BackendError),
    Transient(BackendError),
    Shutdown,
}

impl From<BackendError> for DriverStepError {
    fn from(error: BackendError) -> DriverStepError {
        if is_machine_removed(&error) {
            DriverStepError::MachineRemoved(error)
        } else {
            DriverStepError::Transient(error)
        }
    }
}

pub(super) fn is_machine_removed(error: &BackendError) -> bool {
    error.reason.as_deref() == Some("unknown_environment")
}

pub(super) fn is_link_failure(error: &BackendError) -> bool {
    if error.code == ErrorCode::Timeout {
        return true;
    }
    if error.code == ErrorCode::Unavailable {
        return matches!(
            error.reason.as_deref(),
            None | Some(
                "environment_offline"
                    | "remote_stopping"
                    | "remote_inactive"
                    | "bridge_disconnected"
                    | "link_closed"
                    | "transport"
            )
        );
    }
    false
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

        let common_out = self
            .git
            .checked(
                &req.checkout_root,
                &["rev-parse", "--git-common-dir"],
                self.git.options(),
            )
            .await
            .map_err(|e| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("cannot resolve git common dir: {e}"),
                )
            })?;
        let common_raw = PathBuf::from(common_out.trim());
        let repo_common_dir = if common_raw.is_absolute() {
            common_raw
        } else {
            req.checkout_root.join(common_raw)
        };
        let repo_common_dir = fs::canonicalize(&repo_common_dir).unwrap_or(repo_common_dir);

        let child_id = Uuid::now_v7().to_string();
        let snap = snapshot(&self.git, &req.checkout_root, &format!("agent-{child_id}")).await?;
        pin_origin_start_ref(&self.git, &repo_common_dir, &child_id, &snap.commit).await?;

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
            repo_common_dir: repo_common_dir.display().to_string(),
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
            current_turn: None,
            last_observed_turn: None,
            last_returned_commit: None,
            return_branch: None,
            return_branch_tip: None,
            pending_branch_name: None,
            state: RemoteChildState::Preparing,
            offline: false,
            kept_on_remote: false,
            machine_removed: false,
            session_deleted: false,
            last_error: None,
            last_seen_at: Some(now),
            archive_force: false,
            archive_caller_is_user: false,
            created_at: now,
            updated_at: now,
        };
        if let Err(error) = self.store.insert_link(link).await {
            remove_origin_start_ref(&self.git, &repo_common_dir, &child_id).await;
            return Err(error);
        }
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

    #[allow(
        clippy::too_many_arguments,
        reason = "remote child send requires caller identity, command idempotency key, prompt, and mode"
    )]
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
        if link.machine_removed {
            let why = link
                .last_error
                .as_deref()
                .unwrap_or("remote machine was removed from settings");
            return Err(BackendError::new(ErrorCode::Conflict, why.to_owned())
                .with_reason("unknown_environment"));
        }
        if link.session_deleted {
            let why = link
                .last_error
                .as_deref()
                .unwrap_or("remote session was deleted on the remote machine");
            return Err(BackendError::new(ErrorCode::Conflict, why.to_owned())
                .with_reason("session_not_found"));
        }
        if link.remote_session_id.is_none() && link.state == RemoteChildState::Failed {
            let why = link
                .last_error
                .as_deref()
                .unwrap_or("remote child failed to start");
            return Err(BackendError::new(
                ErrorCode::Conflict,
                format!("remote child never started: {why}"),
            )
            .with_reason("start_failed"));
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
        let target_turn = link.current_turn.clone();
        self.store
            .enqueue_stop(child_id, command_id, target_turn, now)
            .await?;
        self.spawn_or_wake_driver(child_id.to_owned()).await;
        Ok(json!({
            "sessionId": child_id,
            "machine": link.machine_name,
            "stopped": false,
            "stopStored": true,
            "message": "stop stored",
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
        let (work_state, work_reason, next_action) = if link.offline && link.is_working() {
            (
                "working",
                "machine_offline",
                "Remote machine is offline; child still counts as working until the link returns.",
            )
        } else {
            match link.state {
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
            "offline": link.offline,
            "keptOnRemote": link.kept_on_remote,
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
                if (link.machine_removed || link.session_deleted)
                    && link.state != RemoteChildState::Archiving
                {
                    continue;
                }
                if link.state != RemoteChildState::Idle
                    || link.offline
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
            if (link.machine_removed || link.session_deleted)
                && link.state != RemoteChildState::Archiving
            {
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
                Ok(follow::DriverProgress::Wait) => {
                    if !follow::wait_wake_or_link(&wake, &mut link_rx, DRIVER_RETRY_BACKOFF).await {
                        return;
                    }
                }
                Err(DriverStepError::MachineRemoved(error)) => {
                    tracing::debug!(
                        event = "remote_agents.machine_removed",
                        subsystem = "remote_agents",
                        child_id,
                        "remote machine removed: {}",
                        error.message
                    );
                    let now = self.clock.now_ms();
                    let reason = format!(
                        "remote machine {} was removed from settings",
                        link.machine_name
                    );
                    let msg = AgentMessage {
                        version: 1,
                        kind: AgentMessageKind::Outcome,
                        from: link.child_id.clone(),
                        to: link.parent_session_id.clone(),
                        origin: Some(Actor::daemon()),
                        status: Some(AgentMessageStatus::Failed),
                        delivery_id: Some(format!("remote:{}:machine-removed", link.child_id)),
                        body: format!(
                            "Remote child `{}` on {} was lost: {reason}.",
                            link.title, link.machine_name
                        ),
                        ..AgentMessage::default()
                    };
                    if let Err(error) = self
                        .store
                        .mark_machine_removed_with_writer(
                            Arc::clone(&self.outcomes),
                            link.child_id.clone(),
                            link.parent_session_id.clone(),
                            reason,
                            msg,
                            now,
                        )
                        .await
                    {
                        tracing::warn!(
                            event = "remote_agents.machine_removed_commit",
                            subsystem = "remote_agents",
                            child_id,
                            "cannot commit machine-removed notice: {}",
                            error.message
                        );
                        if !follow::wait_wake_or_link(&wake, &mut link_rx, DRIVER_RETRY_BACKOFF)
                            .await
                        {
                            return;
                        }
                        continue;
                    }
                    remove_origin_start_ref(
                        &self.git,
                        Path::new(&link.repo_common_dir),
                        &link.child_id,
                    )
                    .await;
                    let staging = self.checkouts.upload_dir(&link.child_id);
                    let _ = tokio::task::spawn_blocking(move || fs::remove_dir_all(staging)).await;
                    self.sessions.reports_ready().await;
                    self.publish_links(link.app).await;
                    return;
                }
                Err(DriverStepError::Fatal(error)) => {
                    let now = self.clock.now_ms();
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
                    if let Err(commit_err) = self
                        .store
                        .mark_start_failed_with_writer(
                            Arc::clone(&self.outcomes),
                            link.child_id.clone(),
                            link.parent_session_id.clone(),
                            error.message.clone(),
                            msg,
                            now,
                        )
                        .await
                    {
                        tracing::warn!(
                            event = "remote_agents.start_failed_commit",
                            subsystem = "remote_agents",
                            child_id,
                            "cannot commit start-failed notice: {}",
                            commit_err.message
                        );
                        if !follow::wait_wake_or_link(&wake, &mut link_rx, DRIVER_RETRY_BACKOFF)
                            .await
                        {
                            return;
                        }
                        continue;
                    }
                    self.sessions.reports_ready().await;
                    self.publish_links(link.app).await;
                    return;
                }
                Err(DriverStepError::Transient(error)) => {
                    tracing::debug!(
                        event = "remote_agents.transient",
                        subsystem = "remote_agents",
                        child_id,
                        "remote agent driver transient error: {}",
                        error.message
                    );
                    if !link.offline && link.state != RemoteChildState::Archiving {
                        let now = self.clock.now_ms();
                        let _ = self.store.set_offline(child_id, true, now).await;
                        self.publish_links(link.app).await;
                    }
                    if !follow::wait_wake_or_link(&wake, &mut link_rx, DRIVER_RETRY_BACKOFF).await {
                        return;
                    }
                }
            }
        }
    }
}

pub(crate) async fn test_pause(point: &'static str) {
    if minicode_kernel::testing::pause_armed(point) {
        let _ = tokio::task::spawn_blocking(move || minicode_kernel::testing::pause(point)).await;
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
            Block::Assistant(a) if !a.text.is_empty() => {
                if !current_assistant.is_empty() {
                    current_assistant.push('\n');
                }
                current_assistant.push_str(&a.text);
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

#[cfg(test)]
mod tests {
    use minicode_kernel::error::{BackendError, ErrorCode};

    use super::is_link_failure;

    #[test]
    fn is_link_failure_matches_only_timeout_and_link_unavailable_reasons() {
        assert!(is_link_failure(&BackendError::new(
            ErrorCode::Timeout,
            "timed out"
        )));
        assert!(is_link_failure(&BackendError::new(
            ErrorCode::Unavailable,
            "gone"
        )));
        assert!(is_link_failure(
            &BackendError::new(ErrorCode::Unavailable, "offline")
                .with_reason("environment_offline")
        ));
        assert!(is_link_failure(
            &BackendError::new(ErrorCode::Unavailable, "stopping").with_reason("remote_stopping")
        ));

        assert!(!is_link_failure(
            &BackendError::new(ErrorCode::Unavailable, "disk full").with_reason("storage_full")
        ));
        assert!(!is_link_failure(
            &BackendError::new(ErrorCode::Unavailable, "disk low").with_reason("runner_disk_low")
        ));
        assert!(!is_link_failure(
            &BackendError::new(ErrorCode::Unavailable, "no claude")
                .with_reason("harness_unavailable")
        ));
        assert!(!is_link_failure(
            &BackendError::new(ErrorCode::NotFound, "removed").with_reason("unknown_environment")
        ));
        assert!(!is_link_failure(
            &BackendError::new(ErrorCode::NotFound, "deleted").with_reason("session_not_found")
        ));
        assert!(!is_link_failure(&BackendError::new(
            ErrorCode::Internal,
            "git error"
        )));
    }
}
