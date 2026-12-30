use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

use super::payload::{self, Identity, Payload};
use minicode_kernel::build_order::BuildOrder;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::fs::{check_private, ensure_private_dir, open_regular};
use minicode_platform::payload::{Checked, FileEntry, MANIFEST, VERSION, verify_file};
use minicode_platform::process::command::CommandError;
use minicode_platform::process::git::{GIT_OUTPUT_BYTES, GitRunner};
use minicode_platform::process::within_deadline;
use minicode_remote::upload::{PayloadSource, PreparedArchive};

const METADATA_MODE: u32 = 0o600;

const DOWNLOAD_WITHIN: Duration = Duration::from_secs(240);

pub struct ReleasePayload {
    spool_dir: PathBuf,
    cache_dir: PathBuf,
    git: GitRunner,
    runtime: tokio::runtime::Handle,
    release_repo: Option<&'static str>,
}

impl ReleasePayload {
    pub fn new(data_dir: PathBuf, git: GitRunner, release_repo: Option<&'static str>) -> Self {
        Self {
            spool_dir: data_dir.join("run"),
            cache_dir: data_dir.join("payload-cache"),
            git,
            runtime: tokio::runtime::Handle::current(),
            release_repo,
        }
    }

    fn file(
        &self,
        payload: &Payload,
        target: &str,
        name: &str,
        entry: &FileEntry,
        cancel: &CancellationToken,
    ) -> Result<File, BackendError> {
        let installed = payload.root.join(name);
        if let Some(file) =
            open_regular(&installed).map_err(|error| payload_invalid(&error.to_string()))?
        {
            return Ok(file);
        }
        let mut cache = self.cache_dir.clone();
        for component in [None, Some(payload.build_id()), Some(target)] {
            if let Some(component) = component {
                cache.push(component);
            }
            ensure_private_dir(&cache).map_err(|error| fetch_failed(error.to_string()))?;
            check_private(&cache).map_err(|error| fetch_failed(error.to_string()))?;
        }
        let file_name = name.rsplit('/').next().unwrap_or(name);
        let destination = cache.join(file_name);
        if let Some(file) = verified_cached(&destination, entry)? {
            return Ok(file);
        }
        if payload.version.version.contains('-') {
            return Err(no_build(
                target,
                &format!(
                    "{} is missing and this is a development build ({}), which has no release to \
                     download it from",
                    installed.display(),
                    payload.version.version
                ),
            ));
        }
        let repo = self.release_repo.ok_or_else(|| {
            no_build(
                target,
                &format!(
                    "{} is missing and this build has no release repository",
                    installed.display()
                ),
            )
        })?;
        let temp = tempfile::Builder::new()
            .prefix(".download-")
            .tempdir_in(&cache)
            .map_err(|error| fetch_failed(error.to_string()))?;
        let tag = format!("v{}", payload.version.version);
        let asset = format!("{file_name}-{target}");
        let directory = temp
            .path()
            .to_str()
            .ok_or_else(|| fetch_failed("cache path is not UTF-8"))?;
        self.runtime
            .block_on(self.download(repo, &tag, &asset, directory, cancel))?;
        let downloaded = temp.path().join(&asset);
        let file = verified_cached(&downloaded, entry)?
            .ok_or_else(|| fetch_failed(format!("gh did not download {asset}")))?;
        file.set_permissions(fs::Permissions::from_mode(entry.mode))
            .and_then(|()| file.sync_all())
            .map_err(|error| fetch_failed(error.to_string()))?;
        fs::rename(&downloaded, &destination).map_err(|error| fetch_failed(error.to_string()))?;
        Ok(file)
    }

