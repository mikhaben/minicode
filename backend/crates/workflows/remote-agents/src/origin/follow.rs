use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use futures::StreamExt;
use minicode_jobs::snapshot::sha256_file;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::remote_agents::{
    RemoteAgentBundleGetParams, RemoteAgentBundleGetResult, RemoteAgentReturnAckParams,
    RemoteAgentSnapshotParams, RemoteAgentSnapshotResult, RemoteAgentTurnSendParams,
    RemoteAgentTurnStopParams, RemoteAgentsBundleGet, RemoteAgentsReturnAck, RemoteAgentsSnapshot,
    RemoteAgentsTurnSend, RemoteAgentsTurnStop, RemoteChildState, RemoteSnapshotStatus,
};
use minicode_protocol::sessions::{
    Actor, AgentMessage, AgentMessageKind, AgentMessageStatus, Block, HostSession, SessionStatus,
    SessionSync, SessionTopic, SessionTopicParams, SessionView, TurnState,
};
use minicode_protocol::{Method, Topic};
use minicode_transcript::session::session_needs_input;
use serde_json::json;
use tokio::sync::Notify;

use super::{DriverStepError, is_link_failure, is_machine_removed};
use crate::changes::{
    choose_return_branch, fetch_return_bundle_into_branch, format_takeover_section,
};
use crate::service::RemoteAgentsService;
use crate::store::{LinkRecord, OutboxKind};
use crate::turn::{is_terminal_turn, latest_turn_anchor};

pub(super) enum DriverProgress {
    Continue,
    Done,
}

