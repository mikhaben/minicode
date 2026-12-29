use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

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
};
use serde_json::json;

use super::{DriverStepError, follow, is_machine_removed, test_pause};
use crate::changes::short_id;
use crate::service::RemoteAgentsService;
use crate::store::LinkRecord;

impl RemoteAgentsService {
    pub(super) async fn step_prepare_child(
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

        let prep = match self.call_runner_prepare(link).await {
            Ok(prep) => prep,
            Err(error) if skipped_bundle && error.reason.as_deref() == Some("missing_commit") => {
                if let (Some(path), Some(meta)) = self.build_start_bundle(link, &[]).await? {
                    self.upload_child_bundle(link, &path, &meta).await?;
                }
                self.call_runner_prepare(link)
                    .await
                    .map_err(classify_error)?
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
    if is_machine_removed(&error) {
        return DriverStepError::MachineRemoved(error);
    }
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
                | "child_archived"
        )
    );
    if fatal {
        DriverStepError::Fatal(error)
    } else {
        DriverStepError::Transient(error)
    }
}
