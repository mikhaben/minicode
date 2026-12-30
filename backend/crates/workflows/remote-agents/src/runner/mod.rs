mod lifecycle;
mod turns;

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use minicode_jobs::policy::{JOB_BUNDLE_BYTES, REMOTE_DISK_MIN_FREE_BYTES};
use minicode_jobs::snapshot::sha256_file;
use minicode_jobs::workspace::WorkspaceManager;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{CommandId, LimitExceeded, SessionId};
use minicode_protocol::remote_agents::{
    RemoteAgentActiveChild, RemoteAgentPreflightParams, RemoteAgentPreflightResult,
    RemoteAgentPrepareParams, RemoteAgentPrepareResult, RemoteAgentSourceHaveParams,
    RemoteAgentSourceHaveResult, RemoteAgentSourcePutParams, RemoteAgentSourcePutResult,
    RemoteAgentStatusParams, RemoteAgentStatusResult,
};
use minicode_protocol::sessions::{
    AgentModeSetting, AttrValue, SessionStatus, SessionsCreate, SessionsSend,
};
use minicode_protocol::settings::{SettingChange, SettingKey};
use minicode_protocol::{AppId, ClientKind, HarnessId, Method};
use minicode_runtime::CallContext;
use minicode_runtime::storage::StorageUse;
use minicode_sessions::api::CommandContext;
use serde_json::json;

use crate::checkouts::{REMOTE_AGENT_CHECKOUTS, REMOTE_AGENT_DEFAULT_LIMIT};
use crate::service::RemoteAgentsService;
use crate::store::CheckoutRecord;

struct ReusableSlot {
    slot: u32,
    old_branch: Option<String>,
}

