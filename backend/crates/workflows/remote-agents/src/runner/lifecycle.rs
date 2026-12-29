use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use minicode_jobs::policy::UPLOAD_CHUNK_BYTES;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{CommandId, SessionId};
use minicode_protocol::Method;
use minicode_protocol::remote_agents::{
    RemoteAgentArchiveParams, RemoteAgentArchiveResult, RemoteAgentBundleGetParams,
    RemoteAgentBundleGetResult, RemoteAgentReturnAckParams, RemoteAgentReturnAckResult,
    RemoteAgentSnapshotParams, RemoteAgentSnapshotResult, RemoteSnapshotStatus,
};
use minicode_protocol::sessions::{SessionStatus, SessionsCancel, TurnState};
use minicode_runtime::CallContext;
use minicode_sessions::api::{CommandContext, SessionPatch};
use serde_json::json;
use uuid::Uuid;

use super::{io_err, join_err, validate_child_id};
use crate::changes::snapshot_and_validate_turn;
use crate::service::RemoteAgentsService;
use crate::turn::latest_turn_anchor;

impl RemoteAgentsService {
    pub async fn runner_snapshot(
        &self,
        ctx: &CallContext,
        params: RemoteAgentSnapshotParams,
    ) -> Result<RemoteAgentSnapshotResult, BackendError> {
        let app = self.require_bridge(ctx, params.app.as_ref())?;
        validate_child_id(&params.child_id)?;
        let _prepare_guard = self.prepare_lock.lock().await;
        let checkout = self.require_runner_checkout(app, &params.child_id).await?;
        let session_id = Self::require_runner_session_id(&checkout, &params.child_id)?;
        if let Some(session) = self.sessions.session(app, &SessionId(session_id)).await? {
            let turn_running = latest_turn_anchor(&session.session)
                .is_some_and(|(_, st)| st == TurnState::Running);
            if session.status == SessionStatus::Running || turn_running {
                return Err(BackendError::new(
                    ErrorCode::Conflict,
                    "remote child session is still running; wait for turn to finish before snapshot",
                )
                .with_reason("session_running"));
            }
        }
        let result = snapshot_and_validate_turn(
            &self.git,
            &self.checkouts,
            &checkout.workspace_key,
            Path::new(&checkout.worktree_path),
            &params.child_id,
            &params.turn_id,
            &params.start_commit,
            &params.have,
        )
        .await?;
        let now = self.clock.now_ms();
        if let Some(commit) = &result.commit {
            self.store
                .record_checkout_snapshot(&params.child_id, &params.turn_id, commit, now)
                .await?;
            if result.status == RemoteSnapshotStatus::NoChanges {
                self.store
                    .mark_checkout_returned(&params.child_id, commit, now)
                    .await?;
            }
        }
        crate::origin::test_pause("remote_agents.runner.after_snapshot").await;
        Ok(result)
    }

    pub async fn runner_bundle_get(
        &self,
        ctx: &CallContext,
        params: RemoteAgentBundleGetParams,
    ) -> Result<RemoteAgentBundleGetResult, BackendError> {
        let app = self.require_bridge(ctx, params.app.as_ref())?;
        validate_child_id(&params.child_id)?;
        let _checkout = self.require_runner_checkout(app, &params.child_id).await?;
        let path = self
            .checkouts
            .return_bundle_path(&params.child_id, &params.turn_id);
        let offset = params.offset;
        let cap = params
            .limit
            .map(|n| (n as usize).clamp(1, UPLOAD_CHUNK_BYTES))
            .unwrap_or(UPLOAD_CHUNK_BYTES);
        let (bytes, eof) =
            tokio::task::spawn_blocking(move || -> Result<(Vec<u8>, bool), BackendError> {
                let mut file = File::open(&path).map_err(|_| {
                    BackendError::new(ErrorCode::NotFound, "return bundle was not found")
                })?;
                let size = file.metadata().map_err(io_err)?.len();
                let start = offset.min(size);
                file.seek(SeekFrom::Start(start)).map_err(io_err)?;
                let mut buf = vec![0_u8; cap];
                let n = file.read(&mut buf).map_err(io_err)?;
                buf.truncate(n);
                let eof = start + (n as u64) >= size;
                Ok((buf, eof))
            })
            .await
            .map_err(join_err)??;
        let next_offset = offset + bytes.len() as u64;
        Ok(RemoteAgentBundleGetResult {
            data_base64: BASE64.encode(&bytes),
            next_offset,
            eof,
        })
    }

