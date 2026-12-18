use std::path::{Path, PathBuf};

use tokio_util::sync::CancellationToken;

use super::removal::SessionsOf;
use super::worktree_git::{git_in, host_worktrees};
use super::worktrees::WorktreeService;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::worktrees::{WorktreeRemoval, WorktreesCreateParams, WorktreesRemoveParams};

#[derive(Clone)]
pub struct AutomationWorkspace {
    worktrees: WorktreeService,
}

impl AutomationWorkspace {
    pub fn new(worktrees: WorktreeService) -> Self {
        Self { worktrees }
    }

    pub async fn remove_worktree(
        &self,
        project_id: &str,
        path: &str,
    ) -> Result<WorktreeRemoval, BackendError> {
        self.worktrees
            .remove(
                WorktreesRemoveParams {
                    project_id: project_id.to_owned(),
                    path: path.to_owned(),
                    force: None,
                    keep_sessions: None,
                    app: None,
                },
                SessionsOf::EveryApp,
            )
            .await
    }

    pub async fn check_fresh(&self, cwd: &str, base: &str) -> Result<(), BackendError> {
        let folder = Path::new(cwd);
        let git = &self.worktrees.git;
        if host_worktrees(git, folder, None, &CancellationToken::new())
            .await
            .is_err()
        {
            return Err(unusable(format!(
                "{cwd} isn't in a Git repository, so a run there can't get a fresh worktree. \
                 Pass --workspaceMode current, or a project in a repository."
            )));
        }
        let commit = format!("{base}^{{commit}}");
        let verify = ["rev-parse", "--verify", "--end-of-options", commit.as_str()];
        if git_in(git, folder, &verify, None).await.is_err() {
            return Err(unusable(format!(
                "worktreeBase {base:?} names no commit in {cwd}. Name a branch, tag or commit \
                 there, or leave it out for HEAD."
            )));
        }
        Ok(())
    }

    pub async fn check_existing(&self, cwd: &str, worktree: &str) -> Result<String, BackendError> {
        let real = tokio::fs::canonicalize(worktree).await.ok();
        let trees = host_worktrees(
            &self.worktrees.git,
            Path::new(cwd),
            None,
            &CancellationToken::new(),
        )
        .await
        .map(|(trees, _)| trees)
        .unwrap_or_default();
        if let Some(tree) = trees
            .iter()
            .find(|tree| !tree.missing && Some(&tree.path) == real.as_ref())
        {
            return Ok(tree.path.to_string_lossy().into_owned());
        }
        Err(unusable(format!(
            "worktreeCwd {worktree} isn't a worktree of {cwd}. Pick one of that project's \
             worktrees."
        )))
    }

    pub async fn create_worktree(
        &self,
        cwd: &str,
        base: &str,
        cancel: &CancellationToken,
    ) -> Result<(PathBuf, Option<String>), BackendError> {
        not_cancelled(cancel)?;
        let project = self.worktrees.sessions.open_project(cwd.to_owned()).await?;
        let id = uuid::Uuid::new_v4().simple().to_string();
        let input = WorktreesCreateParams {
            project_id: project.id,
            branch: format!("mc/{}", &id[..8]),
            base: Some(base.to_owned()),
            existing: Some(false),
            cwd: None,
            app: None,
        };
        let created = self.worktrees.create(input, cancel).await?;
        let (path, branch) = (created.worktree.path, created.worktree.branch);
        if cancel.is_cancelled() {
            return Err(BackendError::new(
                ErrorCode::Cancelled,
                format!(
                    "the automation's worktree creation was cancelled after it created {path} on \
                     branch {}; the worktree stays",
                    branch.as_deref().unwrap_or("(detached)")
                ),
            ));
        }
        Ok((PathBuf::from(path), branch))
    }
}

fn unusable(message: String) -> BackendError {
    BackendError::new(ErrorCode::BadRequest, message).with_reason("invalid_automation")
}

fn not_cancelled(cancel: &CancellationToken) -> Result<(), BackendError> {
    if cancel.is_cancelled() {
        return Err(BackendError::new(
            ErrorCode::Cancelled,
            "the automation's worktree creation was cancelled",
        ));
    }
    Ok(())
}
