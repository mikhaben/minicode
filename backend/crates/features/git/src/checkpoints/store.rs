use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, Metadata};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::CheckpointError;
use minicode_kernel::LimitExceeded;
use minicode_platform::checkpoint_files::{open_seen, permission_bits};
use minicode_platform::fs::{create_private_file, ensure_private_dir, sync_dir, write_atomic};
use minicode_protocol::git::GitFileStatus;

pub(crate) const MAX_SNAPSHOT_FILES: usize = 500;

pub(crate) const MAX_SNAPSHOT_BYTES: u64 = 8 * 1024 * 1024;

const MANIFEST_VERSION: u32 = 3;

const MANIFEST: &str = "manifest.json";

const BLOBS: &str = "blobs";

pub(crate) const MAX_FILE_SEGMENTS: usize = 16;

const TMP: &str = "tmp";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Snap {
    Contents {
        mode: u32,
        size: u64,
        sha256: String,
    },
    Missing,
    Skipped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Stats {
    pub status: GitFileStatus,
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Manifest {
    pub version: u32,
    pub cwd: String,
    pub before: BTreeMap<String, Snap>,
    pub after: BTreeMap<String, Snap>,
    pub stats: BTreeMap<String, Stats>,
    pub touched: BTreeSet<String>,
    pub tracked: BTreeSet<String>,
    pub prepared: BTreeSet<String>,
    pub diverged: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub source: BTreeMap<String, Source>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub open: BTreeMap<String, BTreeMap<String, Snap>>,
    #[serde(default)]
    pub seq: u64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub segments: BTreeMap<String, Vec<Segment>>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub edited_outside: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub changed_outside: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub no_receipt: BTreeSet<String>,
    #[serde(default)]
    pub turn: Turn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Source {
    Turn,
    Unwatched,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Segment {
    pub before: Snap,
    pub after: Snap,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Turn {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub start: BTreeMap<String, Snap>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub base: BTreeMap<String, Snap>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub gated: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub pending: BTreeSet<String>,
    #[serde(default)]
    pub shared: bool,
    #[serde(default)]
    pub incomplete: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub started: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

impl Manifest {
    pub fn new(cwd: String) -> Manifest {
        Manifest {
            version: MANIFEST_VERSION,
            cwd,
            before: BTreeMap::new(),
            after: BTreeMap::new(),
            stats: BTreeMap::new(),
            touched: BTreeSet::new(),
            tracked: BTreeSet::new(),
            prepared: BTreeSet::new(),
            diverged: BTreeSet::new(),
            source: BTreeMap::new(),
            open: BTreeMap::new(),
            seq: 0,
            segments: BTreeMap::new(),
            edited_outside: BTreeSet::new(),
            changed_outside: BTreeSet::new(),
            no_receipt: BTreeSet::new(),
            turn: Turn::default(),
        }
    }

    pub fn release(&mut self, relative: &str) {
        self.before.remove(relative);
        self.after.remove(relative);
        self.stats.remove(relative);
        self.source.remove(relative);
        self.segments.remove(relative);
        for set in [
            &mut self.touched,
            &mut self.tracked,
            &mut self.prepared,
            &mut self.diverged,
            &mut self.edited_outside,
            &mut self.changed_outside,
            &mut self.no_receipt,
            &mut self.turn.pending,
        ] {
            set.remove(relative);
        }
    }

    pub fn is_open(&self, relative: &str) -> bool {
        self.open.values().any(|paths| paths.contains_key(relative))
    }

    fn check(&self, path: &Path) -> Result<(), CheckpointError> {
        if self.version != MANIFEST_VERSION {
            return Err(CheckpointError::Corrupt(format!(
                "Checkpoint manifest {} has version {}, not {MANIFEST_VERSION}",
                path.display(),
                self.version
            )));
        }
        let paths = self
            .before
            .keys()
            .chain(self.after.keys())
            .chain(self.stats.keys())
            .chain(&self.touched)
            .chain(&self.tracked)
            .chain(&self.prepared)
            .chain(&self.diverged)
            .chain(self.source.keys())
            .chain(self.segments.keys())
            .chain(self.open.values().flat_map(BTreeMap::keys))
            .chain(&self.edited_outside)
            .chain(&self.changed_outside)
            .chain(&self.no_receipt)
            .chain(self.turn.start.keys())
            .chain(self.turn.base.keys())
            .chain(&self.turn.gated)
            .chain(&self.turn.pending);
        for path in paths {
            if repo_path(path).ok().as_deref() != Some(path.as_str()) {
                return Err(CheckpointError::InvalidPath);
            }
        }
        let segments = self
            .segments
            .values()
            .flatten()
            .flat_map(|segment| [&segment.before, &segment.after]);
        let snaps = self
            .before
            .values()
            .chain(self.after.values())
            .chain(segments)
            .chain(self.open.values().flat_map(BTreeMap::values))
            .chain(self.turn.start.values())
            .chain(self.turn.base.values());
        for snap in snaps {
            if let Snap::Contents { mode, size, sha256 } = snap {
                let hex = sha256.len() == 64
                    && sha256
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
                if *mode > 0o777 || *size > MAX_SNAPSHOT_BYTES || !hex {
                    return Err(CheckpointError::Corrupt(
                        "Checkpoint manifest holds a bad snapshot record".to_owned(),
                    ));
                }
            }
        }
        if self.touched.len() > MAX_SNAPSHOT_FILES {
            return Err(CheckpointError::Limit(LimitExceeded {
                name: "max_snapshot_files",
                limit: MAX_SNAPSHOT_FILES as u64,
                actual: self.touched.len() as u64,
            }));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum State {
    Missing,
    Skipped,
    Contents { bytes: Vec<u8>, mode: Option<u32> },
}

impl State {
    pub fn same(&self, other: &State) -> bool {
        match (self, other) {
            (State::Missing, State::Missing) | (State::Skipped, State::Skipped) => true,
            (
                State::Contents { bytes, .. },
                State::Contents {
                    bytes: other_bytes, ..
                },
            ) => bytes == other_bytes,
            _ => false,
        }
    }

    pub fn is_skipped(&self) -> bool {
        matches!(self, State::Skipped)
    }

    pub fn bytes(&self) -> &[u8] {
        match self {
            State::Contents { bytes, .. } => bytes,
            State::Missing | State::Skipped => &[],
        }
    }
}

pub(crate) fn validate_id(id: &str) -> Result<(), CheckpointError> {
    let valid = !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
    if valid {
        Ok(())
    } else {
        Err(CheckpointError::InvalidSession)
    }
}

pub(crate) fn repo_path(value: &str) -> Result<String, CheckpointError> {
    let path = value;
    if !crate::git::valid_repo_path(path) {
        return Err(CheckpointError::InvalidPath);
    }
    Ok(path.to_owned())
}

fn io_error(op: &'static str, path: &Path) -> impl FnOnce(io::Error) -> CheckpointError + use<> {
    let path = path.to_owned();
    move |source| CheckpointError::Io { op, path, source }
}

fn lstat(path: &Path) -> Result<Option<Metadata>, CheckpointError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(io_error("inspect", path)(error)),
    }
}

fn walk(base: &Path, relative: &str) -> Result<Result<PathBuf, PathBuf>, CheckpointError> {
    let mut path = base.to_owned();
    let mut exists = true;
    for part in relative.split('/') {
        path.push(part);
        if !exists {
            continue;
        }
        match lstat(&path)? {
            None => exists = false,
            Some(meta) if meta.file_type().is_symlink() => return Ok(Err(path)),
            Some(_) => {}
        }
    }
    Ok(Ok(path))
}

fn open_same(path: &Path, meta: &Metadata) -> Result<Option<File>, CheckpointError> {
    open_seen(path, meta, false).map_err(io_error("open", path))
}

fn read_capped(file: File, limit: u64, path: &Path) -> Result<(Vec<u8>, bool), CheckpointError> {
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(io_error("read", path))?;
    let over = bytes.len() as u64 > limit;
    Ok((bytes, over))
}

pub(crate) fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub(crate) fn worktree(root: &Path, relative: &str) -> Result<State, CheckpointError> {
    let relative = repo_path(relative)?;
    let path = match walk(root, &relative)? {
        Ok(path) => path,
        Err(_) => return Ok(State::Skipped),
    };
    let Some(meta) = lstat(&path)? else {
        return Ok(State::Missing);
    };
    if !meta.is_file() || meta.len() > MAX_SNAPSHOT_BYTES {
        return Ok(State::Skipped);
    }
    let Some(file) = open_same(&path, &meta)? else {
        return Ok(State::Skipped);
    };
    let (bytes, over) = read_capped(file, MAX_SNAPSHOT_BYTES, &path)?;
    if over {
        return Ok(State::Skipped);
    }
    Ok(State::Contents {
        bytes,
        mode: Some(permission_bits(&meta)),
    })
}

#[derive(Debug, Clone)]
pub(crate) struct Storage {
    root: PathBuf,
}

impl Storage {
    pub fn new(data_dir: &Path) -> Storage {
        Storage {
            root: data_dir.join("checkpoints"),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn checked(&self, relative: &str) -> Result<PathBuf, CheckpointError> {
        if lstat(&self.root)?.is_some_and(|meta| meta.file_type().is_symlink()) {
            return Err(storage_link(&self.root));
        }
        match walk(&self.root, relative)? {
            Ok(path) => Ok(path),
            Err(link) => Err(storage_link(&link)),
        }
    }

    pub fn dir(&self, id: &str) -> Result<PathBuf, CheckpointError> {
        validate_id(id)?;
        self.checked(id)
    }

    pub fn read(&self, id: &str) -> Result<Option<Manifest>, CheckpointError> {
        validate_id(id)?;
        let path = self.checked(&format!("{id}/{MANIFEST}"))?;
        let mut opened = None;
        for _ in 0..2 {
            let Some(meta) = lstat(&path)? else {
                return Ok(None);
            };
            if !meta.is_file() {
                return Err(CheckpointError::Corrupt(format!(
                    "Checkpoint manifest {} is not a file",
                    path.display()
                )));
            }
            opened = open_same(&path, &meta)?;
            if opened.is_some() {
                break;
            }
        }
        let Some(mut file) = opened else {
            return Err(storage_link(&path));
        };
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)
            .map_err(io_error("read", &path))?;
        let manifest: Manifest = serde_json::from_slice(&bytes).map_err(|error| {
            CheckpointError::Corrupt(format!(
                "Checkpoint manifest {} doesn't decode: {error}",
                path.display()
            ))
        })?;
        manifest.check(&path)?;
        Ok(Some(manifest))
    }

    pub fn write(&self, id: &str, manifest: &Manifest) -> Result<(), CheckpointError> {
        let dir = self.dir(id)?;
        ensure_private_dir(&dir).map_err(io_error("create", &dir))?;
        let path = self.checked(&format!("{id}/{MANIFEST}"))?;
        let bytes = serde_json::to_vec_pretty(manifest).map_err(|error| {
            CheckpointError::Corrupt(format!("cannot encode a checkpoint manifest: {error}"))
        })?;
        write_atomic(&path, &bytes).map_err(io_error("write", &path))
    }

    pub fn forget(&self, id: &str) -> Result<(), CheckpointError> {
        let dir = self.dir(id)?;
        match lstat(&dir)? {
            None => Ok(()),
            Some(meta) if meta.is_dir() => {
                fs::remove_dir_all(&dir).map_err(io_error("remove", &dir))
            }
            Some(_) => Err(CheckpointError::Corrupt(format!(
                "Checkpoint {} is not a folder",
                dir.display()
            ))),
        }
    }

    pub fn ids(&self) -> Result<Vec<String>, CheckpointError> {
        if lstat(&self.root)?.is_some_and(|meta| meta.file_type().is_symlink()) {
            return Err(storage_link(&self.root));
        }
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(io_error("list", &self.root)(error)),
        };
        let mut ids = Vec::new();
        for entry in entries {
            let entry = entry.map_err(io_error("list", &self.root))?;
            let kind = entry
                .file_type()
                .map_err(io_error("inspect", &entry.path()))?;
            if !kind.is_dir() {
                continue;
            }
            let id = entry
                .file_name()
                .into_string()
                .ok()
                .filter(|name| validate_id(name).is_ok())
                .ok_or_else(|| {
                    CheckpointError::Corrupt(format!(
                        "{} is not a checkpoint folder",
                        entry.path().display()
                    ))
                })?;
            ids.push(id);
        }
        ids.sort();
        Ok(ids)
    }

    pub fn save_cas(&self, id: &str, state: &State) -> Result<Snap, CheckpointError> {
        let State::Contents { bytes, mode } = state else {
            return Ok(match state {
                State::Missing => Snap::Missing,
                _ => Snap::Skipped,
            });
        };
        validate_id(id)?;
        let digest = sha256(bytes);
        let snap = Snap::Contents {
            mode: mode.unwrap_or(0o600),
            size: bytes.len() as u64,
            sha256: digest.clone(),
        };
        let target = self.checked(&format!("{id}/{BLOBS}/{digest}"))?;
        if lstat(&target)?.is_some_and(|meta| meta.is_file() && meta.len() == bytes.len() as u64) {
            return Ok(snap);
        }
        self.write_blob(id, &target, bytes)?;
        Ok(snap)
    }

    pub fn stored_cas(&self, id: &str, snap: &Snap) -> Result<State, CheckpointError> {
        let Snap::Contents { sha256: digest, .. } = snap else {
            return Ok(match snap {
                Snap::Missing => State::Missing,
                _ => State::Skipped,
            });
        };
        validate_id(id)?;
        let path = self.checked(&format!("{id}/{BLOBS}/{digest}"))?;
        self.read_blob(&path, digest, snap)
    }

    fn write_blob(&self, id: &str, target: &Path, bytes: &[u8]) -> Result<(), CheckpointError> {
        let tmp_dir = self.checked(&format!("{id}/{TMP}"))?;
        ensure_private_dir(&tmp_dir).map_err(io_error("create", &tmp_dir))?;
        let folder = target.parent().unwrap_or(&self.root).to_owned();
        ensure_private_dir(&folder).map_err(io_error("create", &folder))?;
        let temp = tmp_dir.join(uuid::Uuid::new_v4().to_string());
        let written = create_private_file(&temp)
            .and_then(|mut file| {
                file.write_all(bytes)?;
                file.sync_all()
            })
            .and_then(|()| fs::rename(&temp, target));
        if let Err(error) = written {
            let _ = fs::remove_file(&temp);
            return Err(io_error("write", target)(error));
        }
        sync_dir(&folder).map_err(io_error("sync", &folder))
    }

    pub fn stored(&self, id: &str, relative: &str, snap: &Snap) -> Result<State, CheckpointError> {
        let Snap::Contents { sha256: digest, .. } = snap else {
            return self.stored_cas(id, snap);
        };
        validate_id(id)?;
        let path = self.checked(&format!("{id}/{BLOBS}/{digest}"))?;
        self.read_blob(&path, relative, snap)
    }

    fn read_blob(&self, path: &Path, name: &str, snap: &Snap) -> Result<State, CheckpointError> {
        let (mode, size, digest) = match snap {
            Snap::Missing => return Ok(State::Missing),
            Snap::Skipped => return Ok(State::Skipped),
            Snap::Contents { mode, size, sha256 } => (*mode, *size, sha256),
        };
        let relative = name;
        let missing =
            || CheckpointError::Corrupt(format!("Missing checkpoint snapshot for {relative}"));
        let Some(meta) = lstat(path)? else {
            return Err(missing());
        };
        if !meta.is_file() {
            return Err(missing());
        }
        if meta.len() != size {
            return Err(CheckpointError::Corrupt(format!(
                "Checkpoint snapshot for {relative} holds {} bytes, not the {size} recorded",
                meta.len()
            )));
        }
        let Some(file) = open_same(path, &meta)? else {
            return Err(storage_link(path));
        };
        let (bytes, _) = read_capped(file, MAX_SNAPSHOT_BYTES, path)?;
        if bytes.len() as u64 != size || sha256(&bytes) != *digest {
            return Err(CheckpointError::Corrupt(format!(
                "Checkpoint snapshot for {relative} differs from its record"
            )));
        }
        Ok(State::Contents {
            bytes,
            mode: Some(mode),
        })
    }
}

fn storage_link(path: &Path) -> CheckpointError {
    CheckpointError::Corrupt(format!(
        "{} is a symbolic link inside the checkpoint storage",
        path.display()
    ))
}
