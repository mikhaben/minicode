use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::git::{GitChangedFile, GitFileStatus};
use tokio_util::sync::CancellationToken;

use super::fixtures::Repository;
use crate::support::{reason, refusal};

mod changes;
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
