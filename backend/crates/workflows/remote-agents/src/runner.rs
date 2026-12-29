use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use minicode_jobs::policy::{JOB_BUNDLE_BYTES, REMOTE_DISK_MIN_FREE_BYTES, UPLOAD_CHUNK_BYTES};
use minicode_jobs::snapshot::sha256_file;
use minicode_jobs::workspace::WorkspaceManager;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{CommandId, LimitExceeded, SessionId};
use minicode_protocol::remote_agents::{
    RemoteAgentActiveChild, RemoteAgentArchiveParams, RemoteAgentArchiveResult,
    RemoteAgentBundleGetParams, RemoteAgentBundleGetResult, RemoteAgentPreflightParams,
    RemoteAgentPreflightResult, RemoteAgentPrepareParams, RemoteAgentPrepareResult,
    RemoteAgentReturnAckParams, RemoteAgentReturnAckResult, RemoteAgentSnapshotParams,
    RemoteAgentSnapshotResult, RemoteAgentSourceHaveParams, RemoteAgentSourceHaveResult,
    RemoteAgentSourcePutParams, RemoteAgentSourcePutResult, RemoteAgentStatusParams,
    RemoteAgentStatusResult, RemoteAgentTurnSendParams, RemoteAgentTurnSendResult,
    RemoteAgentTurnStopParams, RemoteAgentTurnStopResult, RemoteSnapshotStatus,
};
use minicode_protocol::sessions::{
    AgentModeSetting, AttrValue, Block, SessionStatus, SessionsCancel, SessionsCreate,
    SessionsSend, SessionsSteer,
};
use minicode_protocol::settings::{SettingChange, SettingKey};
use minicode_protocol::{AppId, ClientKind, HarnessId, Method};
use minicode_runtime::CallContext;
use minicode_runtime::storage::StorageUse;
use minicode_sessions::api::{CommandContext, SessionPatch};
use serde_json::json;
use uuid::Uuid;

use crate::changes::snapshot_and_validate_turn;
use crate::checkouts::{REMOTE_AGENT_CHECKOUTS, REMOTE_AGENT_DEFAULT_LIMIT};
use crate::service::RemoteAgentsService;
use crate::store::CheckoutRecord;

