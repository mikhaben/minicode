use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures::future::BoxFuture;
use tokio::sync::watch;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::fs::paths::canonical_path;

pub trait TerminalsInPath: Send + Sync {
    fn terminals_in_path<'a>(&'a self, path: &'a Path) -> BoxFuture<'a, Vec<String>>;
}

pub trait CheckoutFence: Send + Sync {
    fn begin<'a>(&'a self, cwd: &'a Path) -> BoxFuture<'a, Result<Box<dyn Send>, BackendError>>;
}

pub struct PathLifecycle {
    inner: Arc<Inner>,
}

struct Inner {
    state: Mutex<State>,
    changed: watch::Sender<u64>,
}

#[derive(Default)]
struct State {
    next: u64,
    entries: HashMap<u64, Entry>,
}

struct Entry {
    id: String,
    path: PathBuf,
    shown: PathBuf,
    removing: bool,
}

pub struct Reservation {
    inner: Arc<Inner>,
    key: u64,
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let removed = lock(&self.inner.state).entries.remove(&self.key);
        if removed.is_some_and(|entry| entry.removing) {
            self.inner.changed.send_modify(|count| *count += 1);
        }
    }
}

impl PathLifecycle {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Inner {
                state: Mutex::new(State::default()),
                changed: watch::Sender::new(0),
            }),
        }
    }

    pub fn reserve_spawn(&self, path: &Path) -> Result<Reservation, BackendError> {
        let real = std::fs::canonicalize(path).map_err(|source| {
            let code = match source.kind() {
                io::ErrorKind::NotFound => ErrorCode::NotFound,
                io::ErrorKind::PermissionDenied => ErrorCode::Forbidden,
                io::ErrorKind::AlreadyExists => ErrorCode::Conflict,
                _ => ErrorCode::Internal,
            };
            BackendError::new(code, format!("reserve {}: {source}", path.display()))
        })?;
        self.reserve(path, real, false)
    }

    pub fn reserve_removal(&self, path: &Path) -> Result<Reservation, BackendError> {
        self.reserve(path, canonical_path(path), true)
    }

    fn reserve(
        &self,
        shown: &Path,
        path: PathBuf,
        removing: bool,
    ) -> Result<Reservation, BackendError> {
        let mut state = lock(&self.inner.state);
        let blocking = state.entries.values().find(|other| {
            (removing || other.removing)
                && (other.path.starts_with(&path) || path.starts_with(&other.path))
        });
        if let Some(other) = blocking {
            return Err(if other.removing {
                removal_holds(other)
            } else {
                BackendError::new(
                    ErrorCode::Busy,
                    "This working copy is starting a process. Try again when it finishes.",
                )
            });
        }
        state.next += 1;
        let key = state.next;
        state.entries.insert(
            key,
            Entry {
                id: uuid::Uuid::new_v4().to_string(),
                path,
                shown: shown.to_owned(),
                removing,
            },
        );
        drop(state);
        if removing {
            self.inner.changed.send_modify(|count| *count += 1);
        }
        Ok(Reservation {
            inner: Arc::clone(&self.inner),
            key,
        })
    }

    pub fn assert_not_removing(&self, path: &Path) -> Result<(), BackendError> {
        let path = canonical_path(path);
        let state = lock(&self.inner.state);
        match state.entries.values().find(|entry| {
            entry.removing && (entry.path.starts_with(&path) || path.starts_with(&entry.path))
        }) {
            Some(entry) => Err(removal_holds(entry)),
            None => Ok(()),
        }
    }

    pub fn removals(&self) -> Vec<(String, PathBuf)> {
        let state = lock(&self.inner.state);
        let mut removals: Vec<_> = state
            .entries
            .iter()
            .filter(|(_, entry)| entry.removing)
            .map(|(key, entry)| (*key, entry.id.clone(), entry.shown.clone()))
            .collect();
        removals.sort_by_key(|(key, _, _)| *key);
        removals
            .into_iter()
            .map(|(_, id, shown)| (id, shown))
            .collect()
    }

    pub fn changed(&self) -> watch::Receiver<u64> {
        self.inner.changed.subscribe()
    }
}

impl Default for PathLifecycle {
    fn default() -> Self {
        Self::new()
    }
}