impl RemoteAgentsService {
    pub(super) async fn step_follow_child(
        &self,
        link: &LinkRecord,
        wake: &Arc<Notify>,
        link_rx: &mut Option<tokio::sync::watch::Receiver<()>>,
    ) -> Result<DriverProgress, DriverStepError> {
        let Some(remote_sid) = link.remote_session_id.as_deref() else {
            return Ok(DriverProgress::Done);
        };

        self.flush_outbox(link, remote_sid).await?;

        let mut stream = self
            .remote
            .subscribe(
                &link.remote_env,
                link.app,
                SessionTopic::NAME,
                json!(SessionTopicParams {
                    app: Some(link.app),
                    session_id: remote_sid.to_owned(),
                    view: SessionView::Full,
                    window: None,
                }),
            )
            .await
            .map_err(classify_follow_error)?;

        let mut known: Option<HostSession> = None;
        let mut waiting_notified_for: Option<String> = None;
        let mut poll = tokio::time::interval(Duration::from_secs(3));
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        poll.tick().await;

        loop {
            tokio::select! {
                () = wake.notified() => {
                    let latest = self.store.get_link(&link.child_id).await?;
                    if latest.as_ref().is_some_and(|l| l.state == RemoteChildState::Archiving) {
                        return Ok(DriverProgress::Continue);
                    }
                    self.flush_outbox(latest.as_ref().unwrap_or(link), remote_sid).await?;
                }
                changed = wait_link_change(link_rx) => {
                    if !changed {
                        return Err(DriverStepError::Shutdown);
                    }
                    return Ok(DriverProgress::Continue);
                }
                item = stream.next() => {
                    let Some(value) = item else {
                        return Err(DriverStepError::Transient(BackendError::new(
                            ErrorCode::Unavailable,
                            "remote session stream ended",
                        )));
                    };
                    let Ok(sync) = serde_json::from_value::<SessionSync>(value) else {
                        continue;
                    };
                    let Some(host) = apply_sync(known.as_ref(), sync) else {
                        continue;
                    };
                    let now = self.clock.now_ms();
                    known = Some(host.clone());
                    let current = self
                        .store
                        .get_link(&link.child_id)
                        .await?
                        .unwrap_or_else(|| link.clone());
                    if current.state == RemoteChildState::Archiving {
                        return Ok(DriverProgress::Continue);
                    }
                    if current.offline {
                        let _ = self.store.set_offline(&current.child_id, false, now).await;
                        self.publish_links(current.app).await;
                    }

                    let anchor = latest_turn_anchor(&host.session);

                    if session_needs_input(&host.session) {
                        if let Some((turn_id, _)) = &anchor {
                            let _ = self
                                .store
                                .set_current_turn(&current.child_id, Some(turn_id), now)
                                .await;
                        }
                        if current.state != RemoteChildState::WaitingForUser {
                            let _ = self
                                .store
                                .update_link_state(
                                    &current.child_id,
                                    RemoteChildState::WaitingForUser,
                                    Some(now),
                                    None,
                                    now,
                                )
                                .await;
                            self.publish_links(current.app).await;
                        }
                        let anchor_id = anchor
                            .as_ref()
                            .map(|(id, _)| id.clone())
                            .unwrap_or_else(|| "pending".to_owned());
                        if waiting_notified_for.as_deref() != Some(anchor_id.as_str()) {
                            waiting_notified_for = Some(anchor_id.clone());
                            let delivery_id =
                                format!("remote:{}:attention:{anchor_id}", current.child_id);
                            let msg = AgentMessage {
                                version: 1,
                                kind: AgentMessageKind::Attention,
                                from: current.child_id.clone(),
                                to: current.parent_session_id.clone(),
                                origin: Some(Actor::daemon()),
                                delivery_id: Some(delivery_id.clone()),
                                body: format!(
                                    "Remote child `{}` on {} is waiting for user approval or input.",
                                    current.title, current.machine_name
                                ),
                                ..AgentMessage::default()
                            };
                            let _ = self
                                .store
                                .enqueue_child_message_with_writer(
                                    Arc::clone(&self.outcomes),
                                    delivery_id,
                                    current.parent_session_id.clone(),
                                    current.child_id.clone(),
                                    format!("attention-{anchor_id}"),
                                    msg,
                                )
                                .await;
                            self.sessions.reports_ready().await;
                        }
                        continue;
                    }

                    let turn_running = anchor
                        .as_ref()
                        .is_some_and(|(_, st)| *st == TurnState::Running);
                    if host.status == SessionStatus::Running
                        || turn_running
                        || will_wake_for_own_work(&host)
                    {
                        if let Some((turn_id, _)) = &anchor
                            && current.current_turn.as_deref() != Some(turn_id.as_str())
                        {
                            let _ = self
                                .store
                                .set_current_turn(&current.child_id, Some(turn_id), now)
                                .await;
                        }
                        if current.state != RemoteChildState::Running {
                            let _ = self
                                .store
                                .update_link_state(
                                    &current.child_id,
                                    RemoteChildState::Running,
                                    Some(now),
                                    None,
                                    now,
                                )
                                .await;
                            self.publish_links(current.app).await;
                        }
                        continue;
                    }

                    if let Some((turn_id, turn_state)) = anchor
                        && is_terminal_turn(turn_state)
                        && current.last_observed_turn.as_deref() != Some(turn_id.as_str())
                    {
                        self.collect_and_deliver_turn(&current, &host, &turn_id, turn_state)
                            .await?;
                        let fresh = self
                            .store
                            .get_link(&current.child_id)
                            .await?
                            .unwrap_or(current);
                        if fresh.state == RemoteChildState::Archiving {
                            return Ok(DriverProgress::Continue);
                        }
                        self.flush_outbox(&fresh, remote_sid).await?;
                    }
                }
                _ = poll.tick() => {
                    let latest = self.store.get_link(&link.child_id).await?;
                    if latest.as_ref().is_some_and(|l| l.state == RemoteChildState::Archiving) {
                        return Ok(DriverProgress::Continue);
                    }
                    self.flush_outbox(latest.as_ref().unwrap_or(link), remote_sid).await?;
                }
            }
        }
    }

