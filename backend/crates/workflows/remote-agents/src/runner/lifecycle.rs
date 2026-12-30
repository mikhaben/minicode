use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use minicode_jobs::policy::UPLOAD_CHUNK_BYTES;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{CommandId, SessionId, testing};
use minicode_protocol::Method;
use minicode_protocol::remote_agents::{
    RemoteAgentArchiveParams, RemoteAgentArchiveResult, RemoteAgentBundleGetParams,
    RemoteAgentBundleGetResult, RemoteAgentReturnAckParams, RemoteAgentReturnAckResult,
    RemoteAgentSnapshotParams, RemoteAgentSnapshotResult, RemoteSnapshotStatus,
};
use minicode_protocol::sessions::{AttrValue, SessionStatus, SessionsCancel, TurnState};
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
        let snap_res = if testing::fault("remote_agents.runner.fail_snapshot_once") {
            static FAILED_SNAP_ONCE: AtomicBool = AtomicBool::new(false);
            if !FAILED_SNAP_ONCE.swap(true, Ordering::SeqCst) {
                Err(BackendError::new(
                    ErrorCode::Internal,
                    "simulated hard snapshot failure",
                ))
            } else {
                snapshot_and_validate_turn(
                    &self.git,
                    &self.checkouts,
                    &checkout.workspace_key,
                    Path::new(&checkout.worktree_path),
                    &params.child_id,
                    &params.turn_id,
                    &params.start_commit,
                    &params.have,
                )
                .await
            }
        } else {
            snapshot_and_validate_turn(
                &self.git,
                &self.checkouts,
                &checkout.workspace_key,
                Path::new(&checkout.worktree_path),
                &params.child_id,
                &params.turn_id,
                &params.start_commit,
                &params.have,
            )
            .await
        };
        let now = self.clock.now_ms();
        let result = match snap_res {
            Ok(result) => result,
            Err(error) => {
                let _ = self
                    .store
                    .record_checkout_snapshot(&params.child_id, &params.turn_id, None, now)
                    .await;
                return Err(error);
            }
        };
        self.store
            .record_checkout_snapshot(
                &params.child_id,
                &params.turn_id,
                result.commit.as_deref(),
                now,
            )
            .await?;
        if result.status == RemoteSnapshotStatus::NoChanges
            && let Some(commit) = &result.commit
        {
            self.store
                .mark_checkout_returned(&params.child_id, commit, now)
                .await?;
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
        if let Some(completed) = self
            .store
            .completed_archive_result(&params.child_id)
            .await?
        {
            return Ok(completed);
        }
        let now = self.clock.now_ms();
        self.store
            .insert_tombstone(&params.child_id, app, now)
            .await?;
        let Some(checkout) = self.store.checkout_by_child(&params.child_id).await? else {
            let rm_dir = self.checkouts.upload_dir(&params.child_id);
            let _ = tokio::task::spawn_blocking(move || fs::remove_dir_all(rm_dir)).await;
            let result = RemoteAgentArchiveResult {
                archived: true,
                checkout_released: true,
                kept_reason: None,
                session_id: None,
            };
            self.store
                .complete_checkout_release(&params.child_id, app, &result, now)
                .await?;
            return Ok(result);
        };
        if checkout.app != Some(app) {
            return Err(BackendError::new(
                ErrorCode::NotFound,
                format!("remote child {} was not found on runner", params.child_id),
            ));
        }
        if checkout.released {
            let result = RemoteAgentArchiveResult {
                archived: true,
                checkout_released: true,
                kept_reason: None,
                session_id: checkout.session_id,
            };
            self.store
                .complete_checkout_release(&params.child_id, app, &result, now)
                .await?;
            return Ok(result);
        }
        let force_allowed = params.force && params.caller_is_user;
        let summary = match &checkout.session_id {
            Some(sid) => {
                self.sessions
                    .summary_any_app(&SessionId(sid.clone()))
                    .await?
            }
            None => None,
        };
        let running = summary
            .as_ref()
            .is_some_and(|s| s.status == SessionStatus::Running);
        if running && !force_allowed {
            return Ok(RemoteAgentArchiveResult {
                archived: false,
                checkout_released: false,
                kept_reason: Some("remote child is still running".to_owned()),
                session_id: checkout.session_id.clone(),
            });
        }
        if let (Some(sid), Some(_)) = (&checkout.session_id, &summary) {
            if running {
                let cancel_ctx = CommandContext::system(
                    CommandId(format!("remote-arch-stop-{}", Uuid::new_v4().simple())),
                    app,
                );
                match self
                    .sessions
                    .command(
                        SessionsCancel::NAME,
                        json!({ "sessionId": sid }),
                        cancel_ctx,
                    )
                    .await
                {
                    Ok(_) => {}
                    Err(error)
                        if error.code == ErrorCode::NotFound
                            || error.reason.as_deref() == Some("not_running") => {}
                    Err(error) => return Err(error),
                }
                let stop_deadline = tokio::time::Instant::now() + Duration::from_secs(2);
                while tokio::time::Instant::now() < stop_deadline {
                    let cur = self
                        .sessions
                        .summary_any_app(&SessionId(sid.clone()))
                        .await?;
                    if cur.is_none_or(|s| s.status != SessionStatus::Running) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }
            match self
                .sessions
                .update_session(
                    app,
                    &SessionId(sid.clone()),
                    SessionPatch {
                        archived: Some(true),
                        ..SessionPatch::default()
                    },
                )
                .await
            {
                Ok(_) => {}
                Err(error) if error.code == ErrorCode::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        let baseline = checkout
            .last_returned_commit
            .as_deref()
            .or(checkout.start_commit.as_deref());
        if checkout.discard_cleaning {
            let still_dirty = self
                .checkouts
                .worktree_has_unreturned_changes(Path::new(&checkout.worktree_path), baseline)
                .await;
            if still_dirty {
                if let (Some(sid), Some(_)) = (&checkout.session_id, &summary) {
                    let mut revert = BTreeMap::new();
                    revert.insert("checkout_released".to_owned(), None);
                    match self
                        .attributes
                        .patch(
                            app,
                            &SessionId(sid.clone()),
                            CommandId(format!(
                                "checkout-released:interrupted:{}:{now}",
                                params.child_id
                            )),
                            revert,
                        )
                        .await
                    {
                        Ok(_) => {}
                        Err(error) if error.code == ErrorCode::NotFound => {}
                        Err(error) => return Err(error),
                    }
                }
                self.store
                    .clear_checkout_discard_cleaning(&params.child_id, now)
                    .await?;
                self.sync_runner_guards().await;
                return Ok(RemoteAgentArchiveResult {
                    archived: true,
                    checkout_released: false,
                    kept_reason: Some(
                        "previous discard cleanup did not finish; checkout kept for a new decision"
                            .to_owned(),
                    ),
                    session_id: checkout.session_id,
                });
            }
        }
        let unreturned_before_freeze = if force_allowed {
            false
        } else {
            self.checkouts
                .worktree_has_unreturned_changes(Path::new(&checkout.worktree_path), baseline)
                .await
        };
        if unreturned_before_freeze {
            self.store
                .mark_checkout_archived(&params.child_id, false, now)
                .await?;
            self.sync_runner_guards().await;
            return Ok(RemoteAgentArchiveResult {
                archived: true,
                checkout_released: false,
                kept_reason: Some(
                    "checkout kept until latest changes are returned to origin".to_owned(),
                ),
                session_id: checkout.session_id,
            });
        }
        if let (Some(sid), Some(_)) = (&checkout.session_id, &summary) {
            let mut changes = BTreeMap::new();
            changes.insert("checkout_released".to_owned(), Some(AttrValue::Bool(true)));
            match self
                .attributes
                .patch(
                    app,
                    &SessionId(sid.clone()),
                    CommandId(format!("checkout-released:archive:{}", params.child_id)),
                    changes,
                )
                .await
            {
                Ok(_) => {}
                Err(error) if error.code == ErrorCode::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        let still_running = match &checkout.session_id {
            Some(sid) => self
                .sessions
                .summary_any_app(&SessionId(sid.clone()))
                .await?
                .is_some_and(|s| s.status == SessionStatus::Running),
            None => false,
        };
        let still_unreturned = if force_allowed {
            false
        } else {
            self.checkouts
                .worktree_has_unreturned_changes(Path::new(&checkout.worktree_path), baseline)
                .await
        };
        if still_running || still_unreturned {
            if let (Some(sid), Some(_)) = (&checkout.session_id, &summary) {
                let mut revert = BTreeMap::new();
                revert.insert("checkout_released".to_owned(), None);
                match self
                    .attributes
                    .patch(
                        app,
                        &SessionId(sid.clone()),
                        CommandId(format!("checkout-released:keep:{}:{now}", params.child_id)),
                        revert,
                    )
                    .await
                {
                    Ok(_) => {}
                    Err(error) if error.code == ErrorCode::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
            let reason = if still_running {
                "remote child is still running"
            } else {
                "checkout kept until latest changes are returned to origin"
            };
            self.store
                .mark_checkout_archived(&params.child_id, false, now)
                .await?;
            self.sync_runner_guards().await;
            return Ok(RemoteAgentArchiveResult {
                archived: true,
                checkout_released: false,
                kept_reason: Some(reason.to_owned()),
                session_id: checkout.session_id,
            });
        }
        self.store
            .mark_checkout_discard_cleaning(&params.child_id, now)
            .await?;
        crate::origin::test_pause("remote_agents.runner.before_archive_cleanup").await;
        let discard_commit = force_allowed.then_some(baseline).flatten();
        self.checkouts
            .cleanup_released_checkout(
                &checkout.workspace_key,
                &params.child_id,
                &checkout.branch_name,
                Path::new(&checkout.worktree_path),
                discard_commit,
            )
            .await?;
        let result = RemoteAgentArchiveResult {
            archived: true,
            checkout_released: true,
            kept_reason: None,
            session_id: checkout.session_id,
        };
        self.store
            .complete_checkout_release(&params.child_id, app, &result, now)
            .await?;
        self.sync_runner_guards().await;
        crate::origin::test_pause("remote_agents.runner.after_archive_cleanup").await;
        Ok(result)
    }

    pub(crate) async fn sync_runner_guards(&self) {
        let active = match self.active_runner_children().await {
            Ok(active) => active,
            Err(error) => {
                tracing::warn!(
                    event = "remote_agents.guards",
                    subsystem = "remote_agents",
                    "cannot read active runner children: {}",
                    error.message
                );
                return;
            }
        };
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