impl RemoteAgentsService {
    fn require_bridge(
        &self,
        ctx: &CallContext,
        app: Option<&AppId>,
    ) -> Result<AppId, BackendError> {
        if ctx.client.kind != ClientKind::Bridge {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "remote agent runner methods accept only bridge connections",
            )
            .with_reason("bridge_only"));
        }
        app.copied().ok_or_else(|| {
            BackendError::new(
                ErrorCode::BadRequest,
                "bridge calls must specify an explicit app",
            )
            .with_reason("app_required")
        })
    }

    async fn read_runner_settings(&self) -> Result<(bool, u32), BackendError> {
        let values = self
            .settings
            .values(vec![
                SettingKey::AgentsAcceptRemote,
                SettingKey::AgentsRemoteLimit,
            ])
            .await?;
        let mut accept = false;
        let mut limit = REMOTE_AGENT_DEFAULT_LIMIT;
        for change in values {
            match change {
                SettingChange::AgentsAcceptRemote(v) => accept = v,
                SettingChange::AgentsRemoteLimit(v) => limit = v.clamp(1, 8),
                _ => {}
            }
        }
        Ok((accept, limit))
    }

    async fn require_accept_agents(&self) -> Result<u32, BackendError> {
        let (accept, limit) = self.read_runner_settings().await?;
        if !accept {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "this machine does not accept remote agents; turn on Accept agents in Settings > Machines",
            )
            .with_reason("runner_agents_refused"));
        }
        Ok(limit)
    }

    async fn active_runner_children(&self) -> Result<Vec<RemoteAgentActiveChild>, BackendError> {
        let checkouts = self.store.list_all_checkouts().await?;
        let mut active = Vec::new();
        for rec in checkouts {
            let (Some(child_id), Some(session_id)) = (rec.child_id, rec.session_id) else {
                continue;
            };
            if rec.released {
                continue;
            }
            if let Ok(Some(summary)) = self
                .sessions
                .summary_any_app(&SessionId(session_id.clone()))
                .await
                && summary.status == SessionStatus::Running
            {
                active.push(RemoteAgentActiveChild {
                    child_id,
                    session_id,
                    title: summary.title,
                });
            }
        }
        Ok(active)
    }

    async fn check_runner_limit(
        &self,
        limit: u32,
        ignore_child: Option<&str>,
    ) -> Result<u32, BackendError> {
        let active = self.active_runner_children().await?;
        let others: Vec<&RemoteAgentActiveChild> = active
            .iter()
            .filter(|c| ignore_child != Some(c.child_id.as_str()))
            .collect();
        if others.len() as u32 >= limit {
            let names: Vec<String> = others
                .iter()
                .map(|c| format!("{} ({})", c.title, c.child_id))
                .collect();
            return Err(BackendError::new(
                ErrorCode::Conflict,
                format!(
                    "remote agent limit reached (agents.remoteLimit={limit}): running {}",
                    names.join(", ")
                ),
            )
            .with_reason("remote_agent_limit"));
        }
        Ok(active.len() as u32)
    }

    async fn check_runner_disk(&self, needed: u64) -> Result<(), BackendError> {
        self.storage.admit(StorageUse::AgentSession)?;
        let free = self
            .storage
            .current()
            .map(|s| s.available_bytes)
            .or_else(|| minicode_platform::fs::available_space(&self.data_dir).ok());
        let min_free = REMOTE_DISK_MIN_FREE_BYTES.saturating_add(needed);
        if let Some(free) = free
            && free < min_free
        {
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                format!(
                    "runner disk space too low: {free} bytes free, need at least {min_free} bytes"
                ),
            )
            .with_reason("runner_disk_low"));
        }
        Ok(())
    }

    async fn check_harness_and_model(
        &self,
        harness: HarnessId,
        model: Option<&str>,
    ) -> Result<(Vec<HarnessId>, String), BackendError> {
        let ready = self.sessions.harnesses();
        if !ready.contains(&harness) {
            let ready_names: Vec<&str> = ready.iter().map(|h| h.as_str()).collect();
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                format!(
                    "harness {} is unavailable on this machine (ready: {})",
                    harness.as_str(),
                    if ready_names.is_empty() {
                        "none".to_owned()
                    } else {
                        ready_names.join(", ")
                    }
                ),
            )
            .with_reason("harness_unavailable"));
        }
        let catalog = self.sessions.catalog(None, Some(&[harness])).await?;
        let listed = catalog.models.get(&harness).cloned().unwrap_or_default();
        let chosen = if let Some(requested) = model {
            if !listed.is_empty() && !listed.iter().any(|m| m.id == requested) {
                return Err(BackendError::new(
                    ErrorCode::BadRequest,
                    format!(
                        "model {requested} is not available for {} on this machine",
                        harness.as_str()
                    ),
                )
                .with_reason("model_unavailable"));
            }
            requested.to_owned()
        } else {
            listed.first().map(|m| m.id.clone()).ok_or_else(|| {
                BackendError::new(
                    ErrorCode::Unavailable,
                    format!(
                        "no models available for {} on this machine",
                        harness.as_str()
                    ),
                )
                .with_reason("model_unavailable")
            })?
        };
        Ok((ready, chosen))
    }

    pub async fn local_status(&self) -> Result<RemoteAgentStatusResult, BackendError> {
        let (accept_remote, limit) = self.read_runner_settings().await?;
        let active_children = self.active_runner_children().await?;
        let ready_harnesses = self.sessions.harnesses();
        Ok(RemoteAgentStatusResult {
            accept_remote,
            limit,
            active_count: active_children.len() as u32,
            active_children,
            ready_harnesses,
        })
    }

    pub async fn runner_status(
        &self,
        _ctx: &CallContext,
        _params: RemoteAgentStatusParams,
    ) -> Result<RemoteAgentStatusResult, BackendError> {
        self.local_status().await
    }

    pub async fn runner_preflight(
        &self,
        ctx: &CallContext,
        params: RemoteAgentPreflightParams,
    ) -> Result<RemoteAgentPreflightResult, BackendError> {
        let _app = self.require_bridge(ctx, params.app.as_ref())?;
        WorkspaceManager::validate_key(&params.workspace_key)?;
        let limit = self.require_accept_agents().await?;
        let active_count = self.check_runner_limit(limit, None).await?;
        if let Some(bytes) = params.bundle_bytes
            && bytes > JOB_BUNDLE_BYTES
        {
            return Err(BackendError::limit(
                LimitExceeded {
                    name: "job_bundle_bytes",
                    limit: JOB_BUNDLE_BYTES,
                    actual: bytes,
                },
                "remote agent bundle exceeds size limit:",
            ));
        }
        self.check_runner_disk(params.bundle_bytes.unwrap_or(0))
            .await?;
        let (ready_harnesses, resolved_model) = self
            .check_harness_and_model(params.harness, params.model.as_deref())
            .await?;
        Ok(RemoteAgentPreflightResult {
            ok: true,
            ready_harnesses,
            resolved_model,
            active_count,
            limit,
        })
    }

    pub async fn runner_source_have(
        &self,
        ctx: &CallContext,
        params: RemoteAgentSourceHaveParams,
    ) -> Result<RemoteAgentSourceHaveResult, BackendError> {
        let _app = self.require_bridge(ctx, params.app.as_ref())?;
        let _limit = self.require_accept_agents().await?;
        let commits = self.checkouts.known_commits(&params.workspace_key).await?;
        Ok(RemoteAgentSourceHaveResult { commits })
    }

    pub async fn runner_source_put(
        &self,
        ctx: &CallContext,
        params: RemoteAgentSourcePutParams,
    ) -> Result<RemoteAgentSourcePutResult, BackendError> {
        let _app = self.require_bridge(ctx, params.app.as_ref())?;
        let _limit = self.require_accept_agents().await?;
        validate_child_id(&params.child_id)?;
        WorkspaceManager::validate_key(&params.workspace_key)?;
        if params.source.bytes > JOB_BUNDLE_BYTES {
            return Err(BackendError::limit(
                LimitExceeded {
                    name: "job_bundle_bytes",
                    limit: JOB_BUNDLE_BYTES,
                    actual: params.source.bytes,
                },
                "remote agent bundle exceeds size limit:",
            ));
        }
        if params.offset == 0 {
            self.check_runner_disk(params.source.bytes).await?;
        }
        let bytes = BASE64.decode(&params.data_base64).map_err(|error| {
            BackendError::new(
                ErrorCode::BadRequest,
                format!("invalid base64 chunk: {error}"),
            )
        })?;
        let next_offset = params.offset.saturating_add(bytes.len() as u64);
        if next_offset > params.source.bytes {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "bundle chunk exceeds declared length",
            )
            .with_reason("upload_size_exceeded"));
        }

        let upload_dir = self.checkouts.upload_dir(&params.child_id);
        let bundle_path = upload_dir.join("source.bundle");
        let write_path = bundle_path.clone();
        let write_offset = params.offset;
        tokio::task::spawn_blocking(move || -> Result<(), BackendError> {
            fs::create_dir_all(&upload_dir).map_err(io_err)?;
            let mut file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(write_offset == 0)
                .open(&write_path)
                .map_err(io_err)?;
            file.seek(SeekFrom::Start(write_offset)).map_err(io_err)?;
            if !bytes.is_empty() {
                file.write_all(&bytes).map_err(io_err)?;
            }
            Ok(())
        })
        .await
        .map_err(join_err)??;

        let done = params.eof || next_offset >= params.source.bytes;
        if done {
            let verify_path = bundle_path.clone();
            let expected = params.source.sha256.clone();
            tokio::task::spawn_blocking(move || -> Result<(), BackendError> {
                let actual = sha256_file(&verify_path)?;
                if actual != expected {
                    let _ = fs::remove_file(&verify_path);
                    return Err(BackendError::new(
                        ErrorCode::BadRequest,
                        format!("bundle digest mismatch: expected {expected}, got {actual}"),
                    )
                    .with_reason("upload_digest_mismatch"));
                }
                Ok(())
            })
            .await
            .map_err(join_err)??;
        }
        Ok(RemoteAgentSourcePutResult { next_offset, done })
    }

    pub async fn runner_prepare(
        &self,
        ctx: &CallContext,
        params: RemoteAgentPrepareParams,
    ) -> Result<RemoteAgentPrepareResult, BackendError> {
        let app = self.require_bridge(ctx, params.app.as_ref())?;
        validate_child_id(&params.child_id)?;
        WorkspaceManager::validate_key(&params.workspace_key)?;
        let limit = self.require_accept_agents().await?;
        let _active = self
            .check_runner_limit(limit, Some(&params.child_id))
            .await?;
        let (_, resolved_model) = self
            .check_harness_and_model(params.harness, Some(&params.model))
            .await?;

        let _prepare_guard = self.prepare_lock.lock().await;
        if let Some(existing) = self.store.checkout_by_child(&params.child_id).await?
            && let Some(session_id) = existing.session_id.clone()
        {
            let project = self
                .sessions
                .open_project(
                    self.checkouts
                        .repo_dir(&params.workspace_key)
                        .display()
                        .to_string(),
                )
                .await?;
            let send_ctx = CommandContext::system(CommandId(params.send_command_id.clone()), app);
            let _ = self
                .sessions
                .command(
                    SessionsSend::NAME,
                    json!({ "sessionId": session_id, "text": params.prompt }),
                    send_ctx,
                )
                .await?;
            self.sync_runner_guards().await;
            return Ok(RemoteAgentPrepareResult {
                session_id,
                project_id: project.id,
                worktree_cwd: existing.worktree_path,
                branch_name: existing.branch_name,
            });
        }

        let bundle_path = self
            .checkouts
            .upload_dir(&params.child_id)
            .join("source.bundle");
        if bundle_path.is_file() {
            self.checkouts
                .import_bundle(
                    &params.workspace_key,
                    &params.child_id,
                    &bundle_path,
                    &params.start_commit,
                )
                .await?;
            let rm_dir = self.checkouts.upload_dir(&params.child_id);
            let _ = tokio::task::spawn_blocking(move || fs::remove_dir_all(rm_dir)).await;
        } else {
            self.checkouts
                .pin_commit(
                    &params.workspace_key,
                    &params.child_id,
                    &params.start_commit,
                )
                .await?;
        }

        let (slot, old_session) = self.pick_free_checkout_slot(&params.workspace_key).await?;
        if let Some((old_app, old_sid)) = old_session {
            let mut changes = BTreeMap::new();
            changes.insert("checkout_released".to_owned(), Some(AttrValue::Bool(true)));
            let _ = self
                .attributes
                .patch(
                    old_app,
                    &SessionId(old_sid),
                    CommandId(format!("checkout-released:{}", params.child_id)),
                    changes,
                )
                .await;
        }

        self.check_runner_disk(0).await?;
        let (repo_dir, wt_dir) = self
            .checkouts
            .prepare_worktree(
                &params.workspace_key,
                params.repository_key.as_deref(),
                slot,
                &params.branch_name,
                &params.start_commit,
            )
            .await?;

        let project = self
            .sessions
            .open_project(repo_dir.display().to_string())
            .await?;

        let mut attrs = BTreeMap::new();
        attrs.insert("remote_child".to_owned(), AttrValue::Bool(true));
        attrs.insert(
            "child_id".to_owned(),
            AttrValue::Text(params.child_id.clone()),
        );
        let module_creation = self
            .attributes
            .creation(attrs)
            .map_err(|e| BackendError::new(ErrorCode::Internal, format!("attrs error: {e}")))?;

        let create_params = json!({
            "projectId": project.id,
            "harness": params.harness,
            "model": resolved_model,
            "modelSettings": params.model_settings,
            "runtimeMode": params.runtime_mode,
            "agentMode": AgentModeSetting::Off,
            "worktreeCwd": wt_dir.display().to_string(),
            "autoWorktreeBranch": params.branch_name,
            "presentation": { "title": params.title },
        });
        let create_ctx = CommandContext {
            module: Some(module_creation),
            ..CommandContext::system(CommandId(params.create_command_id), app)
        };
        let created = self
            .sessions
            .command(SessionsCreate::NAME, create_params, create_ctx)
            .await?;
        let session_id = created.session_id;

        let now = self.clock.now_ms();
        self.store
            .upsert_checkout(CheckoutRecord {
                workspace_key: params.workspace_key.clone(),
                slot,
                worktree_path: wt_dir.display().to_string(),
                branch_name: params.branch_name.clone(),
                child_id: Some(params.child_id.clone()),
                app: Some(app),
                session_id: Some(session_id.clone()),
                start_commit: Some(params.start_commit),
                last_turn_id: None,
                last_snapshot_commit: None,
                last_returned_commit: None,
                archived: false,
                released: false,
                updated_at: now,
            })
            .await?;

        let send_ctx = CommandContext::system(CommandId(params.send_command_id), app);
        self.sessions
            .command(
                SessionsSend::NAME,
                json!({ "sessionId": session_id, "text": params.prompt }),
                send_ctx,
            )
            .await?;

        self.sync_runner_guards().await;
        Ok(RemoteAgentPrepareResult {
            session_id,
            project_id: project.id,
            worktree_cwd: wt_dir.display().to_string(),
            branch_name: params.branch_name,
        })
    }

    async fn pick_free_checkout_slot(
        &self,
        workspace_key: &str,
    ) -> Result<(u32, Option<(AppId, String)>), BackendError> {
        let rows = self.store.list_checkouts(workspace_key).await?;
        for slot in 0..REMOTE_AGENT_CHECKOUTS {
            let Some(rec) = rows.iter().find(|r| r.slot == slot) else {
                return Ok((slot, None));
            };
            if rec.child_id.is_none() {
                return Ok((slot, None));
            }
            let running = match &rec.session_id {
                Some(sid) => self
                    .sessions
                    .summary_any_app(&SessionId(sid.clone()))
                    .await
                    .ok()
                    .flatten()
                    .is_some_and(|s| s.status == SessionStatus::Running),
                None => false,
            };
            if running {
                continue;
            }
            let reusable = rec.released || (rec.archived && !rec.has_unreturned_work());
            if reusable {
                let old = rec.app.zip(rec.session_id.clone());
                return Ok((slot, old));
            }
        }
        Err(BackendError::new(
            ErrorCode::Conflict,
            format!(
                "all remote_agent_checkouts={REMOTE_AGENT_CHECKOUTS} checkouts for this project are in use or hold unreturned work"
            ),
        )
        .with_reason("remote_agent_checkouts_full"))
    }

    pub async fn runner_turn_send(
        &self,
        ctx: &CallContext,
        params: RemoteAgentTurnSendParams,
    ) -> Result<RemoteAgentTurnSendResult, BackendError> {
        let app = self.require_bridge(ctx, params.app.as_ref())?;
        validate_child_id(&params.child_id)?;
        let limit = self.require_accept_agents().await?;
        let _active = self
            .check_runner_limit(limit, Some(&params.child_id))
            .await?;
        let checkout = self
            .store
            .checkout_by_child(&params.child_id)
            .await?
            .ok_or_else(|| {
                BackendError::new(
                    ErrorCode::NotFound,
                    format!("remote child {} was not found on runner", params.child_id),
                )
            })?;
        if checkout.released {
            return Err(BackendError::new(
                ErrorCode::Conflict,
                "this child's checkout has been released to another session",
            )
            .with_reason("checkout_released"));
        }
        let method = if params.steer {
            SessionsSteer::NAME
        } else {
            SessionsSend::NAME
        };
        let send_ctx = CommandContext::system(CommandId(params.command_id), app);
        let res = self
            .sessions
            .command(
                method,
                json!({ "sessionId": params.session_id, "text": params.text }),
                send_ctx,
            )
            .await;
        let steered = match res {
            Ok(_) => params.steer,
            Err(_) if params.steer => {
                let fallback_ctx = CommandContext::system(
                    CommandId(format!("send-fallback-{}", Uuid::new_v4().simple())),
                    app,
                );
                self.sessions
                    .command(
                        SessionsSend::NAME,
                        json!({ "sessionId": params.session_id, "text": params.text }),
                        fallback_ctx,
                    )
                    .await?;
                false
            }
            Err(error) => return Err(error),
        };
        self.sync_runner_guards().await;
        Ok(RemoteAgentTurnSendResult {
            session_id: params.session_id,
            steered,
        })
    }

    pub async fn runner_turn_stop(
        &self,
        ctx: &CallContext,
        params: RemoteAgentTurnStopParams,
    ) -> Result<RemoteAgentTurnStopResult, BackendError> {
        let app = self.require_bridge(ctx, params.app.as_ref())?;
        validate_child_id(&params.child_id)?;
        if let Some(target_turn) = params.target_turn.as_deref()
            && let Ok(Some(session)) = self
                .sessions
                .session(app, &SessionId(params.session_id.clone()))
                .await
        {
            let latest_turn_id = session
                .session
                .blocks
                .iter()
                .rev()
                .find_map(|b| match &**b {
                    Block::User(u) => Some(u.id.as_str()),
                    _ => None,
                });
            if latest_turn_id.is_some_and(|cur| cur != target_turn) {
                return Ok(RemoteAgentTurnStopResult {
                    session_id: params.session_id,
                    stopped: false,
                });
            }
        }
        let cancel_ctx = CommandContext::system(
            CommandId(format!("remote-stop-{}", Uuid::new_v4().simple())),
            app,
        );
        let stopped = match self
            .sessions
            .command(
                SessionsCancel::NAME,
                json!({ "sessionId": params.session_id }),
                cancel_ctx,
            )
            .await
        {
            Ok(_) => true,
            Err(error) if error.reason.as_deref() == Some("stale_run") => false,
            Err(error) => return Err(error),
        };
        self.sync_runner_guards().await;
        Ok(RemoteAgentTurnStopResult {
            session_id: params.session_id,
            stopped,
        })
    }

    pub async fn runner_snapshot(
        &self,
        ctx: &CallContext,
        params: RemoteAgentSnapshotParams,
    ) -> Result<RemoteAgentSnapshotResult, BackendError> {
        let _app = self.require_bridge(ctx, params.app.as_ref())?;
        validate_child_id(&params.child_id)?;
        let checkout = self
            .store
            .checkout_by_child(&params.child_id)
            .await?
            .ok_or_else(|| {
                BackendError::new(
                    ErrorCode::NotFound,
                    format!("remote child {} was not found on runner", params.child_id),
                )
            })?;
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
        Ok(result)
    }

    pub async fn runner_bundle_get(
        &self,
        ctx: &CallContext,
        params: RemoteAgentBundleGetParams,
    ) -> Result<RemoteAgentBundleGetResult, BackendError> {
        let _app = self.require_bridge(ctx, params.app.as_ref())?;
        validate_child_id(&params.child_id)?;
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
        let _app = self.require_bridge(ctx, params.app.as_ref())?;
        validate_child_id(&params.child_id)?;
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
        let Some(checkout) = self.store.checkout_by_child(&params.child_id).await? else {
            return Ok(RemoteAgentArchiveResult {
                archived: true,
                checkout_released: true,
                kept_reason: None,
            });
        };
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
        let unreturned = checkout.has_unreturned_work();
        let can_release = (!unreturned && !running) || force_allowed;
        let now = self.clock.now_ms();
        self.store
            .mark_checkout_archived(&params.child_id, can_release, now)
            .await?;
        if can_release {
            self.checkouts
                .remove_pin_ref(&checkout.workspace_key, &params.child_id)
                .await;
        }
        self.sync_runner_guards().await;
        Ok(RemoteAgentArchiveResult {
            archived: true,
            checkout_released: can_release,
            kept_reason: (!can_release)
                .then(|| "checkout kept until latest changes are returned to origin".to_owned()),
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

pub(crate) fn validate_child_id(id: &str) -> Result<(), BackendError> {
    let ok = (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    if !ok {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            "childId must be 1 to 128 ASCII letters, digits, '-' or '_'",
        )
        .with_reason("child_id_invalid"));
    }
    Ok(())
}

fn io_err(error: std::io::Error) -> BackendError {
    BackendError::new(ErrorCode::Internal, format!("runner I/O error: {error}"))
}

fn join_err(error: tokio::task::JoinError) -> BackendError {
    BackendError::new(ErrorCode::Internal, format!("runner task failed: {error}"))
}
