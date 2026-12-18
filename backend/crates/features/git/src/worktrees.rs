use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::future::BoxFuture;
use futures::{StreamExt as _, TryStreamExt as _};
use tokio_util::sync::CancellationToken;

use super::error::GitServiceError;
use super::removal::SessionsOf;
use super::worktree_git::{
    HostWorktree, NewWorktree, create_host_worktree, home_missing, host_worktrees, included,
    seed_included,
};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::fs::paths::{canonical_path, text};
use minicode_platform::process::command::CommandError;
use minicode_platform::process::git::{GitError, GitRunner};
use minicode_protocol::worktrees::{
    CreatedWorktree, Worktree, WorktreeList, WorktreeProject, WorktreesCreateParams,
};
use minicode_runtime::ClientRequests;
use minicode_runtime::paths::{CheckoutFence, PathLifecycle, TerminalsInPath};
use minicode_runtime::storage::{Storage, StorageUse};
use minicode_sessions::CheckoutHold;
use minicode_sessions::api::SessionsApi;

pub(crate) const STATUS: &[&str] = &["status", "--porcelain", "--untracked-files=normal"];
pub(crate) const UNPUSHED: &[&str] = &["rev-list", "--count", "HEAD", "--not", "--remotes"];
const DESCRIBED_AT_ONCE: usize = 4;

#[derive(Clone)]
pub struct WorktreeService {
    pub(crate) cleanup: Option<Arc<crate::cleanup::CleanupState>>,
    pub(super) git: GitRunner,
    pub(super) home: Option<PathBuf>,
    pub(super) sessions: SessionsApi,
    pub(super) paths: Arc<PathLifecycle>,
    pub(super) terminals: Arc<dyn TerminalsInPath>,
    pub(super) requests: ClientRequests,
    pub(crate) keeps: Option<Arc<dyn crate::cleanup::WorktreeKeeps>>,
    storage: Storage,
}

impl WorktreeService {
    pub fn new(
        git: GitRunner,
        home: Option<PathBuf>,
        sessions: SessionsApi,
        paths: Arc<PathLifecycle>,
        terminals: Arc<dyn TerminalsInPath>,
        requests: ClientRequests,
        storage: Storage,
    ) -> Self {
        Self {
            cleanup: None,
            git,
            home,
            sessions,
            paths,
            terminals,
            requests,
            keeps: None,
            storage,
        }
    }

    pub fn path_lifecycle(&self) -> &Arc<PathLifecycle> {
        &self.paths
    }

