use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use minicode_jobs::policy::UPLOAD_CHUNK_BYTES;
use minicode_jobs::snapshot::bundle;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::Method;
use minicode_protocol::jobs::TransferPartMeta;
use minicode_protocol::remote_agents::{
    RemoteAgentPrepareParams, RemoteAgentPrepareResult, RemoteAgentSourceHaveParams,
    RemoteAgentSourceHaveResult, RemoteAgentSourcePutParams, RemoteAgentSourcePutResult,
    RemoteAgentTurnStopParams, RemoteAgentTurnStopResult, RemoteAgentsTurnStop,
};
use minicode_protocol::sessions::{Actor, AgentMessage, AgentMessageKind, AgentMessageStatus};
use serde_json::json;

use super::{DriverStepError, follow, is_link_failure, is_machine_removed, test_pause};
use crate::changes::{remove_origin_start_ref, short_id};
use crate::service::RemoteAgentsService;
use crate::store::LinkRecord;

impl RemoteAgentsService {
    async fn finish_prepare_stopped(
        &self,
        link: &LinkRecord,
    ) -> Result<follow::DriverProgress, DriverStepError> {
        let now = self.clock.now_ms();
        let msg = AgentMessage {
            version: 1,
            kind: AgentMessageKind::Outcome,
            from: link.child_id.clone(),
            to: link.parent_session_id.clone(),
            origin: Some(Actor::daemon()),
            status: Some(AgentMessageStatus::Stopped),
            delivery_id: Some(format!("remote:{}:prepare-stopped", link.child_id)),
            body: format!(
                "Remote child `{}` on {} was stopped before starting.",
                link.title, link.machine_name
            ),
            ..AgentMessage::default()
        };
        self.store
            .mark_prepare_stopped_with_writer(
                Arc::clone(&self.outcomes),
                link.child_id.clone(),
                link.parent_session_id.clone(),
                msg,
                now,
            )
            .await?;
        remove_origin_start_ref(&self.git, Path::new(&link.repo_common_dir), &link.child_id).await;
        let staging = self.checkouts.upload_dir(&link.child_id);
        let _ = tokio::task::spawn_blocking(move || fs::remove_dir_all(staging)).await;
        self.publish_links(link.app).await;
        self.sessions.reports_ready().await;
        Ok(follow::DriverProgress::Done)
    }

