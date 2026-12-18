use minicode_client::CallError;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::git::{GitHistory, GitHistoryCursor, GitHistoryMethod, GitHistoryParams};
use tokio_util::sync::CancellationToken;

use super::fixtures::Repository;
use crate::support::daemon::{Daemon, DaemonOptions};
use crate::support::{reason, refusal};

const PAGE: u32 = 2;

async fn linear(commits: usize) -> (Repository, Vec<String>) {
    let repository = Repository::new().await;
    let mut shas = Vec::new();
    for index in 0..commits {
        repository.write("a.txt", &format!("{index}\n"));
        shas.push(repository.commit_all(&format!("commit {index}")).await);
    }
    shas.reverse();
    (repository, shas)
}

async fn page(
    repository: &Repository,
    after: Option<&GitHistoryCursor>,
) -> Result<GitHistory, BackendError> {
    repository
        .service()
        .history(
            &repository.root,
            Some(PAGE),
            after,
            &CancellationToken::new(),
        )
        .await
        .map_err(BackendError::from)
}

fn shas(history: &GitHistory) -> Vec<String> {
    history
        .commits
        .iter()
        .map(|commit| commit.sha.clone())
        .collect()
}

async fn every_page(repository: &Repository) -> (Vec<String>, Vec<GitHistory>) {
    let mut pages = vec![page(repository, None).await.unwrap()];
    while let Some(next) = pages.last().and_then(|last| last.next.clone()) {
        pages.push(page(repository, Some(&next)).await.unwrap());
    }
    (pages.iter().flat_map(shas).collect(), pages)
}

#[tokio::test]
async fn each_page_starts_after_the_last_and_the_final_page_ends_the_history() {
    let (repository, all) = linear(5).await;
    let (listed, pages) = every_page(&repository).await;
    assert_eq!(listed, all, "pages overlap, skip a commit or stop early");
    assert_eq!(
        pages
            .iter()
            .map(|page| page.commits.len())
            .collect::<Vec<_>>(),
        [2, 2, 1]
    );
    assert!(pages[2].next.is_none(), "the last page offers another");
}

#[tokio::test]
async fn a_page_of_exactly_the_remaining_commits_ends_the_history() {
    let (repository, all) = linear(4).await;
    let (listed, pages) = every_page(&repository).await;
    assert_eq!(listed, all);
    assert_eq!(pages.len(), 2, "an empty third page was offered");
}

#[tokio::test]
async fn a_commit_made_between_pages_neither_shifts_nor_repeats_the_next_page() {
    let (repository, all) = linear(4).await;
    let first = page(&repository, None).await.unwrap();
    assert_eq!(shas(&first), all[..2]);
    repository.write("a.txt", "landed meanwhile\n");
    let landed = repository.commit_all("landed meanwhile").await;
    let second = page(&repository, first.next.as_ref()).await.unwrap();
    assert_eq!(shas(&second), all[2..], "the new HEAD moved the page");
    assert!(!shas(&second).contains(&landed));
    assert_eq!(second.head.as_deref(), Some(landed.as_str()));
}

#[tokio::test]
async fn later_pages_walk_every_tip_the_first_page_walked() {
    let repository = Repository::new().await;
    repository.write("a.txt", "base\n");
    let base = repository.commit_all("base").await;
    repository
        .git(&["push", "-q", "-u", "origin", "HEAD"])
        .await;
    let peer = repository.clone_remote("peer").await;
    for subject in ["remote one", "remote two"] {
        repository
            .git_in(&peer, &["commit", "-q", "--allow-empty", "-m", subject])
            .await;
    }
    repository
        .git_in(&peer, &["push", "-q", "origin", "HEAD"])
        .await;
    for subject in ["local one", "local two"] {
        repository
            .git(&["commit", "-q", "--allow-empty", "-m", subject])
            .await;
    }
    repository.git(&["fetch", "-q", "origin"]).await;
    let head = repository
        .git(&["rev-parse", "HEAD"])
        .await
        .trim()
        .to_owned();
    let upstream = repository
        .git(&["rev-parse", "@{upstream}"])
        .await
        .trim()
        .to_owned();
    let whole = repository
        .service()
        .history(&repository.root, None, None, &CancellationToken::new())
        .await
        .unwrap();
    let (listed, pages) = every_page(&repository).await;
    assert_eq!(
        pages[0].next.as_ref().map(|next| next.tips.clone()),
        Some(vec![head, upstream])
    );
    assert_eq!(
        listed,
        shas(&whole),
        "a later page lost the upstream's commits"
    );
    assert_eq!(listed.len(), 5);
    assert_eq!(listed.last(), Some(&base));
}

#[tokio::test]
async fn a_cursor_naming_no_commit_id_or_a_missing_commit_is_refused() {
    let (repository, _) = linear(3).await;
    for tips in [
        vec!["--output=/tmp/history-pages".to_owned()],
        vec!["HEAD".to_owned()],
        vec![],
        vec!["a".repeat(40); 4],
    ] {
        let error = page(&repository, Some(&GitHistoryCursor { tips, skip: 1 }))
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::BadRequest, "{error:?}");
        assert_eq!(error.reason.as_deref(), Some("commit_invalid"));
    }
    let named_like_a_tip = "a".repeat(64);
    repository.write(&named_like_a_tip, "a file named like a SHA-256 id\n");
    repository
        .commit_all("adds a file named like a commit id")
        .await;
    let path = GitHistoryCursor {
        tips: vec![named_like_a_tip],
        skip: 0,
    };
    let error = page(&repository, Some(&path)).await.unwrap_err();
    assert_eq!(
        error.reason.as_deref(),
        Some("commit_not_found"),
        "a tip naming a file answered that file's history: {error:?}"
    );
    let gone = GitHistoryCursor {
        tips: vec!["0".repeat(40)],
        skip: 1,
    };
    let error = page(&repository, Some(&gone)).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound, "{error:?}");
    assert_eq!(error.reason.as_deref(), Some("commit_not_found"));
}

#[tokio::test(flavor = "multi_thread")]
async fn git_history_pages_through_the_daemon() {
    let (repository, all) = linear(3).await;
    let daemon = Daemon::start(DaemonOptions {
        env: repository.daemon_env(),
    });
    let client = daemon.connect().await;
    let cwd = repository.root.to_string_lossy().into_owned();
    let first = client
        .call::<GitHistoryMethod>(GitHistoryParams {
            cwd: cwd.clone(),
            limit: Some(PAGE),
            after: None,
        })
        .await
        .unwrap();
    assert_eq!(shas(&first), all[..2]);
    let second = client
        .call::<GitHistoryMethod>(GitHistoryParams {
            cwd: cwd.clone(),
            limit: Some(PAGE),
            after: first.next.clone(),
        })
        .await
        .unwrap();
    assert_eq!(shas(&second), all[2..]);
    assert!(second.next.is_none());
    let refused = client
        .call::<GitHistoryMethod>(GitHistoryParams {
            cwd,
            limit: Some(PAGE),
            after: Some(GitHistoryCursor {
                tips: vec!["HEAD".to_owned()],
                skip: 0,
            }),
        })
        .await
        .unwrap_err();
    let CallError::Server(refused) = refused else {
        panic!("a refused cursor reached no daemon answer: {refused:?}");
    };
    assert_eq!(
        refusal(refused),
        reason(ErrorCode::BadRequest, "commit_invalid")
    );
}
