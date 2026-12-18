use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use super::endpoint::DataDir;
use super::logging;
use super::payload;
use crate::auth::DeviceStore;
use minicode_kernel::error::BackendError;
use minicode_kernel::{Clock, LogCause};
use minicode_platform::store::Store;

const DOWNLOADS_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

const HISTORY_AGE: Duration = Duration::from_secs(90 * 24 * 60 * 60);

const DOWNLOAD_WITHIN: Duration = Duration::from_secs(240);

pub(crate) struct Maintenance {
    pub data: DataDir,
    pub store: Store,
    pub devices: Arc<DeviceStore>,
    pub clock: Clock,
}

struct DownloadSet {
    path: PathBuf,
    bytes: u64,
    modified: Option<SystemTime>,
    kept: bool,
}

impl Maintenance {
    pub(crate) async fn run(self) {
        loop {
            logging::maintain();
            self.maintain().await;
            tokio::time::sleep(logging::MAINTAIN_EVERY).await;
        }
    }

    async fn maintain(&self) {
        let (removed, bytes, failed) = self.evict_downloads(SystemTime::now());
        let expired = self.expire_history().await;
        let backups = minicode_accounts::backups::prune(self.data.root());
        let data = self.data.root().to_owned();
        let _ = tokio::task::spawn_blocking(move || {
            minicode_git::checkpoints::service::expire_recovery(&data);
        })
        .await;
        tracing::info!(
            event = "storage.maintained",
            outcome = if failed == 0 && expired.is_ok() && backups.failed == 0 {
                "ok"
            } else {
                "partial"
            },
            downloads_removed = removed,
            downloads_bytes = bytes,
            history_rows = expired.as_ref().ok().copied(),
            backups_removed = backups.removed,
            error_kind = expired.as_ref().err().map(|error| error.cause()).as_deref(),
        );
    }

    fn evict_downloads(&self, now: SystemTime) -> (u64, u64, u64) {
        let cutoff = now.checked_sub(DOWNLOADS_AGE);
        let (mut removed, mut bytes, mut failed) = (0, 0, 0);
        for set in self.download_sets(now) {
            let old = match (cutoff, set.modified) {
                (Some(cutoff), Some(modified)) => modified < cutoff,
                _ => false,
            };
            if set.kept || !old {
                continue;
            }
            match fs::remove_dir_all(&set.path) {
                Ok(()) => {
                    removed += 1;
                    bytes += set.bytes;
                }
                Err(_) => failed += 1,
            }
        }
        (removed, bytes, failed)
    }

    fn download_sets(&self, now: SystemTime) -> Vec<DownloadSet> {
        let current = payload::identity()
            .ok()
            .map(|identity| identity.build_id().to_owned());
        let Ok(entries) = fs::read_dir(self.data.root().join("payload-cache")) else {
            return Vec::new();
        };
        let mut sets: Vec<(String, DownloadSet)> = entries
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| {
                let path = entry.path();
                let (bytes, modified) = tree(&path);
                let build = entry.file_name().to_string_lossy().into_owned();
                (
                    build,
                    DownloadSet {
                        path,
                        bytes,
                        modified,
                        kept: false,
                    },
                )
            })
            .collect();
        sets.sort_by_key(|(_, set)| std::cmp::Reverse(set.modified));
        let mut previous = false;
        for (build, set) in &mut sets {
            if current.as_deref() == Some(build.as_str()) || downloading(&set.path, now) {
                set.kept = true;
            } else if !previous {
                previous = true;
                set.kept = true;
            }
        }
        sets.into_iter().map(|(_, set)| set).collect()
    }

    async fn expire_history(&self) -> Result<u64, BackendError> {
        let before =
            self.clock.now_ms() - i64::try_from(HISTORY_AGE.as_millis()).unwrap_or(i64::MAX);
        let devices = self.devices.expire_orphan_history(before).await?;
        let machines =
            minicode_remote::machines::expire_orphan_history(&self.store, before).await?;
        Ok(devices + machines)
    }
}

fn tree(path: &Path) -> (u64, Option<SystemTime>) {
    let mut bytes = 0;
    let mut newest: Option<SystemTime> = None;
    let mut stack = vec![path.to_owned()];
    while let Some(path) = stack.pop() {
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if let Ok(modified) = meta.modified() {
            newest = Some(newest.map_or(modified, |newest| newest.max(modified)));
        }
        if meta.is_dir() {
            if let Ok(entries) = fs::read_dir(&path) {
                stack.extend(entries.filter_map(Result::ok).map(|entry| entry.path()));
            }
        } else {
            bytes += meta.len();
        }
    }
    (bytes, newest)
}

fn downloading(path: &Path, now: SystemTime) -> bool {
    let Ok(targets) = fs::read_dir(path) else {
        return false;
    };
    targets
        .filter_map(Result::ok)
        .filter_map(|target| fs::read_dir(target.path()).ok())
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".download-")
        })
        .filter_map(|entry| fs::symlink_metadata(entry.path()).ok()?.modified().ok())
        .any(|modified| {
            now.duration_since(modified)
                .is_ok_and(|age| age < DOWNLOAD_WITHIN)
        })
}