fn removal_holds(entry: &Entry) -> BackendError {
    BackendError::new(
        ErrorCode::Busy,
        format!(
            "blocked: worktree removal {} holds {}. Try again when it finishes.",
            entry.id,
            entry.shown.display()
        ),
    )
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_platform::fs::paths::contains_path;

    fn folders() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let outer = root.path().join("repo");
        let inner = outer.join("sub");
        std::fs::create_dir_all(&inner).unwrap();
        (root, outer, inner)
    }

    #[test]
    fn a_removal_and_a_spawn_inside_or_around_it_exclude_each_other() {
        let (_root, outer, inner) = folders();
        let lifecycle = PathLifecycle::new();
        let removal = lifecycle.reserve_removal(&outer).unwrap();
        let refused = lifecycle.reserve_spawn(&inner).err().unwrap();
        assert_eq!(refused.code, ErrorCode::Busy);
        assert!(
            refused.message.starts_with("blocked: worktree removal ")
                && refused.message.contains(&outer.display().to_string()),
            "{}",
            refused.message
        );
        drop(removal);

        let spawn = lifecycle.reserve_spawn(&inner).unwrap();
        let refused = lifecycle.reserve_removal(&outer).err().unwrap();
        assert_eq!(refused.code, ErrorCode::Busy);
        assert_eq!(
            refused.message,
            "This working copy is starting a process. Try again when it finishes."
        );
        drop(spawn);
        drop(lifecycle.reserve_removal(&outer).unwrap());
    }

    #[test]
    fn spawns_do_not_exclude_each_other() {
        let (_root, outer, inner) = folders();
        let lifecycle = PathLifecycle::new();
        let _first = lifecycle.reserve_spawn(&outer).unwrap();
        let _second = lifecycle.reserve_spawn(&inner).unwrap();
        let _third = lifecycle.reserve_spawn(&outer).unwrap();
    }

    #[test]
    fn siblings_sharing_a_prefix_are_free_and_aliases_are_not() {
        let (root, outer, _inner) = folders();
        let sibling = root.path().join("repo-two");
        std::fs::create_dir(&sibling).unwrap();
        let alias = root.path().join("alias");
        std::os::unix::fs::symlink(&outer, &alias).unwrap();
        let lifecycle = PathLifecycle::new();
        let _removal = lifecycle.reserve_removal(&outer).unwrap();
        lifecycle.assert_not_removing(&sibling).unwrap();
        drop(lifecycle.reserve_spawn(&sibling).unwrap());
        assert_eq!(
            lifecycle.assert_not_removing(&alias).unwrap_err().code,
            ErrorCode::Busy
        );
        assert_eq!(
            lifecycle
                .reserve_spawn(&alias.join("sub"))
                .err()
                .unwrap()
                .code,
            ErrorCode::Busy
        );
    }

    #[test]
    fn a_spawn_needs_an_existing_folder() {
        let (root, _outer, _inner) = folders();
        let error = PathLifecycle::new()
            .reserve_spawn(&root.path().join("gone"))
            .err()
            .unwrap();
        assert_eq!(error.code, ErrorCode::NotFound);
    }

    #[test]
    fn releasing_frees_the_path_and_removals_signal_changes() {
        let (_root, outer, inner) = folders();
        let lifecycle = PathLifecycle::new();
        let mut changed = lifecycle.changed();
        let spawn = lifecycle.reserve_spawn(&inner).unwrap();
        drop(spawn);
        assert!(!changed.has_changed().unwrap(), "a spawn is not a removal");

        let removal = lifecycle.reserve_removal(&outer).unwrap();
        assert!(changed.has_changed().unwrap());
        changed.mark_unchanged();
        let removals = lifecycle.removals();
        assert_eq!(removals.len(), 1);
        assert_eq!(removals[0].1, outer);
        drop(removal);
        assert!(changed.has_changed().unwrap());
        assert!(lifecycle.removals().is_empty());
        lifecycle.assert_not_removing(&inner).unwrap();
    }

    #[test]
    fn contains_path_folds_dot_dot() {
        let (root, outer, inner) = folders();
        assert!(contains_path(&outer, &inner));
        assert!(contains_path(&outer, &outer));
        assert!(!contains_path(&outer, &outer.join("../elsewhere")));
        assert!(!contains_path(&inner, &outer));
        let real = std::fs::canonicalize(root.path()).unwrap();
        assert!(contains_path(&real, &real.join("missing/../repo/new")));
        assert!(!contains_path(
            &real.join("repo"),
            &real.join("repo/../repo-two")
        ));
    }
}