    async fn download(
        &self,
        repo: &str,
        tag: &str,
        asset: &str,
        directory: &str,
        setup_cancel: &CancellationToken,
    ) -> Result<(), BackendError> {
        let mut options = self.git.options();
        options.cancel = setup_cancel.child_token();
        options.max_bytes = GIT_OUTPUT_BYTES;
        for (key, value) in [
            ("GH_DEBUG", ""),
            ("GH_PROMPT_DISABLED", "1"),
            ("GH_PAGER", "cat"),
            ("GIT_TERMINAL_PROMPT", "0"),
        ] {
            options.env.0.insert(key.into(), value.into());
        }
        let cancel = options.cancel.clone();
        let args = [
            "release",
            "download",
            tag,
            "--repo",
            repo,
            "--pattern",
            asset,
            "--dir",
            directory,
        ];
        let run = self
            .git
            .with_login_path("gh", Path::new(directory), &args, options);
        let (result, timed_out) = within_deadline(run, &cancel, DOWNLOAD_WITHIN).await;
        if timed_out {
            return Err(fetch_failed(
                "release download exceeded payload_download_seconds=240",
            ));
        }
        let output = result.map_err(|error| match error {
            CommandError::Cancelled => {
                BackendError::new(ErrorCode::Cancelled, "The connection setup was cancelled")
                    .with_reason("setup_cancelled")
            }
            CommandError::Limit(limit) => {
                BackendError::limit(limit, "gh release download printed too much:")
            }
            error => fetch_failed(error.to_string()),
        })?;
        if output.truncated {
            return Err(BackendError::limit(
                minicode_kernel::LimitExceeded {
                    name: "payload_download_output_bytes",
                    limit: GIT_OUTPUT_BYTES as u64,
                    actual: output.stdout_bytes,
                },
                "gh release download printed too much:",
            ));
        }
        if output.code != Some(0) {
            return Err(fetch_failed(format!(
                "gh release download failed: {}",
                output.stderr.trim()
            )));
        }
        Ok(())
    }

    pub fn prepare_payload(
        &self,
        payload: &Payload,
        target: &str,
        cancel: &CancellationToken,
    ) -> Result<PreparedArchive, BackendError> {
        let entries = payload
            .target_files(target)
            .map_err(|error| no_build(target, &error.message))?;
        ensure_private_dir(&self.spool_dir).map_err(|error| {
            spool_failed(format!(
                "cannot create {}: {error}",
                self.spool_dir.display()
            ))
        })?;
        check_private(&self.spool_dir).map_err(|error| spool_failed(error.to_string()))?;
        let spool = tempfile::tempfile_in(&self.spool_dir).map_err(|error| {
            spool_failed(format!(
                "cannot create a spool file in {}: {error}",
                self.spool_dir.display()
            ))
        })?;
        let mut builder = tar::Builder::new(BufWriter::new(spool));
        append(
            &mut builder,
            MANIFEST,
            &payload.manifest_bytes,
            METADATA_MODE,
        )?;
        append(&mut builder, VERSION, &payload.version_bytes, METADATA_MODE)?;
        for (name, entry) in entries {
            if cancel.is_cancelled() {
                return Err(BackendError::new(
                    ErrorCode::Cancelled,
                    "The connection setup was cancelled",
                )
                .with_reason("setup_cancelled"));
            }
            let file = self.file(payload, target, &name, entry, cancel)?;
            append_file(&mut builder, file, &name, entry)?;
        }
        builder
            .finish()
            .map_err(|error| spool_failed(format!("cannot finish the archive: {error}")))?;
        let writer = builder
            .into_inner()
            .map_err(|error| spool_failed(format!("cannot finish the archive: {error}")))?;
        let mut file = writer.into_inner().map_err(|error| {
            spool_failed(format!("cannot flush the archive: {}", error.error()))
        })?;
        file.flush()
            .and_then(|()| file.seek(SeekFrom::Start(0)).map(drop))
            .map_err(|error| spool_failed(format!("cannot rewind the archive: {error}")))?;
        Ok(PreparedArchive {
            file,
            target: target.to_owned(),
            build_id: payload.build_id().to_owned(),
        })
    }
}

impl PayloadSource for ReleasePayload {
    fn build_id(&self) -> Result<String, BackendError> {
        payload::identity()
            .map(|identity| identity.build_id().to_owned())
            .map_err(|error| payload_invalid(&error.message))
    }

