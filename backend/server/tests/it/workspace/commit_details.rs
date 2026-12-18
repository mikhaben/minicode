use minicode_client::CallError;
use minicode_git::git::GitService;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::git::{GitCommitDetails, GitCommitDetailsMethod, GitCommitParams};
use tokio_util::sync::CancellationToken;

use super::fixtures::Repository;
use crate::support::daemon::{Daemon, DaemonOptions};
use crate::support::{reason, refusal};

const BODY_BYTES: usize = 19_000;
const RILEY: &str = "Riley Reviewer <riley@example.com>";

async fn details(repository: &Repository, sha: &str) -> Result<GitCommitDetails, BackendError> {
    repository
        .service()
        .commit_details(&repository.root, sha, &CancellationToken::new())
        .await
        .map_err(BackendError::from)
}

async fn commit_by(repository: &Repository, author: &str, message: &str) -> String {
    repository.write("a.txt", message);
    repository.git(&["add", "-A"]).await;
    repository
        .git(&["commit", "-q", "--author", author, "-m", message])
        .await;
    repository
        .git(&["rev-parse", "HEAD"])
        .await
        .trim()
        .to_owned()
}

async fn commit(repository: &Repository, message: &str) -> String {
    repository.write("a.txt", message);
    repository.commit_all(message).await
}

async fn committer_of(repository: &Repository, sha: &str) -> (String, String, i64) {
    let line = repository
        .git(&["log", "-1", "--format=%cn%x00%ce%x00%ct", sha])
        .await;
    let fields: Vec<&str> = line.trim_end().split('\0').collect();
    (
        fields[0].to_owned(),
        fields[1].to_owned(),
        fields[2].parse().unwrap(),
    )
}

#[tokio::test]
async fn the_body_keeps_its_blank_lines_and_trailers_and_names_another_committer() {
    let repository = Repository::new().await;
    let body = "Explains how a change moves to main.\n\nSecond paragraph.\n  indented line\n\nCo-authored-by: Demo Developer <demo@example.com>\nSigned-off-by: Riley Reviewer <riley@example.com>";
    let sha = commit_by(
        &repository,
        RILEY,
        &format!("Document the workflow\n\n{body}\n"),
    )
    .await;
    let answer = details(&repository, &sha[..7]).await.unwrap();
    assert_eq!(answer.body, body, "the body lost or reflowed lines");
    assert!(!answer.truncated);
    let (name, email, timestamp) = committer_of(&repository, &sha).await;
    assert_ne!(
        name, "Riley Reviewer",
        "the fixture's committer is the author"
    );
    assert_eq!(
        (
            answer.committer.name,
            answer.committer.email,
            answer.committer.timestamp
        ),
        (name, email, timestamp),
        "the answer named the author, not the committer"
    );
}

#[tokio::test]
async fn a_title_only_message_has_an_empty_body_and_its_author_as_committer() {
    let repository = Repository::new().await;
    let sha = commit(&repository, "Only a title").await;
    let answer = details(&repository, &sha).await.unwrap();
    assert_eq!(answer.body, "", "a title-only message answered a body");
    let author = repository
        .git(&["log", "-1", "--format=%an%x00%ae", &sha])
        .await;
    assert_eq!(
        format!("{}\0{}", answer.committer.name, answer.committer.email),
        author.trim_end(),
        "the same person committed and authored"
    );
}

#[tokio::test]
async fn a_body_over_the_limit_is_cut_at_a_character_and_says_so() {
    let repository = Repository::new().await;
    let long = "é".repeat(BODY_BYTES);
    let sha = commit(&repository, &format!("Long\n\n{long}")).await;
    let answer = details(&repository, &sha).await.unwrap();
    assert!(answer.truncated, "a cut body was not reported as cut");
    assert!(
        answer.body.len() <= BODY_BYTES,
        "{} bytes",
        answer.body.len()
    );
    assert!(
        answer.body.len() > BODY_BYTES - 2,
        "the cut kept {} bytes of {BODY_BYTES}",
        answer.body.len()
    );
    assert!(
        answer.body.chars().all(|letter| letter == 'é'),
        "the cut split a character"
    );
    let exact = "x".repeat(BODY_BYTES);
    let sha = commit(&repository, &format!("Exact\n\n{exact}")).await;
    let answer = details(&repository, &sha).await.unwrap();
    assert_eq!(
        (answer.body.len(), answer.truncated),
        (BODY_BYTES, false),
        "a body of exactly the limit was reported as cut"
    );
}