    async fn flush_outbox(
        &self,
        link: &LinkRecord,
        remote_sid: &str,
    ) -> Result<(), DriverStepError> {
        let items = self.store.pending_outbox(&link.child_id).await?;
        for item in items {
            let now = self.clock.now_ms();
            match item.kind {
                OutboxKind::Stop => {
                    let res = self
                        .remote
                        .call(
                            &link.remote_env,
                            link.app,
                            RemoteAgentsTurnStop::NAME,
                            json!(RemoteAgentTurnStopParams {
                                app: Some(link.app),
                                child_id: link.child_id.clone(),
                                session_id: remote_sid.to_owned(),
                                target_turn: item.target_turn.clone(),
                            }),
                        )
                        .await;
                    match res {
                        Ok(_) => {
                            self.store.mark_outbox_state(item.seq, "sent", now).await?;
                        }
                        Err(error) if is_machine_removed(&error) => {
                            return Err(DriverStepError::MachineRemoved(error));
                        }
                        Err(error) if error.code == ErrorCode::NotFound => {
                            self.store
                                .mark_outbox_state(item.seq, "cancelled", now)
                                .await?;
                        }
                        Err(error) => return Err(DriverStepError::Transient(error)),
                    }
                }
                OutboxKind::Send => {
                    let text = item.payload.unwrap_or_default();
                    let res = self
                        .remote
                        .call(
                            &link.remote_env,
                            link.app,
                            RemoteAgentsTurnSend::NAME,
                            json!(RemoteAgentTurnSendParams {
                                app: Some(link.app),
                                child_id: link.child_id.clone(),
                                session_id: remote_sid.to_owned(),
                                text,
                                command_id: item.command_id.clone(),
                                steer: item.steer,
                            }),
                        )
                        .await;
                    match res {
                        Ok(_) => {
                            self.store.mark_outbox_state(item.seq, "sent", now).await?;
                            let _ = self
                                .store
                                .update_link_state(
                                    &link.child_id,
                                    RemoteChildState::Running,
                                    Some(now),
                                    None,
                                    now,
                                )
                                .await;
                            let _ = self.store.set_offline(&link.child_id, false, now).await;
                            self.publish_links(link.app).await;
                        }
                        Err(error) if is_machine_removed(&error) => {
                            return Err(DriverStepError::MachineRemoved(error));
                        }
                        Err(error)
                            if !item.steer
                                && (error.code == ErrorCode::Busy
                                    || matches!(
                                        error.reason.as_deref(),
                                        Some("session_running" | "snapshot_in_progress")
                                    )) =>
                        {
                            break;
                        }
                        Err(error)
                            if matches!(
                                error.code,
                                ErrorCode::Forbidden
                                    | ErrorCode::Conflict
                                    | ErrorCode::BadRequest
                                    | ErrorCode::NotFound
                            ) =>
                        {
                            self.store
                                .mark_outbox_state(item.seq, "cancelled", now)
                                .await?;
                            let delivery_id =
                                format!("remote:{}:send-refused:{}", link.child_id, item.seq);
                            let msg = AgentMessage {
                                version: 1,
                                kind: AgentMessageKind::Outcome,
                                from: link.child_id.clone(),
                                to: link.parent_session_id.clone(),
                                origin: Some(Actor::daemon()),
                                status: Some(AgentMessageStatus::Failed),
                                delivery_id: Some(delivery_id.clone()),
                                body: format!(
                                    "Follow-up message to `{}` on {} was refused: {}",
                                    link.title, link.machine_name, error.message
                                ),
                                ..AgentMessage::default()
                            };
                            let _ = self
                                .store
                                .enqueue_child_message_with_writer(
                                    Arc::clone(&self.outcomes),
                                    delivery_id,
                                    link.parent_session_id.clone(),
                                    link.child_id.clone(),
                                    format!("send-refused-{}", item.seq),
                                    msg,
                                )
                                .await;
                            self.sessions.reports_ready().await;
                        }
                        Err(error) => return Err(DriverStepError::Transient(error)),
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) async fn collect_and_deliver_turn(
        &self,
        link: &LinkRecord,
        host: &HostSession,
        turn_id: &str,
        turn_state: TurnState,
    ) -> Result<(), DriverStepError> {
        let mut have = vec![link.start_commit.clone()];
        if let Some(prev) = &link.last_returned_commit {
            have.push(prev.clone());
        }
        let snap_res = self
            .remote
            .call(
                &link.remote_env,
                link.app,
                RemoteAgentsSnapshot::NAME,
                json!(RemoteAgentSnapshotParams {
                    app: Some(link.app),
                    child_id: link.child_id.clone(),
                    turn_id: turn_id.to_owned(),
                    start_commit: link.start_commit.clone(),
                    have,
                }),
            )
            .await;

        let now = self.clock.now_ms();
        let (returned_commit, branch_used, tip_used, last_error, takeover_text) = match snap_res {
            Err(error) if is_machine_removed(&error) => {
                return Err(DriverStepError::MachineRemoved(error));
            }
            Err(error)
                if is_link_failure(&error)
                    || error.reason.as_deref() == Some("session_running") =>
            {
                return Err(DriverStepError::Transient(error));
            }
            Err(error) => {
                let reason = format!(
                    "{}, they are at remote checkout on {}",
                    error.message, link.machine_name
                );
                let text = format_takeover_section(
                    &link.checkout_root,
                    &link.start_commit,
                    link.dirty_start,
                    0,
                    None,
                    Some(&reason),
                );
                (None, None, None, Some(reason), text)
            }
            Ok(snap_val) => {
                let snap: RemoteAgentSnapshotResult =
                    serde_json::from_value(snap_val).map_err(|e| {
                        BackendError::new(
                            ErrorCode::Internal,
                            format!("cannot decode remoteAgents.snapshot: {e}"),
                        )
                    })?;
                let remote_wt = snap
                    .worktree_path
                    .as_deref()
                    .unwrap_or("the remote worktree");
                match snap.status {
                    RemoteSnapshotStatus::NoChanges => (
                        snap.commit.clone(),
                        None,
                        None,
                        None,
                        format_takeover_section(
                            &link.checkout_root,
                            &link.start_commit,
                            link.dirty_start,
                            0,
                            None,
                            None,
                        ),
                    ),
                    RemoteSnapshotStatus::Refused => {
                        let reason = snap
                            .message
                            .clone()
                            .or(snap.reason.clone())
                            .unwrap_or_else(|| "changes were refused".to_owned());
                        (
                            None,
                            None,
                            None,
                            Some(reason.clone()),
                            format_takeover_section(
                                &link.checkout_root,
                                &link.start_commit,
                                link.dirty_start,
                                0,
                                None,
                                Some(&reason),
                            ),
                        )
                    }
                    RemoteSnapshotStatus::Ready | RemoteSnapshotStatus::Unknown => {
                        self.fetch_and_apply_return(link, turn_id, &snap, remote_wt, now)
                            .await?
                    }
                }
            }
        };

        let (next_state, msg_status, status_word) = match turn_state {
            TurnState::Settled => (
                RemoteChildState::Idle,
                AgentMessageStatus::Settled,
                "finished",
            ),
            TurnState::Stopped => (
                RemoteChildState::Stopped,
                AgentMessageStatus::Stopped,
                "stopped",
            ),
            TurnState::Interrupted => (
                RemoteChildState::Idle,
                AgentMessageStatus::Interrupted,
                "was interrupted",
            ),
            _ => (
                RemoteChildState::Failed,
                AgentMessageStatus::Failed,
                "failed",
            ),
        };

        let summary = last_assistant_text(host);
        let body = if summary.is_empty() {
            format!(
                "Remote child `{}` on {} {status_word}.\n\n{takeover_text}",
                link.title, link.machine_name
            )
        } else {
            format!(
                "Remote child `{}` on {} {status_word}.\n\n{summary}\n\n{takeover_text}",
                link.title, link.machine_name
            )
        };
        let message = AgentMessage {
            version: 1,
            kind: AgentMessageKind::Outcome,
            from: link.child_id.clone(),
            to: link.parent_session_id.clone(),
            origin: Some(Actor::daemon()),
            status: Some(msg_status),
            delivery_id: Some(format!("remote:{}:{turn_id}", link.child_id)),
            body,
            ..AgentMessage::default()
        };

        self.store
            .record_turn_outcome_with_writer(
                Arc::clone(&self.outcomes),
                link.child_id.clone(),
                link.parent_session_id.clone(),
                turn_id.to_owned(),
                next_state,
                returned_commit,
                branch_used,
                tip_used,
                last_error,
                message,
                now,
            )
            .await?;
        self.sessions.reports_ready().await;
        self.publish_links(link.app).await;
        Ok(())
    }

    async fn fetch_and_apply_return(
        &self,
        link: &LinkRecord,
        turn_id: &str,
        snap: &RemoteAgentSnapshotResult,
        remote_wt: &str,
        now: i64,
    ) -> Result<
        (
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            String,
        ),
        DriverStepError,
    > {
        let Some(target_commit) = snap.commit.clone() else {
            let reason = format!(
                "snapshot ready without commit sha, they are at {remote_wt} on {}",
                link.machine_name
            );
            let text = format_takeover_section(
                &link.checkout_root,
                &link.start_commit,
                link.dirty_start,
                0,
                None,
                Some(&reason),
            );
            return Ok((None, None, None, Some(reason), text));
        };
        let expected_sha = snap.bundle_sha256.clone().unwrap_or_default();
        let bundle_file = match self
            .download_return_bundle(link, turn_id, &expected_sha)
            .await
        {
            Ok(path) => path,
            Err(error) if is_machine_removed(&error) => {
                return Err(DriverStepError::MachineRemoved(error));
            }
            Err(error) if is_link_failure(&error) => {
                return Err(DriverStepError::Transient(error));
            }
            Err(error) => {
                let reason = format!(
                    "{}, they are at {remote_wt} on {}",
                    error.message, link.machine_name
                );
                let text = format_takeover_section(
                    &link.checkout_root,
                    &link.start_commit,
                    link.dirty_start,
                    0,
                    None,
                    Some(&reason),
                );
                return Ok((None, None, None, Some(reason), text));
            }
        };

        let repo_dir = Path::new(&link.repo_common_dir);
        let apply_res = self
            .apply_return_bundle_with_cas(link, repo_dir, &bundle_file, &target_commit, now)
            .await;
        let rm = bundle_file.clone();
        let _ = tokio::task::spawn_blocking(move || fs::remove_file(rm)).await;

        let branch = match apply_res {
            Ok(branch) => branch,
            Err(error) => {
                let reason = format!(
                    "{}, they are at {remote_wt} on {}",
                    error.message, link.machine_name
                );
                let text = format_takeover_section(
                    &link.checkout_root,
                    &link.start_commit,
                    link.dirty_start,
                    0,
                    None,
                    Some(&reason),
                );
                return Ok((None, None, None, Some(reason), text));
            }
        };

        if let Err(error) = self
            .remote
            .call(
                &link.remote_env,
                link.app,
                RemoteAgentsReturnAck::NAME,
                json!(RemoteAgentReturnAckParams {
                    app: Some(link.app),
                    child_id: link.child_id.clone(),
                    turn_id: turn_id.to_owned(),
                    commit: target_commit.clone(),
                }),
            )
            .await
            && is_link_failure(&error)
        {
            return Err(DriverStepError::Transient(error));
        }

        let text = format_takeover_section(
            &link.checkout_root,
            &link.start_commit,
            link.dirty_start,
            snap.changed_files,
            Some(&branch),
            None,
        );
        Ok((
            Some(target_commit.clone()),
            Some(branch),
            Some(target_commit),
            None,
            text,
        ))
    }

    async fn apply_return_bundle_with_cas(
        &self,
        link: &LinkRecord,
        repo_dir: &Path,
        bundle_file: &Path,
        target_commit: &str,
        now: i64,
    ) -> Result<String, BackendError> {
        let (branch, expected_old) = choose_return_branch(
            &self.git,
            repo_dir,
            &link.machine_name,
            &link.child_id,
            link.return_branch.as_deref(),
            link.return_branch_tip.as_deref(),
            link.pending_branch_name.as_deref(),
            target_commit,
        )
        .await?;
        self.store
            .set_pending_branch(&link.child_id, Some(branch.clone()), now)
            .await?;
        match fetch_return_bundle_into_branch(
            &self.git,
            repo_dir,
            bundle_file,
            target_commit,
            &branch,
            expected_old.as_deref(),
        )
        .await
        {
            Ok(()) => Ok(branch),
            Err(error) if error.reason.as_deref() == Some("branch_cas_mismatch") => {
                let (fresh_branch, fresh_old) = choose_return_branch(
                    &self.git,
                    repo_dir,
                    &link.machine_name,
                    &link.child_id,
                    None,
                    None,
                    None,
                    target_commit,
                )
                .await?;
                self.store
                    .set_pending_branch(&link.child_id, Some(fresh_branch.clone()), now)
                    .await?;
                fetch_return_bundle_into_branch(
                    &self.git,
                    repo_dir,
                    bundle_file,
                    target_commit,
                    &fresh_branch,
                    fresh_old.as_deref(),
                )
                .await?;
                Ok(fresh_branch)
            }
            Err(error) => Err(error),
        }
    }

    async fn download_return_bundle(
        &self,
        link: &LinkRecord,
        turn_id: &str,
        expected_sha: &str,
    ) -> Result<std::path::PathBuf, BackendError> {
        let dest = self
            .checkouts
            .upload_dir(&link.child_id)
            .join(format!("return-{turn_id}.bundle"));
        if let Some(parent) = dest.parent() {
            let p = parent.to_path_buf();
            tokio::task::spawn_blocking(move || fs::create_dir_all(p))
                .await
                .map_err(|e| BackendError::new(ErrorCode::Internal, format!("dir task: {e}")))?
                .map_err(|e| BackendError::new(ErrorCode::Internal, format!("mkdir: {e}")))?;
        }
        let mut offset = 0_u64;
        loop {
            let val = self
                .remote
                .call(
                    &link.remote_env,
                    link.app,
                    RemoteAgentsBundleGet::NAME,
                    json!(RemoteAgentBundleGetParams {
                        app: Some(link.app),
                        child_id: link.child_id.clone(),
                        turn_id: turn_id.to_owned(),
                        offset,
                        limit: None,
                    }),
                )
                .await?;
            let chunk: RemoteAgentBundleGetResult = serde_json::from_value(val).map_err(|e| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("cannot decode remoteAgents.bundle.get: {e}"),
                )
            })?;
            let bytes = BASE64.decode(&chunk.data_base64).map_err(|e| {
                BackendError::new(ErrorCode::Internal, format!("invalid bundle base64: {e}"))
            })?;
            let write_dest = dest.clone();
            let write_off = offset;
            let len = bytes.len() as u64;
            tokio::task::spawn_blocking(move || -> Result<(), BackendError> {
                let mut f = OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(write_off == 0)
                    .open(&write_dest)
                    .map_err(|e| BackendError::new(ErrorCode::Internal, format!("open: {e}")))?;
                f.seek(SeekFrom::Start(write_off))
                    .map_err(|e| BackendError::new(ErrorCode::Internal, format!("seek: {e}")))?;
                if !bytes.is_empty() {
                    f.write_all(&bytes).map_err(|e| {
                        BackendError::new(ErrorCode::Internal, format!("write: {e}"))
                    })?;
                }
                Ok(())
            })
            .await
            .map_err(|e| BackendError::new(ErrorCode::Internal, format!("write task: {e}")))??;
            offset = chunk.next_offset;
            if chunk.eof || len == 0 {
                break;
            }
        }
        if !expected_sha.is_empty() {
            let check = dest.clone();
            let expected = expected_sha.to_owned();
            tokio::task::spawn_blocking(move || -> Result<(), BackendError> {
                let actual = sha256_file(&check)?;
                if actual != expected {
                    let _ = fs::remove_file(&check);
                    return Err(BackendError::new(
                        ErrorCode::Internal,
                        format!("return bundle digest mismatch: expected {expected}, got {actual}"),
                    )
                    .with_reason("return_digest_mismatch"));
                }
                Ok(())
            })
            .await
            .map_err(|e| BackendError::new(ErrorCode::Internal, format!("verify task: {e}")))??;
        }
        Ok(dest)
    }
}

fn classify_follow_error(error: BackendError) -> DriverStepError {
    if is_machine_removed(&error) {
        DriverStepError::MachineRemoved(error)
    } else {
        DriverStepError::Transient(error)
    }
}

pub(super) async fn wait_wake_or_link(
    wake: &Arc<Notify>,
    link_rx: &mut Option<tokio::sync::watch::Receiver<()>>,
    delay: Duration,
) -> bool {
    tokio::select! {
        () = wake.notified() => true,
        changed = wait_link_change(link_rx) => changed,
        _ = tokio::time::sleep(delay) => true,
    }
}

async fn wait_link_change(link_rx: &mut Option<tokio::sync::watch::Receiver<()>>) -> bool {
    match link_rx {
        Some(rx) => rx.changed().await.is_ok(),
        None => std::future::pending::<bool>().await,
    }
}

pub(super) fn apply_sync(known: Option<&HostSession>, sync: SessionSync) -> Option<HostSession> {
    match sync {
        SessionSync::Snapshot { value, .. } => Some(value),
        SessionSync::Unchanged { .. } => known.cloned(),
        SessionSync::Delta {
            mut value,
            block_ids,
            blocks,
            ..
        } => {
            let prev = known?;
            let mut by_id: std::collections::HashMap<String, Arc<Block>> = prev
                .session
                .blocks
                .iter()
                .chain(&blocks)
                .map(|b| (b.id().to_owned(), Arc::clone(b)))
                .collect();
            let order = block_ids.unwrap_or_else(|| {
                prev.session
                    .blocks
                    .iter()
                    .map(|b| b.id().to_owned())
                    .collect()
            });
            value.session.blocks = order
                .into_iter()
                .filter_map(|id| by_id.remove(&id))
                .collect();
            Some(value)
        }
    }
}

fn will_wake_for_own_work(host: &HostSession) -> bool {
    (host.session.background_agents > 0 && !host.session.background_tasks.is_empty())
        || !host.session.background_tasks.is_empty()
}

fn last_assistant_text(host: &HostSession) -> String {
    for block in host.session.blocks.iter().rev() {
        match &**block {
            Block::Assistant(a) if !a.text.trim().is_empty() => {
                let trimmed = a.text.trim();
                let limit = 4000;
                if trimmed.chars().count() > limit {
                    let s: String = trimmed.chars().take(limit).collect();
                    return format!("{s}…");
                }
                return trimmed.to_owned();
            }
            Block::User(_) => break,
            _ => {}
        }
    }
    String::new()
}
