use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::remote_agents::{
    RemoteAgentSnapshotParams, RemoteAgentSnapshotResult, RemoteAgentTurnSendParams,
    RemoteAgentTurnStopParams, RemoteAgentsSnapshot, RemoteAgentsTurnSend, RemoteAgentsTurnStop,
    RemoteChildState, RemoteSnapshotStatus,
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
use crate::changes::format_takeover_section;
use crate::service::RemoteAgentsService;
use crate::store::{LinkRecord, OutboxKind};
use crate::turn::{is_terminal_turn, latest_turn_anchor};

pub(super) enum DriverProgress {
    Continue,
    Wait,
    Done,
}

enum OutboxFlush {
    Ok,
    SnapshotPending,
}

pub(super) enum CollectOutcome {
    Done,
    StillRunning,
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

        if matches!(
            self.flush_outbox(link, remote_sid, false).await?,
            OutboxFlush::SnapshotPending
        ) {
            return Ok(DriverProgress::Wait);
        }

        let mut stream = match self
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
        {
            Ok(stream) => stream,
            Err(error) if error.reason.as_deref() == Some("session_not_found") => {
                return self.handle_runner_session_deleted(link).await;
            }
            Err(error) => return Err(classify_follow_error(error)),
        };

        let mut known: Option<HostSession> = None;
        let mut waiting_notified_for: Option<String> = None;
        let mut retry_collect = false;
        let mut reconciled_initial = false;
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
                    let current = latest.as_ref().unwrap_or(link);
                    let allow_send = reconciled_initial && !has_uncollected_terminal_turn(known.as_ref(), current);
                    if matches!(
                        self.flush_outbox(current, remote_sid, allow_send).await?,
                        OutboxFlush::SnapshotPending
                    ) {
                        self.reconcile_snapshot_pending(current, known.as_ref()).await?;
                        return Ok(DriverProgress::Wait);
                    }
                }
                changed = wait_link_change(link_rx) => {
                    if !changed {
                        return Err(DriverStepError::Shutdown);
                    }
                    return Ok(DriverProgress::Continue);
                }
                item = stream.next() => {
                    let Some(value) = item else {
                        match self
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
                        {
                            Ok(next_stream) => {
                                stream = next_stream;
                                reconciled_initial = false;
                                continue;
                            }
                            Err(error) if error.reason.as_deref() == Some("session_not_found") => {
                                return self.handle_runner_session_deleted(link).await;
                            }
                            Err(error) => return Err(classify_follow_error(error)),
                        }
                    };
                    let sync = serde_json::from_value::<SessionSync>(value).map_err(|error| {
                        DriverStepError::Transient(BackendError::new(
                            ErrorCode::Internal,
                            format!("cannot decode remote session topic update: {error}"),
                        ))
                    })?;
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
                        if !reconciled_initial {
                            reconciled_initial = true;
                            if matches!(
                                self.flush_outbox(&current, remote_sid, true).await?,
                                OutboxFlush::SnapshotPending
                            ) {
                                self.reconcile_snapshot_pending(&current, known.as_ref()).await?;
                                return Ok(DriverProgress::Wait);
                            }
                        }
                        continue;
                    }

                    if let Some((turn_id, turn_state)) = anchor
                        && is_terminal_turn(turn_state)
                        && current.last_observed_turn.as_deref() != Some(turn_id.as_str())
                    {
                        match self
                            .collect_and_deliver_turn(&current, &host, &turn_id, turn_state)
                            .await?
                        {
                            CollectOutcome::StillRunning => {
                                retry_collect = true;
                                continue;
                            }
                            CollectOutcome::Done => {
                                retry_collect = false;
                            }
                        }
                        reconciled_initial = true;
                        let fresh = self
                            .store
                            .get_link(&current.child_id)
                            .await?
                            .unwrap_or(current);
                        if fresh.state == RemoteChildState::Archiving {
                            return Ok(DriverProgress::Continue);
                        }
                        if matches!(
                            self.flush_outbox(&fresh, remote_sid, true).await?,
                            OutboxFlush::SnapshotPending
                        ) {
                            self.reconcile_snapshot_pending(&fresh, known.as_ref()).await?;
                            return Ok(DriverProgress::Wait);
                        }
                    } else if !reconciled_initial {
                        reconciled_initial = true;
                        if matches!(
                            self.flush_outbox(&current, remote_sid, true).await?,
                            OutboxFlush::SnapshotPending
                        ) {
                            self.reconcile_snapshot_pending(&current, known.as_ref()).await?;
                            return Ok(DriverProgress::Wait);
                        }
                    }
                }
                _ = poll.tick() => {
                    let latest = self.store.get_link(&link.child_id).await?;
                    if latest.as_ref().is_some_and(|l| l.state == RemoteChildState::Archiving) {
                        return Ok(DriverProgress::Continue);
                    }
                    let mut current = latest.unwrap_or_else(|| link.clone());
                    if retry_collect
                        && let Some(host) = known.as_ref()
                        && let Some((turn_id, turn_state)) = latest_turn_anchor(&host.session)
                        && is_terminal_turn(turn_state)
                        && current.last_observed_turn.as_deref() != Some(turn_id.as_str())
                    {
                        match self
                            .collect_and_deliver_turn(&current, host, &turn_id, turn_state)
                            .await?
                        {
                            CollectOutcome::StillRunning => {}
                            CollectOutcome::Done => {
                                retry_collect = false;
                                reconciled_initial = true;
                                if let Some(refreshed) = self.store.get_link(&current.child_id).await? {
                                    current = refreshed;
                                }
                            }
                        }
                    }
                    let allow_send = reconciled_initial && !has_uncollected_terminal_turn(known.as_ref(), &current);
                    if matches!(
                        self.flush_outbox(&current, remote_sid, allow_send).await?,
                        OutboxFlush::SnapshotPending
                    ) {
                        self.reconcile_snapshot_pending(&current, known.as_ref()).await?;
                        return Ok(DriverProgress::Wait);
                    }
                }
            }
        }
    }

    async fn reconcile_snapshot_pending(
        &self,
        link: &LinkRecord,
        known: Option<&HostSession>,
    ) -> Result<(), DriverStepError> {
        let Some(host) = known else {
            return Ok(());
        };
        let Some((turn_id, turn_state)) = latest_turn_anchor(&host.session) else {
            return Ok(());
        };
        if !is_terminal_turn(turn_state) {
            return Ok(());
        }
        if link.last_observed_turn.as_deref() != Some(turn_id.as_str()) {
            let _ = self
                .collect_and_deliver_turn(link, host, &turn_id, turn_state)
                .await?;
            return Ok(());
        }
        let mut have = vec![link.start_commit.clone()];
        if let Some(prev) = &link.last_returned_commit {
            have.push(prev.clone());
        }
        let now = self.clock.now_ms();
        match self
            .remote
            .call(
                &link.remote_env,
                link.app,
                RemoteAgentsSnapshot::NAME,
                json!(RemoteAgentSnapshotParams {
                    app: Some(link.app),
                    child_id: link.child_id.clone(),
                    turn_id: turn_id.clone(),
                    start_commit: link.start_commit.clone(),
                    have,
                }),
            )
            .await
        {
            Err(error) if is_machine_removed(&error) => Err(DriverStepError::MachineRemoved(error)),
            Err(error) if is_link_failure(&error) => Err(DriverStepError::Transient(error)),
            Err(_) => Ok(()),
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
                let (returned_commit, branch_used, tip_used, last_error) = match snap.status {
                    RemoteSnapshotStatus::NoChanges => {
                        let (ret, br, tip, err, _) =
                            self.handle_no_change_snapshot(link, &snap, now).await;
                        (ret, br, tip, err)
                    }
                    RemoteSnapshotStatus::Ready | RemoteSnapshotStatus::Unknown => {
                        let (ret, br, tip, err, _) = self
                            .fetch_and_apply_return(link, &turn_id, &snap, remote_wt, now)
                            .await?;
                        (ret, br, tip, err)
                    }
                    RemoteSnapshotStatus::Refused => (
                        None,
                        None,
                        None,
                        Some(
                            snap.message
                                .or(snap.reason)
                                .unwrap_or_else(|| "changes were refused".to_owned()),
                        ),
                    ),
                };
                self.store
                    .record_silent_return(
                        &link.child_id,
                        returned_commit.as_deref(),
                        branch_used.as_deref(),
                        tip_used.as_deref(),
                        last_error.as_deref(),
                        now,
                    )
                    .await?;
                Ok(())
            }
        }
    }

    async fn flush_outbox(
        &self,
        link: &LinkRecord,
        remote_sid: &str,
        allow_send: bool,
    ) -> Result<OutboxFlush, DriverStepError> {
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
                    if !allow_send {
                        break;
                    }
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
                        Err(error) if error.reason.as_deref() == Some("snapshot_pending") => {
                            return Ok(OutboxFlush::SnapshotPending);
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
                            self.store
                                .cancel_outbox_with_writer(
                                    Arc::clone(&self.outcomes),
                                    item.seq,
                                    link.child_id.clone(),
                                    link.parent_session_id.clone(),
                                    format!("send-refused-{}", item.seq),
                                    delivery_id,
                                    msg,
                                    now,
                                )
                                .await?;
                            self.sessions.reports_ready().await;
                        }
                        Err(error) => return Err(DriverStepError::Transient(error)),
                    }
                }
            }
        }
        Ok(OutboxFlush::Ok)
    }

    async fn handle_runner_session_deleted(
        &self,
        link: &LinkRecord,
    ) -> Result<DriverProgress, DriverStepError> {
        let Some(fresh) = self.store.get_link(&link.child_id).await? else {
            return Ok(DriverProgress::Done);
        };
        if fresh.state == RemoteChildState::Archiving {
            return Ok(DriverProgress::Continue);
        }
        if fresh.state == RemoteChildState::Archived {
            return Ok(DriverProgress::Done);
        }
        let now = self.clock.now_ms();
        let turn_id = "deleted-session";
        let mut have = vec![fresh.start_commit.clone()];
        if let Some(prev) = &fresh.last_returned_commit {
            have.push(prev.clone());
        }
        let mut returned_commit = None;
        let mut branch_used = None;
        let mut tip_used = None;
        let mut changes_note = String::new();
        let mut had_return_error = false;

        match self
            .remote
            .call(
                &fresh.remote_env,
                fresh.app,
                RemoteAgentsSnapshot::NAME,
                json!(RemoteAgentSnapshotParams {
                    app: Some(fresh.app),
                    child_id: fresh.child_id.clone(),
                    turn_id: turn_id.to_owned(),
                    start_commit: fresh.start_commit.clone(),
                    have,
                }),
            )
            .await
        {
            Err(error) if is_machine_removed(&error) => {
                return Err(DriverStepError::MachineRemoved(error));
            }
            Err(error) if is_link_failure(&error) => {
                return Err(DriverStepError::Transient(error));
            }
            Err(error) => {
                had_return_error = true;
                changes_note = format!("\n\nChanges not returned: {}", error.message);
            }
            Ok(snap_val) => {
                let snap: RemoteAgentSnapshotResult =
                    serde_json::from_value(snap_val).map_err(|e| {
                        DriverStepError::Transient(BackendError::new(
                            ErrorCode::Internal,
                            format!("cannot decode remoteAgents.snapshot: {e}"),
                        ))
                    })?;
                let remote_wt = snap
                    .worktree_path
                    .as_deref()
                    .unwrap_or("the remote worktree");
                match snap.status {
                    RemoteSnapshotStatus::Ready | RemoteSnapshotStatus::Unknown => {
                        let (ret, br, tip, err, text) = self
                            .fetch_and_apply_return(&fresh, turn_id, &snap, remote_wt, now)
                            .await?;
                        returned_commit = ret;
                        branch_used = br;
                        tip_used = tip;
                        if err.is_some() {
                            had_return_error = true;
                        }
                        changes_note = format!("\n\n{text}");
                    }
                    RemoteSnapshotStatus::Refused => {
                        had_return_error = true;
                        let why = snap
                            .message
                            .or(snap.reason)
                            .unwrap_or_else(|| "changes were refused".to_owned());
                        changes_note = format!("\n\nChanges not returned: {why}");
                    }
                    RemoteSnapshotStatus::NoChanges => {}
                }
            }
        }

        let reason = format!("remote session was deleted on {}", fresh.machine_name);
        let was_idle_and_clean = fresh.state == RemoteChildState::Idle
            && fresh.current_turn.is_none()
            && returned_commit.is_none()
            && branch_used.is_none()
            && !had_return_error;
        if was_idle_and_clean {
            self.store
                .mark_session_deleted_quiet(&fresh.child_id, reason, now)
                .await?;
            self.publish_links(fresh.app).await;
            return Ok(DriverProgress::Done);
        }

        let msg = AgentMessage {
            version: 1,
            kind: AgentMessageKind::Outcome,
            from: fresh.child_id.clone(),
            to: fresh.parent_session_id.clone(),
            origin: Some(Actor::daemon()),
            status: Some(AgentMessageStatus::Failed),
            delivery_id: Some(format!("remote:{}:{turn_id}", fresh.child_id)),
            body: format!(
                "Remote child `{}` on {} failed: {reason}.{changes_note}",
                fresh.title, fresh.machine_name
            ),
            ..AgentMessage::default()
        };
        self.store
            .record_session_deleted_outcome_with_writer(
                Arc::clone(&self.outcomes),
                fresh.child_id.clone(),
                fresh.parent_session_id.clone(),
                turn_id.to_owned(),
                returned_commit,
                branch_used,
                tip_used,
                reason,
                msg,
                now,
            )
            .await?;
        self.sessions.reports_ready().await;
        self.publish_links(fresh.app).await;
        Ok(DriverProgress::Done)
    }

    pub(super) async fn collect_and_deliver_turn(
        &self,
        link: &LinkRecord,
        host: &HostSession,
        turn_id: &str,
        turn_state: TurnState,
    ) -> Result<CollectOutcome, DriverStepError> {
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
            Err(error) if error.reason.as_deref() == Some("session_running") => {
                return Ok(CollectOutcome::StillRunning);
            }
            Err(error) if is_link_failure(&error) => {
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
                    RemoteSnapshotStatus::NoChanges => {
                        self.handle_no_change_snapshot(link, &snap, now).await
                    }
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
        Ok(CollectOutcome::Done)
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
        SessionSync::Unknown => None,
    }
}

fn has_uncollected_terminal_turn(known: Option<&HostSession>, link: &LinkRecord) -> bool {
    let Some(host) = known else {
        return false;
    };
    let Some((turn_id, turn_state)) = latest_turn_anchor(&host.session) else {
        return false;
    };
    is_terminal_turn(turn_state) && link.last_observed_turn.as_deref() != Some(turn_id.as_str())
}

fn will_wake_for_own_work(host: &HostSession) -> bool {
    !host.session.background_tasks.is_empty()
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