async fn verbatim_commit(repository: &Repository, head: &str, message: &str) -> String {
    repository
        .git(&["commit-tree", "HEAD^{tree}", "-p", head, "-m", message])
        .await
        .trim()
        .to_owned()
}

#[tokio::test]
async fn trailing_whitespace_past_the_read_limit_is_no_cut_but_text_after_it_is() {
    let repository = Repository::new().await;
    let head = commit(&repository, "base").await;
    let padding = format!("{}\n", " \n\t".repeat(BODY_BYTES));
    let sha = verbatim_commit(&repository, &head, &format!("Short\n\nWhole body{padding}")).await;
    let answer = details(&repository, &sha).await.unwrap();
    assert_eq!(
        (answer.body.as_str(), answer.truncated),
        ("Whole body", false),
        "trailing whitespace past the read limit was reported as a cut"
    );
    let sha = verbatim_commit(
        &repository,
        &head,
        &format!("Short\n\nWhole body{padding}text after the gap"),
    )
    .await;
    let answer = details(&repository, &sha).await.unwrap();
    assert_eq!(
        (answer.body.as_str(), answer.truncated),
        ("Whole body", true),
        "text past the whitespace was dropped without a cut"
    );
}

#[tokio::test]
async fn a_git_failure_after_the_commit_resolved_is_internal_with_gits_message() {
    let repository = Repository::new().await;
    let sha = commit(&repository, "Title\n\nBody").await;
    let failing = GitService::new(
        repository.runner_with(&[(
            "GIT_CONFIG_PARAMETERS",
            "'log.date'='synthetic-failure'".into(),
        )]),
        repository.sandbox.home().to_owned(),
    );
    let read = |sha: String| {
        let failing = failing.clone();
        let root = repository.root.clone();
        async move {
            failing
                .commit_details(&root, &sha, &CancellationToken::new())
                .await
                .map_err(BackendError::from)
                .unwrap_err()
        }
    };
    let failed = read(sha).await;
    assert_eq!(
        (failed.code, failed.reason.as_deref()),
        (ErrorCode::Internal, None),
        "a failed Git read answered {failed:?}"
    );
    assert!(
        failed.message.contains("synthetic-failure"),
        "the answer lost Git's message: {failed:?}"
    );
    assert_eq!(
        refusal(read("0".repeat(40)).await),
        reason(ErrorCode::NotFound, "commit_not_found"),
        "an unknown commit stopped being commit_not_found"
    );
}

#[tokio::test]
async fn a_name_that_is_not_a_commit_is_refused_and_a_file_named_like_one_is_never_read() {
    let repository = Repository::new().await;
    commit(&repository, "first").await;
    for sha in [
        "HEAD",
        "--all",
        "abc",
        "main",
        &"a".repeat(41),
        "zzzz",
        &"a".repeat(63),
    ] {
        let error = details(&repository, sha).await.unwrap_err();
        assert_eq!(
            refusal(error),
            reason(ErrorCode::BadRequest, "commit_invalid"),
            "{sha:?} was read as a commit"
        );
    }
    let named_like_a_commit = "abcd1234";
    repository.write(named_like_a_commit, "a file named like a short id\n");
    repository
        .commit_all("adds a file named like a commit id")
        .await;
    for sha in [
        named_like_a_commit.to_owned(),
        "0".repeat(40),
        "f".repeat(64),
    ] {
        let error = details(&repository, &sha).await.unwrap_err();
        assert_eq!(
            refusal(error),
            reason(ErrorCode::NotFound, "commit_not_found"),
            "{sha} answered details"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn git_commit_details_answers_through_the_daemon() {
    let repository = Repository::new().await;
    let sha = commit_by(&repository, RILEY, "Title\n\nBody line\n").await;
    let daemon = Daemon::start(DaemonOptions {
        env: repository.daemon_env(),
    });
    let client = daemon.connect().await;
    let cwd = repository.root.to_string_lossy().into_owned();
    let answer = client
        .call::<GitCommitDetailsMethod>(GitCommitParams {
            cwd: cwd.clone(),
            sha: sha.clone(),
        })
        .await
        .unwrap();
    assert_eq!(answer.body, "Body line");
    let refused = client
        .call::<GitCommitDetailsMethod>(GitCommitParams {
            cwd,
            sha: "HEAD".to_owned(),
        })
        .await
        .unwrap_err();
    let CallError::Server(refused) = refused else {
        panic!("a refused sha reached no daemon answer: {refused:?}");
    };
    assert_eq!(
        refusal(refused),
        reason(ErrorCode::BadRequest, "commit_invalid")
    );
}
