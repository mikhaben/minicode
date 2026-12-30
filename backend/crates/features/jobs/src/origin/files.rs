use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::Method;
use minicode_protocol::jobs::{JobFilesGetParams, JobFilesGetResult, JobsFilesGet};
use serde_json::json;

use super::follow::is_link_failure;
use crate::files::{validate_collected_manifest, validate_relative_path};
use crate::service::JobsService;
use crate::snapshot::sha256_file;
use crate::store::JobRecord;

impl JobsService {
    pub(crate) fn read_file_warnings(&self, job_id: &str) -> Vec<String> {
        let Some(log_dir) = self.job_log_dir(job_id) else {
            return Vec::new();
        };
        let path = log_dir.join("missing-files.json");
        fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
            .map(|list| crate::policy::cap_file_warnings(&list))
            .unwrap_or_default()
    }

    pub(crate) fn file_warnings_for(&self, job: &JobRecord) -> Vec<String> {
        if !job.file_warnings.is_empty() {
            return crate::policy::cap_file_warnings(&job.file_warnings);
        }
        self.read_file_warnings(&job.id)
    }

    pub(super) async fn write_file_warnings(&self, job_id: &str, warnings: &[String]) {
        let Some(log_dir) = self.job_log_dir(job_id) else {
            return;
        };
        if warnings.is_empty() {
            let _ = tokio::task::spawn_blocking(move || {
                let _ = fs::remove_file(log_dir.join("missing-files.json"));
            })
            .await;
            return;
        }
        let encoded = match serde_json::to_string(warnings) {
            Ok(encoded) => encoded,
            Err(_) => return,
        };
        let _ = tokio::task::spawn_blocking(move || {
            let _ = fs::create_dir_all(&log_dir);
            let _ = fs::write(log_dir.join("missing-files.json"), encoded);
        })
        .await;
    }