    pub async fn runner_return_ack(
        &self,
        ctx: &CallContext,
        params: RemoteAgentReturnAckParams,
    ) -> Result<RemoteAgentReturnAckResult, BackendError> {
        let app = self.require_bridge(ctx, params.app.as_ref())?;
        validate_child_id(&params.child_id)?;
        let _checkout = self.require_runner_checkout(app, &params.child_id).await?;
        let now = self.clock.now_ms();
        self.store
            .mark_checkout_returned(&params.child_id, &params.commit, now)
            .await?;
        let bundle_path = self
            .checkouts
            .return_bundle_path(&params.child_id, &params.turn_id);
        let _ = tokio::task::spawn_blocking(move || fs::remove_file(bundle_path)).await;
        Ok(RemoteAgentReturnAckResult { ok: true })
    }

    pub async fn runner_archive(
        &self,
        ctx: &CallContext,
        params: RemoteAgentArchiveParams,
    ) -> Result<RemoteAgentArchiveResult, BackendError> {
        let app = self.require_bridge(ctx, params.app.as_ref())?;
        validate_child_id(&params.child_id)?;
        let _prepare_guard = self.prepare_lock.lock().await;
        let now = self.clock.now_ms();
        self.store
            .insert_tombstone(&params.child_id, app, now)
            .await?;
        let Some(checkout) = self.store.checkout_by_child(&params.child_id).await? else {
            let rm_dir = self.checkouts.upload_dir(&params.child_id);
            let _ = tokio::task::spawn_blocking(move || fs::remove_dir_all(rm_dir)).await;
            return Ok(RemoteAgentArchiveResult {
                archived: true,
                checkout_released: true,
                kept_reason: None,
                session_id: None,
            });
        };
        if checkout.app != Some(app) {
            return Err(BackendError::new(
                ErrorCode::NotFound,
                format!("remote child {} was not found on runner", params.child_id),
            ));
        }
        let force_allowed = params.force && params.caller_is_user;
        let running = match &checkout.session_id {
            Some(sid) => self
                .sessions
                .summary_any_app(&SessionId(sid.clone()))
                .await
                .ok()
                .flatten()
                .is_some_and(|s| s.status == SessionStatus::Running),
            None => false,
        };
        if running && !force_allowed {
            return Ok(RemoteAgentArchiveResult {
                archived: false,
                checkout_released: false,
                kept_reason: Some("remote child is still running".to_owned()),
                session_id: checkout.session_id.clone(),
            });
        }
        if let Some(sid) = &checkout.session_id {
            if running {
                let cancel_ctx = CommandContext::system(
                    CommandId(format!("remote-arch-stop-{}", Uuid::new_v4().simple())),
                    app,
                );
                let _ = self
                    .sessions
                    .command(
                        SessionsCancel::NAME,
                        json!({ "sessionId": sid }),
                        cancel_ctx,
                    )
                    .await;
            }
            let _ = self
                .sessions
                .update_session(
                    app,
                    &SessionId(sid.clone()),
                    SessionPatch {
                        archived: Some(true),
                        ..SessionPatch::default()
                    },
                )
                .await;
        }
        let unreturned = if force_allowed || checkout.released {
            false
        } else {
            let baseline = checkout
                .last_returned_commit
                .as_deref()
                .or(checkout.start_commit.as_deref());
            self.checkouts
                .worktree_has_unreturned_changes(Path::new(&checkout.worktree_path), baseline)
                .await
        };
        let can_release = (!unreturned && !running) || force_allowed;
        self.store
            .mark_checkout_archived(&params.child_id, can_release, now)
            .await?;
        if can_release {
            self.checkouts
                .cleanup_released_checkout(
                    &checkout.workspace_key,
                    &params.child_id,
                    &checkout.branch_name,
                    Path::new(&checkout.worktree_path),
                )
                .await;
        }
        self.sync_runner_guards().await;
        Ok(RemoteAgentArchiveResult {
            archived: true,
            checkout_released: can_release,
            kept_reason: (!can_release)
                .then(|| "checkout kept until latest changes are returned to origin".to_owned()),
            session_id: checkout.session_id,
        })
    }

    pub(crate) async fn sync_runner_guards(&self) {
        let active = self.active_runner_children().await.unwrap_or_default();
        let mut live = self.live.lock().await;
        let active_ids: std::collections::HashSet<String> =
            active.iter().map(|c| c.child_id.clone()).collect();
        live.runner_leases.retain(|id, _| active_ids.contains(id));
        for child in &active {
            if !live.runner_leases.contains_key(&child.child_id)
                && let Ok(lease) = self
                    .fence
                    .admit(crate::WORK_REMOTE_AGENTS, &child.child_id)
                    .await
            {
                live.runner_leases.insert(child.child_id.clone(), lease);
            }
        }
        if live.runner_leases.is_empty() {
            live.awake_guard = None;
        } else if live.awake_guard.is_none() {
            match self.awake.acquire("Minicode remote agent running") {
                Ok(guard) => live.awake_guard = Some(guard),
                Err(error) => tracing::warn!(
                    event = "remote_agents.awake",
                    subsystem = "remote_agents",
                    "cannot acquire idle-sleep assertion: {error}"
                ),
            }
        }
    }
}
