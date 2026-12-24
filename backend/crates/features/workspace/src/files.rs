mod edit;
mod listing;
mod read;

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

use tokio_util::sync::CancellationToken;

use self::listing::{compare_natural_names, indexable_root};
use super::error::FilesError;
use minicode_platform::fs::paths::{absolute_path, text};
use minicode_platform::host_os;
use minicode_platform::process::command::CommandError;
use minicode_platform::process::git::GitRunner;
use minicode_protocol::workspace::{DirEntry, FileBytes, FileTime, PathInfo, ReadPurpose};

pub(crate) const MAX_PROJECT_FILES: usize = 20_000;

#[derive(Clone)]
pub struct FilesService {
    git: GitRunner,
    home: PathBuf,
    user_umask: u32,
    saves: Arc<Mutex<HashMap<PathBuf, Weak<tokio::sync::Mutex<()>>>>>,
}

impl FilesService {
    pub fn new(git: GitRunner, home: PathBuf) -> Self {
        let user_umask = git.options().user_umask;
        Self {
            git,
            home,
            user_umask,
            saves: Arc::default(),
        }
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    fn path(&self, path: &str) -> Result<PathBuf, FilesError> {
        absolute_path(path, &self.home)
            .map_err(|error| FilesError::refused(error.reason, error.message))
    }

    pub fn check_paths(&self, paths: &[&str]) -> Result<(), FilesError> {
        paths.iter().try_for_each(|path| self.path(path).map(drop))
    }

    pub async fn list_dir(&self, path: &str) -> Result<Vec<DirEntry>, FilesError> {
        let root = self.path(path)?;
        let (entries, fallback) = blocking({
            let root = root.clone();
            move || {
                Ok((
                    listing::read_entries(&root)?,
                    listing::IgnoreNames::near(&root),
                ))
            }
        })
        .await?;
        let ignored = if entries.is_empty() {
            None
        } else {
            let mut options = self.git.options();
            options.input = Some(listing::nul_joined(entries.iter().map(|entry| &entry.name)));
            self.git
                .output(&root, &["check-ignore", "--stdin", "-z"], options)
                .await
                .ok()
                .filter(|output| matches!(output.code, Some(0 | 1)))
                .map(|output| listing::nul_split(&output.stdout))
        };
        let mut result: Vec<DirEntry> = entries
            .into_iter()
            .map(|entry| {
                let ignored = entry.name == ".git"
                    || match &ignored {
                        Some(names) => names.contains(&entry.name),
                        None => fallback.matches(&entry.name),
                    };
                DirEntry {
                    name: entry.name.to_string_lossy().into_owned(),
                    path: text(&root.join(&entry.name)),
                    is_dir: entry.is_dir,
                    ignored,
                }
            })
            .collect();
        result.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| compare_natural_names(a.name.as_bytes(), b.name.as_bytes()))
        });
        Ok(result)
    }

    pub async fn list_project_files(
        &self,
        cwd: &str,
        cancel: &CancellationToken,
        strict_git: bool,
    ) -> Result<(Vec<String>, bool), FilesError> {
        let root = self.path(cwd)?;
        if cancel.is_cancelled() {
            return Err(CommandError::Cancelled.into());
        }
        if !indexable_root(&root, &self.home, host_os()) {
            return Ok((Vec::new(), false));
        }
        blocking({
            let root = root.clone();
            move || {
                let meta = std::fs::metadata(&root)
                    .map_err(|source| FilesError::io("list", &root, source))?;
                if meta.is_dir() {
                    Ok(())
                } else {
                    Err(FilesError::refused(
                        "not_a_directory",
                        format!("{}: Not a directory", root.display()),
                    ))
                }
            }
        })
        .await?;
        let mut options = self.git.options();
        options.max_bytes = listing::MAX_LIST_BYTES;
        options.cancel = cancel.clone();
        let mut count = listing::ListingCount::default();
        options.on_chunk = Some(Box::new(move |chunk: &[u8]| count.push(chunk)));
        let output = self
            .git
            .output(
                &root,
                &["ls-files", "-co", "--exclude-standard", "-z"],
                options,
            )
            .await;
        if cancel.is_cancelled() {
            return Err(CommandError::Cancelled.into());
        }
        let output = match output {
            Ok(listed) => Some(listed),
            Err(error) if strict_git => return Err(error.into()),
            Err(_) => None,
        };
        if strict_git
            && let Some(listed) = &output
            && listed.code != Some(0)
            && !listed.truncated
            && !listed.stderr.contains("not a git repository")
        {
            return Err(FilesError::Failed(if listed.stderr.is_empty() {
                "Git listing failed".to_owned()
            } else {
                listed.stderr.clone()
            }));
        }
        match output {
            Some(listed) if listed.code == Some(0) || listed.truncated => {
                Ok(listing::project_files(&listed.stdout, !listed.truncated))
            }
            _ => {
                let (home, cancel) = (self.home.clone(), cancel.clone());
                blocking(move || listing::walk(&root, &home, host_os(), &cancel)).await
            }
        }
    }

    pub async fn read_text(&self, path: &str) -> Result<String, FilesError> {
        let path = self.path(path)?;
        blocking(move || read::read_text(&path)).await
    }

    pub async fn read_bytes(
        &self,
        path: &str,
        purpose: ReadPurpose,
        offset: u64,
        within: Option<&str>,
    ) -> Result<FileBytes, FilesError> {
        let path = self.path(path)?;
        let within = within.map(|folder| self.path(folder)).transpose()?;
        let limit = match purpose {
            ReadPurpose::Preview => &read::PREVIEW,
            ReadPurpose::Attach => &read::ATTACH,
            ReadPurpose::Media => &read::MEDIA,
            ReadPurpose::Unknown => {
                return Err(FilesError::refused(
                    "purpose_unknown",
                    "purpose must be preview, attach or media",
                ));
            }
        };
        blocking(move || {
            let path = match within {
                Some(folder) => read::inside(&path, &folder)?,
                None => path,
            };
            read::read_bytes(&path, limit, offset)
        })
        .await
    }

    pub async fn stat(&self, paths: Vec<String>) -> Result<Vec<FileTime>, FilesError> {
        read::check_stat_count(paths.len())?;
        let resolved = paths
            .iter()
            .map(|path| self.path(path))
            .collect::<Result<Vec<_>, _>>()?;
        blocking(move || Ok(read::stat(paths, &resolved))).await
    }

    pub async fn inspect(&self, paths: Vec<String>) -> Result<Vec<PathInfo>, FilesError> {
        let resolved = paths
            .iter()
            .map(|path| self.path(path))
            .collect::<Result<Vec<_>, _>>()?;
        blocking(move || Ok(read::inspect(&resolved))).await
    }

    pub async fn write_text(
        &self,
        path: &str,
        content: String,
        expected: Option<String>,
    ) -> Result<PathBuf, FilesError> {
        let path = self.path(path)?;
        let user_umask = self.user_umask;
        if minicode_kernel::testing::pause_armed("files.write.before_lock") {
            blocking(|| {
                minicode_kernel::testing::pause("files.write.before_lock");
                Ok(())
            })
            .await?;
        }
        let key = blocking({
            let path = path.clone();
            move || match std::fs::canonicalize(&path) {
                Ok(path) => Ok(path),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    let parent = path.parent().unwrap_or(&path);
                    let parent = std::fs::canonicalize(parent)
                        .map_err(|error| FilesError::io("save", parent, error))?;
                    Ok(parent.join(file_name(&path)))
                }
                Err(error) => Err(FilesError::io("save", &path, error)),
            }
        })
        .await?;
        let lane = {
            let mut saves = self
                .saves
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            saves.retain(|_, lane| lane.strong_count() > 0);
            match saves.get(&key).and_then(Weak::upgrade) {
                Some(lane) => lane,
                None => {
                    let lane = Arc::new(tokio::sync::Mutex::new(()));
                    saves.insert(key, Arc::downgrade(&lane));
                    lane
                }
            }
        };
        let held = lane.lock_owned().await;
        blocking(move || {
            let _held = held;
            edit::write_text(&path, &content, expected.as_deref(), user_umask)
        })
        .await
    }

    pub async fn create(
        &self,
        parent: &str,
        name: &str,
        is_dir: bool,
    ) -> Result<PathBuf, FilesError> {
        let parent = self.path(parent)?;
        let (name, user_umask) = (name.to_owned(), self.user_umask);
        blocking(move || edit::create(&parent, &name, is_dir, user_umask)).await
    }

    pub async fn rename(&self, path: &str, name: &str) -> Result<PathBuf, FilesError> {
        let path = self.path(path)?;
        let (name, user_umask) = (name.to_owned(), self.user_umask);
        blocking(move || edit::rename(&path, &name, user_umask)).await
    }

    pub async fn copy(&self, from: &str, dest_parent: &str) -> Result<PathBuf, FilesError> {
        let (from, dest_parent) = (self.path(from)?, self.path(dest_parent)?);
        blocking(move || edit::copy(&from, &dest_parent)).await
    }

    pub async fn move_to(&self, from: &str, dest_parent: &str) -> Result<PathBuf, FilesError> {
        let (from, dest_parent) = (self.path(from)?, self.path(dest_parent)?);
        blocking(move || edit::move_to(&from, &dest_parent)).await
    }

    pub async fn delete(&self, path: &str) -> Result<PathBuf, FilesError> {
        let path = self.path(path)?;
        blocking(move || edit::delete(&path)).await
    }
}

fn file_name(path: &Path) -> OsString {
    path.file_name().map(OsString::from).unwrap_or_default()
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, FilesError> + Send + 'static,
) -> Result<T, FilesError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| FilesError::Failed(format!("a file operation failed: {error}")))?
}

#[cfg(test)]
mod tests;