impl RemoteAgentsService {
    pub(super) fn require_bridge(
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

    pub(super) async fn require_runner_checkout(
        &self,
        app: AppId,
        child_id: &str,
    ) -> Result<CheckoutRecord, BackendError> {
        let Some(checkout) = self.store.checkout_by_child(child_id).await? else {
            return Err(BackendError::new(
                ErrorCode::NotFound,
                format!("remote child {child_id} was not found on runner"),
            ));
        };
        if checkout.app != Some(app) {
            return Err(BackendError::new(
                ErrorCode::NotFound,
                format!("remote child {child_id} was not found on runner"),
            ));
        }
        Ok(checkout)
    }

    pub(super) fn require_runner_session_id(
        checkout: &CheckoutRecord,
        child_id: &str,
    ) -> Result<String, BackendError> {
        checkout.session_id.clone().ok_or_else(|| {
            BackendError::new(
                ErrorCode::NotFound,
                format!("remote child {child_id} has no session on runner"),
            )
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

    pub(super) async fn active_runner_children(
        &self,
    ) -> Result<Vec<RemoteAgentActiveChild>, BackendError> {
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
            .or_else(|| {
                minicode_platform::disk_usage(&self.data_dir)
                    .ok()
                    .map(|(_, a)| a)
            });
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
            match listed.first() {
                Some(m) => m.id.clone(),
                None => {
                    let all_catalog = self.sessions.catalog(None, None).await?;
                    let available: Vec<&str> = ready
                        .iter()
                        .filter(|h| {
                            all_catalog
                                .models
                                .get(h)
                                .is_some_and(|models| !models.is_empty())
                        })
                        .map(|h| h.as_str())
                        .collect();
                    let ready_list = if available.is_empty() {
                        "none".to_owned()
                    } else {
                        available.join(", ")
                    };
                    return Err(BackendError::new(
                        ErrorCode::Unavailable,
                        format!(
                            "no models available for {} on this machine (ready: {ready_list})",
                            harness.as_str()
                        ),
                    )
                    .with_reason("model_unavailable"));
                }
            }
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
        if self.store.has_tombstone(&params.child_id).await? {
            return Err(BackendError::new(
                ErrorCode::Conflict,
                "remote child was archived before starting",
            )
            .with_reason("child_archived"));
        }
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
        let (_, resolved_model) = self
            .check_harness_and_model(params.harness, Some(&params.model))
            .await?;

        let _prepare_guard = self.prepare_lock.lock().await;
        let existing_op = self
            .store
            .get_send_op(&params.child_id, &params.send_command_id)
            .await?;
        if let Some(op) = &existing_op
            && op.op == "cancelled"
        {
            let rm_dir = self.checkouts.upload_dir(&params.child_id);
            let _ = tokio::task::spawn_blocking(move || fs::remove_dir_all(rm_dir)).await;
            return Err(BackendError::new(
                ErrorCode::Conflict,
                "remote child preparation was cancelled before starting",
            )
            .with_reason("prepare_cancelled"));
        }
        if self.store.has_tombstone(&params.child_id).await? {
            let rm_dir = self.checkouts.upload_dir(&params.child_id);
            let _ = tokio::task::spawn_blocking(move || fs::remove_dir_all(rm_dir)).await;
            return Err(BackendError::new(
                ErrorCode::Conflict,
                "remote child was archived before starting",
            )
            .with_reason("child_archived"));
        }

        let existing = self.store.checkout_by_child(&params.child_id).await?;
        if let Some(ref rec) = existing {
            if rec.app.is_some() && rec.app != Some(app) {
                return Err(BackendError::new(
                    ErrorCode::NotFound,
                    format!("remote child {} was not found on runner", params.child_id),
                ));
            }
            if let Some(session_id) = rec.session_id.clone() {
                let project = self
                    .sessions
                    .open_project(
                        self.checkouts
                            .repo_dir(&params.workspace_key)
                            .display()
                            .to_string(),
                    )
                    .await?;
                if existing_op.as_ref().is_some_and(|op| op.accepted) {
                    return Ok(RemoteAgentPrepareResult {
                        session_id,
                        project_id: project.id,
                        worktree_cwd: rec.worktree_path.clone(),
                        branch_name: rec.branch_name.clone(),
                    });
                }
                let _active = self
                    .check_runner_limit(limit, Some(&params.child_id))
                    .await?;
                let send_ctx =
                    CommandContext::system(CommandId(params.send_command_id.clone()), app);
                let _ = self
                    .sessions
                    .command(
                        SessionsSend::NAME,
                        json!({ "sessionId": session_id, "text": params.prompt }),
                        send_ctx,
                    )
                    .await?;
                let run_id = self
                    .sessions
                    .session(app, &SessionId(session_id.clone()))
                    .await?
                    .and_then(|live| crate::turn::find_turn_run_id(&live, &params.send_command_id));
                self.store
                    .mark_send_op_accepted(
                        &params.child_id,
                        &params.send_command_id,
                        "prepare",
                        run_id.as_deref(),
                        &session_id,
                        false,
                        self.clock.now_ms(),
                    )
                    .await?;
                self.sync_runner_guards().await;
                return Ok(RemoteAgentPrepareResult {
                    session_id,
                    project_id: project.id,
                    worktree_cwd: rec.worktree_path.clone(),
                    branch_name: rec.branch_name.clone(),
                });
            }
        }
        let _active = self
            .check_runner_limit(limit, Some(&params.child_id))
            .await?;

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

        let chosen = if let Some(rec) = existing {
            ReusableSlot {
                slot: rec.slot,
                old_branch: None,
            }
        } else {
            self.pick_free_checkout_slot(&params.workspace_key, &params.child_id)
                .await?
        };

        self.check_runner_disk(0).await?;

        let wt_path = self
            .checkouts
            .worktree_dir(&params.workspace_key, chosen.slot);
        let now = self.clock.now_ms();
        self.store
            .upsert_checkout(CheckoutRecord {
                workspace_key: params.workspace_key.clone(),
                slot: chosen.slot,
                worktree_path: wt_path.display().to_string(),
                branch_name: params.branch_name.clone(),
                child_id: Some(params.child_id.clone()),
                app: Some(app),
                session_id: None,
                start_commit: Some(params.start_commit.clone()),
                last_turn_id: None,
                last_snapshot_commit: None,
                last_returned_commit: None,
                archived: false,
                released: false,
                discard_cleaning: false,
                updated_at: now,
            })
            .await?;

        let setup_res = self
            .prepare_checkout_and_session(app, &params, chosen.slot, &resolved_model)
            .await;
        let (session_id, project_id, wt_dir) = match setup_res {
            Ok(ok) => ok,
            Err(error) => {
                let _ = self
                    .store
                    .clear_unstarted_checkout(
                        &params.workspace_key,
                        chosen.slot,
                        &params.child_id,
                        self.clock.now_ms(),
                    )
                    .await;
                return Err(error);
            }
        };

        self.store
            .set_checkout_session(&params.child_id, &session_id, self.clock.now_ms())
            .await?;

        if let Some(old_branch) = chosen.old_branch
            && old_branch != params.branch_name
        {
            self.checkouts
                .delete_branch(&params.workspace_key, &old_branch)
                .await;
        }
        crate::origin::test_pause("remote_agents.runner.before_first_turn").await;

        let send_ctx = CommandContext::system(CommandId(params.send_command_id.clone()), app);
        self.sessions
            .command(
                SessionsSend::NAME,
                json!({ "sessionId": session_id, "text": params.prompt }),
                send_ctx,
            )
            .await?;
        let run_id = self
            .sessions
            .session(app, &SessionId(session_id.clone()))
            .await?
            .and_then(|live| crate::turn::find_turn_run_id(&live, &params.send_command_id));
        self.store
            .mark_send_op_accepted(
                &params.child_id,
                &params.send_command_id,
                "prepare",
                run_id.as_deref(),
                &session_id,
                false,
                self.clock.now_ms(),
            )
            .await?;

        self.sync_runner_guards().await;
        crate::origin::test_pause("remote_agents.runner.after_prepare").await;
        Ok(RemoteAgentPrepareResult {
            session_id,
            project_id,
            worktree_cwd: wt_dir.display().to_string(),
            branch_name: params.branch_name,
        })
    }

    async fn prepare_checkout_and_session(
        &self,
        app: AppId,
        params: &RemoteAgentPrepareParams,
        slot: u32,
        resolved_model: &str,
    ) -> Result<(String, String, std::path::PathBuf), BackendError> {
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
            "presentation": { "title": params.title },
        });
        let create_ctx = CommandContext {
            module: Some(module_creation),
            ..CommandContext::system(CommandId(params.create_command_id.clone()), app)
        };
        let created = self
            .sessions
            .command(SessionsCreate::NAME, create_params, create_ctx)
            .await?;
        Ok((created.session_id, project.id, wt_dir))
    }

    async fn pick_free_checkout_slot(
        &self,
        workspace_key: &str,
        new_child_id: &str,
    ) -> Result<ReusableSlot, BackendError> {
        let rows = self.store.list_checkouts(workspace_key).await?;
        for slot in 0..REMOTE_AGENT_CHECKOUTS {
            let Some(rec) = rows.iter().find(|r| r.slot == slot) else {
                return Ok(ReusableSlot {
                    slot,
                    old_branch: None,
                });
            };
            if rec.child_id.is_none() {
                return Ok(ReusableSlot {
                    slot,
                    old_branch: None,
                });
            }
            let summary = match &rec.session_id {
                Some(sid) => match self.sessions.summary_any_app(&SessionId(sid.clone())).await {
                    Ok(found) => found,
                    Err(_) => continue,
                },
                None => None,
            };
            if summary
                .as_ref()
                .is_some_and(|s| s.status == SessionStatus::Running || !s.archived)
            {
                continue;
            }
            let user_archived_or_deleted = match (&rec.session_id, &summary) {
                (Some(_), None) => true,
                (Some(_), Some(s)) => s.archived,
                (None, _) => false,
            };
            let baseline = rec
                .last_returned_commit
                .as_deref()
                .or(rec.start_commit.as_deref());
            let reusable = if rec.released || rec.archived || user_archived_or_deleted {
                !self
                    .checkouts
                    .worktree_has_unreturned_changes(
                        std::path::Path::new(&rec.worktree_path),
                        baseline,
                    )
                    .await
            } else {
                false
            };
            if !reusable {
                continue;
            }
            if let (Some(old_app), Some(old_sid)) = (rec.app, rec.session_id.as_ref()) {
                crate::origin::test_pause("remote_agents.runner.before_slot_freeze").await;
                let mut changes = BTreeMap::new();
                changes.insert("checkout_released".to_owned(), Some(AttrValue::Bool(true)));
                match self
                    .attributes
                    .patch(
                        old_app,
                        &SessionId(old_sid.clone()),
                        CommandId(format!("checkout-released:{new_child_id}:{slot}")),
                        changes,
                    )
                    .await
                {
                    Ok(_) => {}
                    Err(error) if error.code == ErrorCode::NotFound => {}
                    Err(error) => return Err(error),
                }
                let still_active = match self
                    .sessions
                    .summary_any_app(&SessionId(old_sid.clone()))
                    .await
                {
                    Ok(Some(s)) => s.status == SessionStatus::Running || !s.archived,
                    Ok(None) => false,
                    Err(_) => true,
                };
                let still_dirty = self
                    .checkouts
                    .worktree_has_unreturned_changes(
                        std::path::Path::new(&rec.worktree_path),
                        baseline,
                    )
                    .await;
                if still_active || still_dirty {
                    let mut revert = BTreeMap::new();
                    revert.insert("checkout_released".to_owned(), None);
                    let _ = self
                        .attributes
                        .patch(
                            old_app,
                            &SessionId(old_sid.clone()),
                            CommandId(format!(
                                "checkout-released:undo:{new_child_id}:{slot}:{}",
                                self.clock.now_ms()
                            )),
                            revert,
                        )
                        .await;
                    continue;
                }
            }
            return Ok(ReusableSlot {
                slot,
                old_branch: Some(rec.branch_name.clone()),
            });
        }
        Err(BackendError::new(
            ErrorCode::Conflict,
            format!(
                "all remote_agent_checkouts={REMOTE_AGENT_CHECKOUTS} checkouts for this project are in use or hold unreturned work"
            ),
        )
        .with_reason("remote_agent_checkouts_full"))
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

pub(super) fn io_err(error: std::io::Error) -> BackendError {
    BackendError::new(ErrorCode::Internal, format!("runner I/O error: {error}"))
}

pub(super) fn join_err(error: tokio::task::JoinError) -> BackendError {
    BackendError::new(ErrorCode::Internal, format!("runner task failed: {error}"))
}