    pub(super) async fn download_collected_files(
        &self,
        env_id: &str,
        job: &JobRecord,
        files: &[minicode_protocol::jobs::JobFileEntry],
    ) -> Result<(Vec<minicode_protocol::jobs::JobFileEntry>, Vec<String>), BackendError> {
        let mut warnings = Vec::new();
        let mut overflow = 0_usize;
        if let Err(error) = validate_collected_manifest(files) {
            push_file_warning(
                &mut warnings,
                &mut overflow,
                format!("collected files refused: {}", error.message),
            );
            for entry in files {
                push_file_warning(
                    &mut warnings,
                    &mut overflow,
                    format!("{}: skipped ({})", entry.path, error.message),
                );
            }
            return Ok((Vec::new(), finish_file_warnings(warnings, overflow)));
        }
        let Some(rt) = &self.runtime else {
            return Ok((files.to_vec(), Vec::new()));
        };
        let files_dir = rt.workspaces.files_dir(&job.id);
        let tmp_dir = rt.workspaces.tmp_dir(&job.id);
        let f_dir = files_dir.clone();
        let t_dir = tmp_dir.clone();
        let setup = tokio::task::spawn_blocking(move || -> Result<(), BackendError> {
            fs::create_dir_all(&f_dir).map_err(|error| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("cannot create files directory: {error}"),
                )
            })?;
            fs::create_dir_all(&t_dir).map_err(|error| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("cannot create tmp directory: {error}"),
                )
            })
        })
        .await
        .map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("dir setup task failed: {error}"),
            )
        });
        if let Err(error) | Ok(Err(error)) = setup {
            for entry in files {
                push_file_warning(
                    &mut warnings,
                    &mut overflow,
                    format!("{}: {}", entry.path, error.message),
                );
            }
            return Ok((Vec::new(), finish_file_warnings(warnings, overflow)));
        }

        let mut downloaded_total: u64 = 0;
        let mut arrived = Vec::new();
        for (idx, entry) in files.iter().enumerate() {
            match self
                .download_one_collected_file(
                    env_id,
                    job,
                    entry,
                    idx,
                    &files_dir,
                    &tmp_dir,
                    &mut downloaded_total,
                )
                .await
            {
                Ok(()) => arrived.push(entry.clone()),
                Err(DownloadFileError::Link(error)) => return Err(error),
                Err(DownloadFileError::LocalDisk(message)) => {
                    push_file_warning(
                        &mut warnings,
                        &mut overflow,
                        format!("{}: {message}", entry.path),
                    );
                    for remaining in &files[idx + 1..] {
                        push_file_warning(
                            &mut warnings,
                            &mut overflow,
                            format!("{}: skipped ({message})", remaining.path),
                        );
                    }
                    break;
                }
                Err(DownloadFileError::File(message)) => {
                    push_file_warning(
                        &mut warnings,
                        &mut overflow,
                        format!("{}: {message}", entry.path),
                    );
                }
            }
        }
        let _ = tokio::task::spawn_blocking(move || fs::remove_dir_all(tmp_dir)).await;
        Ok((arrived, finish_file_warnings(warnings, overflow)))
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "per-file download tracks destination directories and shared byte cap"
    )]
    async fn download_one_collected_file(
        &self,
        env_id: &str,
        job: &JobRecord,
        entry: &minicode_protocol::jobs::JobFileEntry,
        idx: usize,
        files_dir: &Path,
        tmp_dir: &Path,
        downloaded_total: &mut u64,
    ) -> Result<(), DownloadFileError> {
        let rel = validate_relative_path(&entry.path)
            .map_err(|error| DownloadFileError::File(error.message))?;
        let target = files_dir.join(&rel);
        let target_check = target.clone();
        let expected_hash = entry.sha256.clone();
        let already_present = tokio::task::spawn_blocking(move || {
            target_check.is_file()
                && sha256_file(&target_check).ok().as_deref() == Some(expected_hash.as_str())
        })
        .await
        .unwrap_or(false);
        if already_present {
            *downloaded_total = downloaded_total.saturating_add(entry.size);
            return Ok(());
        }
        let tmp = tmp_dir.join(format!("file-{idx}.part"));
        let mut offset = 0_u64;
        loop {
            let val = self
                .ports
                .remote
                .call(
                    env_id,
                    job.app,
                    JobsFilesGet::NAME,
                    json!(JobFilesGetParams {
                        app: Some(job.app),
                        job_id: job.id.clone(),
                        path: entry.path.clone(),
                        offset,
                        max_bytes: None,
                    }),
                )
                .await
                .map_err(|error| {
                    if is_link_failure(&error) {
                        DownloadFileError::Link(error)
                    } else {
                        DownloadFileError::File(error.message)
                    }
                })?;
            let chunk: JobFilesGetResult = serde_json::from_value(val).map_err(|error| {
                DownloadFileError::File(format!("cannot decode jobs.files.get: {error}"))
            })?;
            let bytes = BASE64.decode(&chunk.bytes_base64).map_err(|error| {
                DownloadFileError::File(format!("invalid base64 in jobs.files.get: {error}"))
            })?;
            let bytes_len = bytes.len() as u64;
            *downloaded_total = downloaded_total.saturating_add(bytes_len);
            if *downloaded_total > crate::policy::JOB_FILES_BYTES {
                let rm_tmp = tmp.clone();
                let _ = tokio::task::spawn_blocking(move || fs::remove_file(rm_tmp)).await;
                return Err(DownloadFileError::File(format!(
                    "collected files exceed size limit: job_files_bytes={}, asked for {}",
                    crate::policy::JOB_FILES_BYTES,
                    *downloaded_total
                )));
            }
            if !bytes.is_empty() {
                let write_tmp = tmp.clone();
                let write_off = offset;
                tokio::task::spawn_blocking(move || -> Result<(), String> {
                    let mut file = OpenOptions::new()
                        .create(true)
                        .write(true)
                        .truncate(write_off == 0)
                        .open(&write_tmp)
                        .map_err(|error| format!("cannot create temp file: {error}"))?;
                    file.seek(SeekFrom::Start(write_off))
                        .map_err(|error| format!("seek failed: {error}"))?;
                    file.write_all(&bytes)
                        .map_err(|error| format!("cannot write collected file: {error}"))
                })
                .await
                .map_err(|error| {
                    DownloadFileError::LocalDisk(format!("write task failed: {error}"))
                })?
                .map_err(DownloadFileError::LocalDisk)?;
                offset += bytes_len;
            } else if offset == 0 {
                let touch_tmp = tmp.clone();
                tokio::task::spawn_blocking(move || {
                    fs::write(&touch_tmp, [])
                        .map_err(|error| format!("cannot create empty collected file: {error}"))
                })
                .await
                .map_err(|error| {
                    DownloadFileError::LocalDisk(format!("write task failed: {error}"))
                })?
                .map_err(DownloadFileError::LocalDisk)?;
            }
            if chunk.eof || bytes_len == 0 {
                break;
            }
        }
        let verify_tmp = tmp.clone();
        let move_target = target.clone();
        let expected = entry.sha256.clone();
        let entry_path = entry.path.clone();
        tokio::task::spawn_blocking(move || -> Result<(), DownloadFileError> {
            let actual = sha256_file(&verify_tmp)
                .map_err(|error| DownloadFileError::LocalDisk(error.message))?;
            if actual != expected {
                let _ = fs::remove_file(&verify_tmp);
                return Err(DownloadFileError::File(format!(
                    "digest mismatch: expected {expected}, got {actual} for {entry_path}"
                )));
            }
            if let Some(parent) = move_target.parent() {
                fs::create_dir_all(parent).map_err(|error| {
                    DownloadFileError::LocalDisk(format!("cannot create parent dir: {error}"))
                })?;
            }
            fs::rename(&verify_tmp, &move_target)
                .map_err(|error| DownloadFileError::LocalDisk(format!("rename failed: {error}")))
        })
        .await
        .map_err(|error| DownloadFileError::LocalDisk(format!("verify task failed: {error}")))??;
        Ok(())
    }
}

enum DownloadFileError {
    Link(BackendError),
    LocalDisk(String),
    File(String),
}

fn push_file_warning(warnings: &mut Vec<String>, overflow: &mut usize, message: String) {
    if warnings.len() < crate::policy::MAX_REPORTED_FILE_WARNINGS {
        warnings.push(message);
    } else {
        *overflow += 1;
    }
}

fn finish_file_warnings(mut warnings: Vec<String>, overflow: usize) -> Vec<String> {
    if overflow > 0 {
        warnings.push(format!("and {overflow} more"));
    }
    warnings
}
