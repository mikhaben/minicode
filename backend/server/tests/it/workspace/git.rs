use std::path::Path;
use std::sync::{Arc, Mutex};

use futures::FutureExt;
use futures::future::BoxFuture;
use minicode_client::CallError;
use minicode_kernel::error::BackendError;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::git::{
    GitBranchName, GitChangedFile, GitCheckoutMethod, GitCheckoutParams, GitCommitMessageParams,
    GitCommitMethod, GitDiffIndexMethod, GitDiffIndexParams, GitFileParams, GitFileStatus,
    GitStageFileMethod,
};
use minicode_runtime::paths::CheckoutFence;
use tokio_util::sync::CancellationToken;

use super::fixtures::Repository;
use crate::support::daemon::{Daemon, DaemonOptions};
use crate::support::{reason, refusal};

mod branches;
mod changes;
mod daemon;
mod history;
mod remotes;
mod staging;

const CAP: usize = 1000;

fn never() -> CancellationToken {
    CancellationToken::new()
}

fn rows(files: &[GitChangedFile]) -> Vec<(&str, GitFileStatus, u64, u64, bool, bool)> {
    files
        .iter()
        .map(|file| {
            (
                file.relative.as_str(),
                file.status,
                file.additions,
                file.deletions,
                file.staged,
                file.unstaged,
            )
        })
        .collect()
}

async fn repo() -> Repository {
    let repository = Repository::new().await;
    repository.write("a.txt", "alpha\n");
    repository.commit_all("initial").await;
    repository
}