    pub async fn project(
        &self,
        cwd: &str,
        cancel: &CancellationToken,
    ) -> Result<WorktreeProject, BackendError> {
        if cwd.contains('\0') || !Path::new(cwd).is_absolute() {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "Choose an absolute directory path on the host",
            )
            .with_reason("path_not_absolute"));
        }
        let (trees, _) = host_worktrees(&self.git, Path::new(cwd), None, cancel).await?;
        let main = trees
            .into_iter()
            .next()
            .filter(|main| !main.missing)
            .map_or_else(|| PathBuf::from(cwd), |main| main.path);
        let project = self.sessions.open_project(text(&main)).await?;
        Ok(WorktreeProject {
            project_id: project.id,
        })
    }

    pub async fn list(
        &self,
        project_id: &str,
        cancel: &CancellationToken,
    ) -> Result<WorktreeList, BackendError> {
        let project = self.sessions.project(project_id).await?;
        let (trees, root) = host_worktrees(
            &self.git,
            Path::new(&project.cwd),
            self.home.as_deref(),
            cancel,
        )
        .await?;
        let project_path = root
            .is_some()
            .then(|| trees.first().map(|main| text(&main.path)))
            .flatten();
        let targets = match trees.first() {
            Some(main) => self.integration(main, cancel).await?,
            None => Vec::new(),
        };
        let worktrees = futures::stream::iter(trees)
            .map(|tree| self.described(tree, &targets, cancel))
            .buffered(DESCRIBED_AT_ONCE)
            .try_collect()
            .await?;
        Ok(WorktreeList {
            worktrees,
            default_root: root.as_deref().map(text),
            project_path,
        })
    }

    pub async fn scope(
        &self,
        of: SessionsOf,
        worktrees: &mut [Worktree],
    ) -> Result<(), BackendError> {
        for tree in worktrees {
            let ids = std::mem::take(&mut tree.session_ids);
            tree.session_ids = self.sessions_of(of, ids).await?.0;
        }
        Ok(())
    }

    async fn described(
        &self,
        tree: HostWorktree,
        targets: &[Integration],
        cancel: &CancellationToken,
    ) -> Result<Worktree, BackendError> {
        let read = |args: &'static [&'static str]| {
            let mut options = self.git.options();
            options.cancel = cancel.clone();
            self.git.checked(&tree.path, args, options)
        };
        let (status, unpushed) = tokio::join!(read(STATUS), read(UNPUSHED));
        let dirty = known(status)?.map(|status| !status.is_empty());
        let unpushed = known(unpushed)?.and_then(|count| count.trim().parse().ok());
        let landed = if tree.is_main || tree.missing || tree.branch.is_none() {
            None
        } else {
            self.landed(&tree.path, targets, cancel).await?
        };
        let session_ids = self
            .sessions
            .session_ids_in_path(&tree.path, self.home.as_deref())
            .await?;
        let removal_identity = if tree.is_main || tree.missing {
            None
        } else {
            super::reviewed_removal::identity(&tree.path).await.ok()
        };
        Ok(Worktree {
            removal_identity,
            created_at: if tree.is_main {
                None
            } else {
                self.managed_created_at(&tree.path).await?
            },
            path: text(&tree.path),
            branch: tree.branch,
            head: tree.head,
            is_main: tree.is_main,
            locked: tree.locked,
            prunable: tree.prunable,
            missing: tree.missing,
            dirty,
            unpushed,
            landed,
            session_ids,
        })
    }

    async fn integration(
        &self,
        main: &HostWorktree,
        cancel: &CancellationToken,
    ) -> Result<Vec<Integration>, BackendError> {
        let Some(branch) = main.branch.as_deref().filter(|_| !main.missing) else {
            return Ok(Vec::new());
        };
        let mut targets: Vec<Integration> = Vec::new();
        for name in [
            format!("refs/heads/{branch}"),
            format!("{branch}@{{upstream}}"),
        ] {
            let commit = self
                .read(
                    &main.path,
                    &[
                        "rev-parse",
                        "--verify",
                        "--quiet",
                        "--end-of-options",
                        &format!("{name}^{{commit}}"),
                    ],
                    cancel,
                )
                .await?;
            let Some(commit) = commit.map(|commit| commit.trim().to_owned()) else {
                continue;
            };
            if targets.iter().any(|target| target.commit == commit) {
                continue;
            }
            targets.push(Integration { commit });
        }
        Ok(targets)
    }

    pub(crate) async fn landed(
        &self,
        path: &Path,
        targets: &[Integration],
        cancel: &CancellationToken,
    ) -> Result<Option<bool>, BackendError> {
        if targets.is_empty() {
            return Ok(None);
        }
        for target in targets {
            let args = [
                "merge-base",
                "--is-ancestor",
                "HEAD",
                target.commit.as_str(),
            ];
            match self.exit_code(path, &args, cancel).await? {
                Some(0) => return Ok(Some(true)),
                Some(1) => {}
                _ => return Ok(None),
            }
        }
        for target in targets {
            let base = self
                .read(
                    path,
                    &["merge-base", "HEAD", target.commit.as_str()],
                    cancel,
                )
                .await?;
            let Some(base) = base.map(|base| base.trim().to_owned()) else {
                continue;
            };
            let listing = ["diff", "--name-only", "--no-renames", "-z", &base, "HEAD"];
            let Some(changed) = self.exact_text(path, &listing, cancel).await? else {
                return Ok(None);
            };
            let mut args = vec![
                "diff",
                "--quiet",
                "--no-ext-diff",
                "--no-textconv",
                target.commit.as_str(),
                "HEAD",
                "--",
            ];
            args.extend(changed.split('\0').filter(|path| !path.is_empty()));
            let mut options = self.git.options();
            options.cancel = cancel.clone();
            options
                .env
                .0
                .insert("GIT_LITERAL_PATHSPECS".into(), "1".into());
            match self.git.output(path, &args, options).await {
                Ok(output) if output.code == Some(0) => return Ok(Some(true)),
                Ok(output) if output.code == Some(1) => {}
                Err(CommandError::Cancelled) => {
                    return Err(
                        GitServiceError::from(GitError::from(CommandError::Cancelled)).into(),
                    );
                }
                _ => return Ok(None),
            }
        }
        Ok(Some(false))
    }

    async fn read(
        &self,
        path: &Path,
        args: &[&str],
        cancel: &CancellationToken,
    ) -> Result<Option<String>, BackendError> {
        let mut options = self.git.options();
        options.cancel = cancel.clone();
        known(self.git.checked(path, args, options).await)
    }

    async fn exact_text(
        &self,
        path: &Path,
        args: &[&str],
        cancel: &CancellationToken,
    ) -> Result<Option<String>, BackendError> {
        let mut options = self.git.options();
        options.cancel = cancel.clone();
        match self.git.output(path, args, options).await {
            Ok(output) if output.code == Some(0) && !output.truncated => {
                Ok(String::from_utf8(output.stdout).ok())
            }
            Err(CommandError::Cancelled) => {
                Err(GitServiceError::from(GitError::from(CommandError::Cancelled)).into())
            }
            _ => Ok(None),
        }
    }

    async fn exit_code(
        &self,
        path: &Path,
        args: &[&str],
        cancel: &CancellationToken,
    ) -> Result<Option<i32>, BackendError> {
        let mut options = self.git.options();
        options.cancel = cancel.clone();
        match self.git.output(path, args, options).await {
            Ok(output) if !output.truncated => Ok(output.code),
            Ok(_) => Ok(None),
            Err(CommandError::Cancelled) => {
                Err(GitServiceError::from(GitError::from(CommandError::Cancelled)).into())
            }
            Err(_) => Ok(None),
        }
    }

    pub async fn create(
        &self,
        input: WorktreesCreateParams,
        cancel: &CancellationToken,
    ) -> Result<CreatedWorktree, BackendError> {
        self.create_allowed(input, &|| Ok(()), cancel).await
    }

    pub async fn create_allowed(
        &self,
        input: WorktreesCreateParams,
        still_allowed: &(dyn Fn() -> Result<(), BackendError> + Sync),
        cancel: &CancellationToken,
    ) -> Result<CreatedWorktree, BackendError> {
        let project = self.sessions.project(&input.project_id).await?;
        let Some(home) = self.home.as_deref() else {
            return Err(home_missing().into());
        };
        let admit = || {
            if cancel.is_cancelled() {
                return Err(BackendError::new(
                    ErrorCode::Cancelled,
                    "the worktree creation was cancelled",
                ));
            }
            still_allowed()
        };
        admit()?;
        self.storage.admit(StorageUse::Worktree)?;
        let cwd = PathBuf::from(&project.cwd);
        let source = input
            .cwd
            .as_deref()
            .map_or_else(|| cwd.clone(), PathBuf::from);
        let new = NewWorktree {
            branch: input.branch.trim(),
            base: input.base.as_deref().unwrap_or("HEAD"),
            existing: input.existing.unwrap_or(false),
            source: &source,
        };
        let included = included(&self.git, &source, cancel).await?;
        let tree = create_host_worktree(&self.git, &cwd, new, home, cancel, &admit).await?;
        self.register_cleanup(&input.project_id, &tree)
            .await
            .map_err(|mut error| {
                error.message = format!(
                    "{}; worktree created at {}; inspect before retrying",
                    error.message,
                    tree.path.display()
                );
                error
            })?;
        let listed = async {
            seed_included(included, &tree.path).await?;
            admit()?;
            let listed = self.list(&input.project_id, cancel).await?;
            admit()?;
            let real = canonical_path(&tree.path);
            let created = listed
                .worktrees
                .into_iter()
                .find(|item| canonical_path(Path::new(&item.path)) == real)
                .ok_or_else(|| {
                    BackendError::new(
                        ErrorCode::Internal,
                        "Created worktree could not be found; refresh the picker",
                    )
                })?;
            Ok::<_, BackendError>(CreatedWorktree {
                worktree: created,
                default_root: listed.default_root,
                project_path: listed.project_path,
            })
        }
        .await;
        listed.map_err(|mut error| {
            error.message = format!(
                "{}; worktree created at {}, branch {}; inspect before retrying",
                error.message,
                tree.path.display(),
                tree.branch.as_deref().unwrap_or_default(),
            );
            error
        })
    }

    pub(super) async fn checkout_hold(
        &self,
        repository: &Path,
        inside: &Path,
    ) -> Result<CheckoutHold, BackendError> {
        let (trees, _) =
            host_worktrees(&self.git, repository, None, &CancellationToken::new()).await?;
        let inside = inside.to_owned();
        tokio::task::spawn_blocking(move || {
            let inside = canonical_path(&inside);
            let trees: Vec<PathBuf> = trees
                .iter()
                .map(|tree| canonical_path(&tree.path))
                .collect();
            let folder = trees
                .iter()
                .filter(|tree| inside.starts_with(tree))
                .max_by_key(|tree| tree.components().count())
                .cloned()
                .unwrap_or(inside);
            let nested = trees
                .into_iter()
                .filter(|tree| *tree != folder && tree.starts_with(&folder))
                .collect();
            CheckoutHold { folder, nested }
        })
        .await
        .map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("the checkout's worktrees could not be read: {error}"),
            )
        })
    }
}

pub(crate) struct Integration {
    pub(crate) commit: String,
}

fn known(read: Result<String, GitError>) -> Result<Option<String>, BackendError> {
    match read {
        Ok(text) => Ok(Some(text)),
        Err(cancelled @ GitError::Command(CommandError::Cancelled)) => {
            Err(GitServiceError::from(cancelled).into())
        }
        Err(_) => Ok(None),
    }
}

impl CheckoutFence for WorktreeService {
    fn begin<'a>(&'a self, cwd: &'a Path) -> BoxFuture<'a, Result<Box<dyn Send>, BackendError>> {
        Box::pin(async move {
            let hold = self.checkout_hold(cwd, cwd).await?;
            let guard = self.sessions.begin_branch_switch(hold)?;
            Ok(Box::new(guard) as Box<dyn Send>)
        })
    }
}
