use std::os::unix::fs::symlink;
use std::sync::Arc;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::search::SearchOptions;
use minicode_workspace::{files::FilesService, search::SearchService};
use tokio_util::sync::CancellationToken;

use super::fixtures::Repository;

#[tokio::test]
async fn rh_git_and_search_keep_colliding_names_exact() {
    let repo = Repository::new().await;
    repo.write("base", "base\n");
    repo.commit_all("base").await;
    for name in ["report", " report ", "a/b", "a\\b"] {
        repo.write(name, "needle\n");
    }
    repo.service()
        .discard_file(&repo.root, " report ")
        .await
        .unwrap();
    assert_eq!(repo.read("report"), "needle\n");
    assert!(!repo.root.join(" report ").exists());
    repo.service()
        .discard_file(&repo.root, "a\\b")
        .await
        .unwrap();
    assert_eq!(repo.read("a/b"), "needle\n");
    assert!(!repo.root.join("a\\b").exists());
    repo.write(" a\\b ", "needle\n");
    repo.commit_all("names").await;
    let files = FilesService::new(repo.runner.clone(), repo.sandbox.home().to_owned());
    let search = SearchService::new(repo.runner.clone(), files);
    let result = search
        .grep(
            &repo.root,
            "needle",
            &SearchOptions::default(),
            &CancellationToken::new(),
            4 * 1024 * 1024,
            Arc::new(|_| {}),
        )
        .await
        .unwrap()
        .unwrap();
    let found = result
        .matches
        .iter()
        .find(|found| found.relative == " a\\b ")
        .unwrap();
    assert_eq!(std::fs::read_to_string(&found.path).unwrap(), "needle\n");
}

#[tokio::test]
async fn rh_file_diff_refuses_linked_ancestors_but_shows_leaf_link_text() {
    let repo = Repository::new().await;
    repo.write("base", "base\n");
    repo.commit_all("base").await;
    let outside = repo.sandbox.root().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("private"), b"private bytes").unwrap();
    symlink(&outside, repo.root.join("linked")).unwrap();
    let result = repo
        .service()
        .file_diff(
            &repo.root,
            "linked/private",
            false,
            &CancellationToken::new(),
        )
        .await;
    assert!(result.is_err(), "{result:?}");
    symlink(outside.join("private"), repo.root.join("leaf")).unwrap();
    let diff = repo
        .service()
        .file_diff(&repo.root, "leaf", false, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(diff.current, outside.join("private").display().to_string());
    assert!(!diff.current.contains("private bytes"));
}

#[tokio::test]
async fn rh_invalid_regex_retains_the_git_diagnostic() {
    let repo = Repository::new().await;
    repo.write("file", "needle\n");
    repo.commit_all("base").await;
    let files = FilesService::new(repo.runner.clone(), repo.sandbox.home().to_owned());
    let service = SearchService::new(repo.runner.clone(), files);
    let options = SearchOptions {
        regex: true,
        ..Default::default()
    };
    let error = service
        .grep(
            &repo.root,
            "[",
            &options,
            &CancellationToken::new(),
            4 * 1024 * 1024,
            Arc::new(|_| {}),
        )
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("fatal:") && error.to_string().contains("'['"),
        "{error}"
    );
    let plain = repo.sandbox.root().join("plain");
    std::fs::create_dir(&plain).unwrap();
    let error = service
        .scan(
            &plain,
            "[",
            &options,
            &CancellationToken::new(),
            Arc::new(|_| {}),
        )
        .await
        .unwrap_err();
    let error: BackendError = error.into();
    assert_eq!(error.reason.as_deref(), Some("search_backend_unavailable"));
}

#[tokio::test]
async fn rh_oversized_git_blobs_are_never_reported_missing() {
    let repo = Repository::new().await;
    let cap = 8 * 1024 * 1024;
    std::fs::write(repo.root.join("boundary"), vec![b'x'; cap + 1]).unwrap();
    std::fs::write(repo.root.join("truncated"), vec![b'y'; cap * 2]).unwrap();
    let sha = repo.commit_all("large").await;
    for name in ["boundary", "truncated"] {
        let diff = repo
            .service()
            .commit_file_diff(&repo.root, &sha, name, &CancellationToken::new())
            .await
            .unwrap();
        assert!(diff.too_large, "{name}: {diff:?}");
        assert!(diff.original.is_empty() && diff.current.is_empty());
    }
}

#[tokio::test]
async fn rh_editor_saves_long_basenames_without_temp_leaks() {
    let repo = Repository::new().await;
    let path = repo.root.join("x".repeat(240));
    std::fs::write(&path, b"before").unwrap();
    let service = FilesService::new(repo.runner.clone(), repo.sandbox.home().to_owned());
    service
        .write_text(
            path.to_str().unwrap(),
            "after".to_owned(),
            Some("before".to_owned()),
        )
        .await
        .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"after");
    assert!(!std::fs::read_dir(&repo.root).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp")
    }));
}

#[tokio::test]
async fn rh_historical_diffs_stay_inside_the_opened_subfolder() {
    let repo = Repository::new().await;
    repo.write("file", "root before\n");
    repo.write("sub/file", "sub before\n");
    repo.commit_all("before").await;
    repo.write("file", "root after\n");
    repo.write("sub/file", "sub after\n");
    let sha = repo.commit_all("after").await;
    let sub = repo.root.join("sub");
    let files = repo
        .service()
        .commit_files(&sub, &sha, &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].relative, "file");
    assert_eq!(files[0].path, sub.join("file").display().to_string());
    let diff = repo
        .service()
        .commit_file_diff(&sub, &sha, "file", &CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(
        (diff.original.as_str(), diff.current.as_str()),
        ("sub before\n", "sub after\n")
    );
}

#[tokio::test]
async fn rh_final_ownership_refusal_leaves_the_automatic_branch_unchanged() {
    let repo = Repository::new().await;
    repo.write("base", "base\n");
    repo.commit_all("base").await;
    let path = repo.sandbox.root().join("worker");
    repo.git(&[
        "worktree",
        "add",
        "-b",
        "mc/temporary",
        path.to_str().unwrap(),
    ])
    .await;
    let path = path.canonicalize().unwrap();
    let result = minicode_git::worktree_git::rename_host_worktree_branch(
        &repo.runner,
        &repo.root,
        &path,
        "mc/temporary",
        "generated",
        &CancellationToken::new(),
        || async {
            Err(BackendError::new(ErrorCode::Conflict, "session moved")
                .with_reason("ownership_lost"))
        },
    )
    .await;
    let error: BackendError = result.unwrap_err().into();
    assert_eq!(error.reason.as_deref(), Some("ownership_lost"));
    assert_eq!(
        repo.git_in(&path, &["branch", "--show-current"])
            .await
            .trim(),
        "mc/temporary"
    );
    assert_eq!(repo.git(&["branch", "--list", "generated"]).await, "");
}