    pub(super) async fn step_prepare_child(
        &self,
        link: &LinkRecord,
    ) -> Result<follow::DriverProgress, DriverStepError> {
        if link.prepare_state == "cancelled" {
            return self.finish_prepare_stopped(link).await;
        }
        if link.prepare_state == "sending" && link.prepare_stop_requested {
            let target_cmd = format!("remote-send:{}:0", link.child_id);
            let res = self
                .remote
                .call(
                    &link.remote_env,
                    link.app,
                    RemoteAgentsTurnStop::NAME,
                    json!(RemoteAgentTurnStopParams {
                        app: Some(link.app),
                        child_id: link.child_id.clone(),
                        session_id: None,
                        command_id: Some(format!("prepare-stop:{}", link.child_id)),
                        target_turn: None,
                        target_command_id: Some(target_cmd.clone()),
                    }),
                )
                .await
                .map_err(classify_error)?;
            let reply: RemoteAgentTurnStopResult = serde_json::from_value(res).map_err(|e| {
                DriverStepError::Fatal(BackendError::new(
                    ErrorCode::Internal,
                    format!("cannot decode remoteAgents.turn.stop: {e}"),
                ))
            })?;
            if reply.session_id.is_empty() {
                return self.finish_prepare_stopped(link).await;
            }
            let now = self.clock.now_ms();
            self.store
                .set_remote_started(&link.child_id, &reply.session_id, now)
                .await?;
            self.store
                .mark_prepare_stops_sent(&link.child_id, &target_cmd, now)
                .await?;
            let staging = self.checkouts.upload_dir(&link.child_id);
            let _ = tokio::task::spawn_blocking(move || fs::remove_dir_all(staging)).await;
            self.publish_links(link.app).await;
            return Ok(follow::DriverProgress::Continue);
        }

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
            DriverStepError::Fatal(BackendError::new(
                ErrorCode::Internal,
                format!("cannot decode remoteAgents.source.have: {e}"),
            ))
        })?;

        let mut skipped_bundle = false;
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
            skipped_bundle = true;
            (None, None)
        } else {
            self.build_start_bundle(link, &have.commits).await?
        };

        if let (Some(path), Some(meta)) = (bundle_path, bundle_meta) {
            self.upload_child_bundle(link, &path, &meta).await?;
        }
        test_pause("remote_agents.origin.after_upload").await;

        if link.prepare_state == "pending" {
            let now = self.clock.now_ms();
            if !self.store.claim_prepare(&link.child_id, now).await? {
                return Ok(follow::DriverProgress::Continue);
            }
        }

        let prep = match self.call_runner_prepare(link).await {
            Ok(prep) => prep,
            Err(error) if error.reason.as_deref() == Some("prepare_cancelled") => {
                return self.finish_prepare_stopped(link).await;
            }
            Err(error) if skipped_bundle && error.reason.as_deref() == Some("missing_commit") => {
                if let (Some(path), Some(meta)) = self.build_start_bundle(link, &[]).await? {
                    self.upload_child_bundle(link, &path, &meta).await?;
                }
                match self.call_runner_prepare(link).await {
                    Ok(prep) => prep,
                    Err(error) if error.reason.as_deref() == Some("prepare_cancelled") => {
                        return self.finish_prepare_stopped(link).await;
                    }
                    Err(error) => return Err(classify_error(error)),
                }
            }
            Err(error) => return Err(classify_error(error)),
        };

        let now = self.clock.now_ms();
        self.store
            .set_remote_started(&link.child_id, &prep.session_id, now)
            .await?;
        let staging = self.checkouts.upload_dir(&link.child_id);
        let _ = tokio::task::spawn_blocking(move || fs::remove_dir_all(staging)).await;
        self.publish_links(link.app).await;
        Ok(follow::DriverProgress::Continue)
    }

    async fn build_start_bundle(
        &self,
        link: &LinkRecord,
        have: &[String],
    ) -> Result<(Option<PathBuf>, Option<TransferPartMeta>), DriverStepError> {
        let staging = self.checkouts.upload_dir(&link.child_id);
        let snap = minicode_jobs::snapshot::Snapshot {
            commit: link.start_commit.clone(),
            tree: String::new(),
            dirty: link.dirty_start,
            relative_cwd: None,
            repo_root: PathBuf::from(&link.repo_common_dir),
        };
        let bundled = bundle(
            &self.git,
            &snap,
            &format!("agent-{}", link.child_id),
            have,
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
            Ok((
                Some(artifact.path),
                Some(TransferPartMeta {
                    name: "bundle".to_owned(),
                    bytes: artifact.bytes,
                    sha256: artifact.sha256,
                }),
            ))
        } else {
            Ok((None, None))
        }
    }

    async fn call_runner_prepare(
        &self,
        link: &LinkRecord,
    ) -> Result<RemoteAgentPrepareResult, BackendError> {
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
            .await?;
        serde_json::from_value(prep_val).map_err(|e| {
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot decode remoteAgents.prepare: {e}"),
            )
        })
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
                DriverStepError::Fatal(BackendError::new(
                    ErrorCode::Internal,
                    format!("cannot decode remoteAgents.source.put: {e}"),
                ))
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
    if is_machine_removed(&error) {
        return DriverStepError::MachineRemoved(error);
    }
    if is_link_failure(&error) || error.code == ErrorCode::Busy {
        DriverStepError::Transient(error)
    } else {
        DriverStepError::Fatal(error)
    }
}
