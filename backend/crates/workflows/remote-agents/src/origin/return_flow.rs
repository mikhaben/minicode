use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use minicode_jobs::snapshot::sha256_file;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::Method;
use minicode_protocol::remote_agents::{
    RemoteAgentBundleGetParams, RemoteAgentBundleGetResult, RemoteAgentReturnAckParams,
    RemoteAgentSnapshotResult, RemoteAgentsBundleGet, RemoteAgentsReturnAck,
};
use serde_json::json;

use super::{DriverStepError, is_link_failure, is_machine_removed};
use crate::changes::{
    choose_return_branch, fetch_return_bundle_into_branch, format_no_change_section,
    format_takeover_section, update_branch_to_commit,
};
use crate::service::RemoteAgentsService;
use crate::store::LinkRecord;

impl RemoteAgentsService {
    pub(super) async fn handle_no_change_snapshot(
        &self,
        link: &LinkRecord,
        snap: &RemoteAgentSnapshotResult,
        now: i64,
    ) -> (
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        String,
    ) {
        if snap.changed_files > 0 {
            return (
                snap.commit.clone(),
                None,
                None,
                None,
                format_no_change_section(&link.start_commit, link.return_branch.as_deref(), false),
            );
        }
        if let Some(branch) = &link.return_branch
            && link.return_branch_tip.as_deref() != Some(link.start_commit.as_str())
        {
            let repo_dir = Path::new(&link.repo_common_dir);
            let moved = match update_branch_to_commit(
                &self.git,
                repo_dir,
                branch,
                &link.start_commit,
                link.return_branch_tip.as_deref(),
            )
            .await
            {
                Ok(()) => Ok(branch.clone()),
                Err(error) if error.reason.as_deref() == Some("branch_cas_mismatch") => {
                    match choose_return_branch(
                        &self.git,
                        repo_dir,
                        &link.machine_name,
                        &link.child_id,
                        None,
                        None,
                        None,
                        &link.start_commit,
                    )
                    .await
                    {
                        Ok((fresh_branch, fresh_old)) => {
                            let _ = self
                                .store
                                .set_pending_branch(&link.child_id, Some(fresh_branch.clone()), now)
                                .await;
                            update_branch_to_commit(
                                &self.git,
                                repo_dir,
                                &fresh_branch,
                                &link.start_commit,
                                fresh_old.as_deref(),
                            )
                            .await
                            .map(|()| fresh_branch)
                        }
                        Err(e) => Err(e),
                    }
                }
                Err(error) => Err(error),
            };
            if let Ok(updated_branch) = moved {
                return (
                    Some(link.start_commit.clone()),
                    Some(updated_branch.clone()),
                    Some(link.start_commit.clone()),
                    None,
                    format_no_change_section(&link.start_commit, Some(&updated_branch), true),
                );
            }
        }
        (
            snap.commit.clone(),
            None,
            None,
            None,
            format_no_change_section(&link.start_commit, link.return_branch.as_deref(), false),
        )
    }

    pub(super) async fn fetch_and_apply_return(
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
        let Some(expected_sha) = snap.bundle_sha256.clone() else {
            let reason = format!(
                "snapshot ready without bundle sha256, they are at {remote_wt} on {}",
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
