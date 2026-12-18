use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use futures::{StreamExt, stream};
use minicode_platform::process::command::CommandError;
use minicode_platform::process::git::GitRunner;
use minicode_platform::process::repository::{remote_repository, repository_key};
use minicode_platform::process::within_deadline;
use minicode_protocol::sessions::HostProject;
use tokio::sync::Notify;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

const READ_DEADLINE: Duration = Duration::from_secs(2);
const FRESHNESS: Duration = Duration::from_secs(5);
const READERS: usize = 4;
const RETRY_MAX: Duration = Duration::from_secs(60);

#[derive(Clone, Default)]
pub(crate) struct Repositories {
    git: Option<GitRunner>,
    state: Arc<Mutex<State>>,
    wake: Arc<Notify>,
}

#[derive(Default)]
struct State {
    paths: HashMap<String, Entry>,
    git_checked: bool,
    git_missing: bool,
}

#[derive(Clone, Default)]
struct Entry {
    checked: bool,
    stamp: Option<Stamp>,
    key: Option<String>,
    retry: Option<Retry>,
}

#[derive(Clone)]
struct Retry {
    delay: Duration,
    at: Instant,
}

#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    config: PathBuf,
    modified: Option<SystemTime>,
    bytes: u64,
    subpath: String,
}

impl Repositories {
    pub(crate) fn new(git: GitRunner) -> Self {
        Self {
            git: Some(git.without_path_refresh()),
            ..Self::default()
        }
    }

    pub(crate) async fn decorate(&self, projects: &mut [HostProject]) {
        if self.git.is_none() {
            return;
        }
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let mut added = false;
        for project in projects {
            let entry = state.paths.entry(project.cwd.clone()).or_insert_with(|| {
                added = true;
                Entry::default()
            });
            project.repository_key.clone_from(&entry.key);
        }
        if added {
            self.wake.notify_one();
        }
    }

    pub(crate) async fn wait(&self, stop: &CancellationToken) -> bool {
        tokio::select! {
            () = stop.cancelled() => false,
            () = self.wake.notified() => true,
            () = tokio::time::sleep(FRESHNESS) => true,
        }
    }

    pub(crate) async fn refresh(&self, stop: &CancellationToken) -> bool {
        let Some(git) = &self.git else {
            return false;
        };
        let paths = self
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .paths
            .iter()
            .map(|(path, entry)| (path.clone(), entry.clone()))
            .collect::<Vec<_>>();
        let mut pending = stream::iter(paths)
            .map(|(path, entry)| async move {
                let stamp = tokio::time::timeout(READ_DEADLINE, stamp(Path::new(&path))).await;
                (path, entry, stamp)
            })
            .buffer_unordered(READERS);
        let mut changed = false;
        let mut ready = Vec::new();
        while let Some((path, entry, stamp)) = pending.next().await {
            if stop.is_cancelled() {
                return changed;
            }
            let Ok(stamp) = stamp else {
                continue;
            };
            if entry.checked && entry.stamp == stamp {
                continue;
            }
            if entry.stamp == stamp
                && entry
                    .retry
                    .as_ref()
                    .is_some_and(|retry| Instant::now() < retry.at)
            {
                continue;
            }
            if stamp.is_none() {
                changed |= self.store(path, stamp, Ok(None));
            } else {
                ready.push((path, stamp));
            }
        }
        let checked = self
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .git_checked;
        if !checked && let Some((path, stamp)) = ready.pop() {
            let key = self.resolve(git, &path, stamp.as_ref(), stop).await;
            if stop.is_cancelled() {
                return changed;
            }
            self.state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .git_checked = true;
            changed |= self.store(path, stamp, key);
        }
        let mut reads = stream::iter(ready)
            .map(|(path, stamp)| async move {
                let key = self.resolve(git, &path, stamp.as_ref(), stop).await;
                (path, stamp, key)
            })
            .buffer_unordered(READERS);
        while let Some((path, stamp, key)) = reads.next().await {
            if stop.is_cancelled() {
                continue;
            }
            changed |= self.store(path, stamp, key);
        }
        changed
    }

    fn store(
        &self,
        path: String,
        stamp: Option<Stamp>,
        result: Result<Option<String>, ()>,
    ) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let previous = state
            .paths
            .get(&path)
            .filter(|entry| entry.stamp == stamp)
            .and_then(|entry| entry.retry.as_ref());
        let checked = result.is_ok();
        let retry = result.is_err().then(|| {
            if previous.is_none() { tracing::warn!(event = "projects.repository_unavailable", path = %path, "Could not read project repository identity"); }
            let delay = previous.map_or(FRESHNESS, |retry| (retry.delay * 2).min(RETRY_MAX));
            Retry { delay, at: Instant::now() + delay }
        });
        let key = result.unwrap_or(None);
        let changed = state.paths.get(&path).and_then(|entry| entry.key.as_ref()) != key.as_ref();
        state.paths.insert(
            path,
            Entry {
                checked,
                stamp,
                key,
                retry,
            },
        );
        changed
    }

    async fn resolve(
        &self,
        git: &GitRunner,
        path: &str,
        stamp: Option<&Stamp>,
        stop: &CancellationToken,
    ) -> Result<Option<String>, ()> {
        if self
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .git_missing
            || stop.is_cancelled()
        {
            return Ok(None);
        }
        let cancel = stop.child_token();
        let mut options = git.options();
        options.cancel = cancel.clone();
        let args = ["config", "--local", "--get-regexp", "^remote\\..*\\.url$"];
        let (result, _) = within_deadline(
            git.output(Path::new(path), &args, options),
            &cancel,
            READ_DEADLINE,
        )
        .await;
        match result {
            Ok(output) if !output.truncated && output.code == Some(0) => {
                let Some(key) =
                    remote_repository(&String::from_utf8_lossy(&output.stdout), repository_key)
                else {
                    return Ok(None);
                };
                Ok(Some(
                    match stamp
                        .map(|stamp| stamp.subpath.as_str())
                        .filter(|path| !path.is_empty())
                    {
                        Some(subpath) => format!("{key}//{subpath}"),
                        None => key,
                    },
                ))
            }
            Ok(output) if matches!(output.code, Some(1 | 128)) => Ok(None),
            Err(CommandError::Missing(_)) => {
                self.state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .git_missing = true;
                Ok(None)
            }
            _ => Err(()),
        }
    }
}

async fn stamp(path: &Path) -> Option<Stamp> {
    if !tokio::fs::metadata(path).await.ok()?.is_dir() {
        return None;
    }
    for root in path.ancestors() {
        let marker = root.join(".git");
        let Ok(metadata) = tokio::fs::metadata(&marker).await else {
            continue;
        };
        let git_dir = if metadata.is_dir() {
            marker
        } else {
            let pointer = tokio::fs::read_to_string(&marker).await.ok()?;
            root.join(pointer.trim().strip_prefix("gitdir: ")?)
        };
        let common = match tokio::fs::read_to_string(git_dir.join("commondir")).await {
            Ok(common) => git_dir.join(common.trim()),
            Err(_) => git_dir,
        };
        let config = common.join("config");
        let metadata = tokio::fs::metadata(&config).await.ok()?;
        return Some(Stamp {
            config,
            modified: metadata.modified().ok(),
            bytes: metadata.len(),
            subpath: path
                .strip_prefix(root)
                .ok()?
                .to_string_lossy()
                .replace('\\', "/"),
        });
    }
    None
}

#[cfg(test)]
mod tests;
