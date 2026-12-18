use std::path::Path;

use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use super::GithubForge;
use crate::forge::{CodeHost, CommitAuthor, ForgeResult, PrDraft};
use minicode_kernel::error::BackendError;
use minicode_protocol::git::GitPr;
use minicode_protocol::inbox::{GithubCheckDetails, GithubChecks, InboxItem, PrAction};

#[async_trait]
impl CodeHost for GithubForge {
    async fn repo(&self, root: &Path) -> Result<String, BackendError> {
        self.0.repo(root, None).await
    }

    async fn current_pr(
        &self,
        root: &Path,
        cancel: &CancellationToken,
    ) -> Result<Option<GitPr>, BackendError> {
        self.0.pr_status(root, cancel).await
    }

    async fn create_pr(&self, root: &Path, draft: PrDraft<'_>) -> Result<String, BackendError> {
        self.0
            .pr_create(root, draft.title, draft.body, draft.base, draft.head)
            .await
    }

    async fn pr_action(
        &self,
        cwd: &str,
        repo: &str,
        number: u64,
        action: PrAction,
    ) -> ForgeResult<InboxItem> {
        let item = self.0.pr_action(cwd, repo, number, action).await?;
        Ok(item.to_item(""))
    }

    async fn checks(&self, cwd: &str, repo: &str, number: u64) -> ForgeResult<GithubChecks> {
        self.0.pr_checks(cwd, repo, number).await
    }

    async fn check_details(
        &self,
        cwd: &str,
        repo: &str,
        job_id: &str,
    ) -> ForgeResult<GithubCheckDetails> {
        self.0.check_details(cwd, repo, job_id).await
    }

    async fn commit_authors(&self, repo: &str) -> ForgeResult<Vec<CommitAuthor>> {
        self.0.commit_authors(repo).await
    }
}
