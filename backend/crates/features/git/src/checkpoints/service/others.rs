use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::resolve_cwd;
use crate::checkpoints::CheckpointError;
use crate::checkpoints::store::Storage;
use minicode_platform::fs::paths::canonical_path;

pub(super) enum OtherSessions {
    Known(HashSet<PathBuf>),
    Unreadable,
}

impl OtherSessions {
    pub(super) fn may_hold(&self, path: &Path) -> bool {
        match self {
            OtherSessions::Known(paths) => paths.contains(path),
            OtherSessions::Unreadable => true,
        }
    }
}

pub(super) fn foreign(
    storage: &Storage,
    cwd: &str,
    except: &str,
    home: &Path,
) -> Result<OtherSessions, CheckpointError> {
    let root = canonical_path(&resolve_cwd(cwd, home)?);
    let mut paths = HashSet::new();
    for id in storage.ids()? {
        if id == except {
            continue;
        }
        let manifest = match storage.read(&id) {
            Ok(manifest) => manifest,
            Err(error) => {
                tracing::warn!(
                    event = "checkpoints.undo",
                    outcome = "error",
                    error_kind = "checkpoint_unreadable",
                    "checkpoint {id} can't be read, so no file is undoable until it can: {error}"
                );
                return Ok(OtherSessions::Unreadable);
            }
        };
        if let Some(manifest) = manifest {
            let other = canonical_path(&resolve_cwd(&manifest.cwd, home)?);
            if root.starts_with(&other) || other.starts_with(&root) {
                paths.extend(
                    manifest
                        .touched
                        .intersection(&manifest.prepared)
                        .map(|relative| canonical_path(&other.join(relative))),
                );
            }
        }
    }
    Ok(OtherSessions::Known(paths))
}