    fn order(&self) -> BuildOrder {
        payload::build_order()
    }

    fn prepare(
        &self,
        target: &str,
        cancel: &CancellationToken,
    ) -> Result<PreparedArchive, BackendError> {
        let identity = payload::identity().map_err(|error| payload_invalid(&error.message))?;
        let Identity::Release(payload) = identity else {
            return Err(no_build(
                target,
                "this Minicode Host is a development build with no payload",
            ));
        };
        self.prepare_payload(payload, target, cancel)
    }
}

fn verified_cached(path: &Path, entry: &FileEntry) -> Result<Option<File>, BackendError> {
    let Some(file) = open_regular(path).map_err(|error| fetch_failed(error.to_string()))? else {
        return Ok(None);
    };
    let mut checked = Checked::new(file);
    io::copy(
        &mut (&mut checked).take(entry.size.saturating_add(1)),
        &mut io::sink(),
    )
    .map_err(|error| fetch_failed(error.to_string()))?;
    let (mut file, sha256, read) = checked.finish();
    if verify_file(path, entry, &(sha256.clone(), read)).is_err() {
        let _ = fs::remove_file(path);
        return Err(BackendError::new(
            ErrorCode::Unavailable,
            format!(
                "{}: expected size {} and sha256 {}, actual size {} and sha256 {sha256}",
                path.display(),
                entry.size,
                entry.sha256,
                read,
            ),
        )
        .with_reason("payload_hash_mismatch"));
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|error| fetch_failed(error.to_string()))?;
    Ok(Some(file))
}

fn fetch_failed(message: impl Into<String>) -> BackendError {
    BackendError::new(ErrorCode::Unavailable, message).with_reason("payload_fetch_failed")
}

fn header(size: u64, mode: u32) -> tar::Header {
    let mut header = tar::Header::new_ustar();
    header.set_entry_type(tar::EntryType::Regular);
    header.set_size(size);
    header.set_mode(mode);
    header.set_uid(0);
    header.set_gid(0);
    header.set_mtime(0);
    header
}

fn append(
    builder: &mut tar::Builder<BufWriter<File>>,
    name: &str,
    bytes: &[u8],
    mode: u32,
) -> Result<(), BackendError> {
    let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    let mut header = header(size, mode);
    builder
        .append_data(&mut header, name, bytes)
        .map_err(|error| spool_failed(format!("cannot archive {name}: {error}")))
}

fn append_file(
    builder: &mut tar::Builder<BufWriter<File>>,
    file: File,
    name: &str,
    entry: &FileEntry,
) -> Result<(), BackendError> {
    let mut checked = Checked::new(file);
    let mut header = header(entry.size, entry.mode);
    let limited = (&mut checked).take(entry.size.saturating_add(1));
    builder
        .append_data(&mut header, name, limited)
        .map_err(|error| spool_failed(format!("cannot archive {name}: {error}")))?;
    let (_, sha256, read) = checked.finish();
    if verify_file(Path::new(name), entry, &(sha256.clone(), read)).is_ok() {
        return Ok(());
    }
    if read != entry.size {
        return Err(payload_invalid(&format!(
            "{}: expected size {}, read {}",
            name, entry.size, read
        )));
    }
    Err(payload_invalid(&format!(
        "{}: expected sha256 {}, actual {sha256}",
        name, entry.sha256
    )))
}

fn no_build(target: &str, why: &str) -> BackendError {
    BackendError::new(
        ErrorCode::Unsupported,
        format!(
            "{why}, so it can't set up a {target} machine; in the Minicode checkout, run \
             backend/scripts/install-linux-build-tools.sh once and install Minicode again"
        ),
    )
    .with_reason("payload_target_missing")
}

fn payload_invalid(message: &str) -> BackendError {
    BackendError::new(ErrorCode::Unavailable, message).with_reason("payload_invalid")
}

fn spool_failed(message: String) -> BackendError {
    BackendError::new(ErrorCode::Unavailable, message).with_reason("payload_spool_failed")
}
