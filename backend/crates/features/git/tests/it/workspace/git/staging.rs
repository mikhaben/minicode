use super::*;

#[tokio::test]
async fn stage_contents_stages_a_partial_version() {
    let repository = Repository::new().await;
    repository.write("a.txt", "alpha\nbeta\ngamma\ndelta\n");
    repository.commit_all("initial").await;
    repository.write("a.txt", "alpha\nBETA\ngamma\nDELTA\n");
    let service = repository.service();
    service
        .stage_contents(&repository.root, "a.txt", "alpha\nBETA\ngamma\ndelta\n")
        .await
        .unwrap();
    let unstaged = service
        .file_diff(&repository.root, "a.txt", false, &never())
        .await
        .unwrap();
    assert_eq!(unstaged.original, "alpha\nBETA\ngamma\ndelta\n");
    assert_eq!(unstaged.current, "alpha\nBETA\ngamma\nDELTA\n");
    let huge = "x".repeat(8 * 1024 * 1024 + 1);
    let error = service
        .stage_contents(&repository.root, "a.txt", &huge)
        .await
        .unwrap_err();
    assert_eq!(BackendError::from(error).code, ErrorCode::LimitExceeded);
}

#[tokio::test]
async fn stage_file_named_like_a_glob_stages_only_that_file() {
    let repository = repo().await;
    repository.write("*.txt", "literal\n");
    repository.write("other.txt", "other\n");
    repository.write("a.txt", "edited\n");
    let service = repository.service();
    service.stage_file(&repository.root, "*.txt").await.unwrap();
    let staged = repository
        .git(&["diff", "--cached", "--name-only", "-z"])
        .await;
    let staged: Vec<&str> = staged.split('\0').filter(|path| !path.is_empty()).collect();
    assert_eq!(staged, ["*.txt"]);
    service
        .unstage_file(&repository.root, "*.txt")
        .await
        .unwrap();
    assert_eq!(
        repository.git(&["diff", "--cached", "--name-only"]).await,
        ""
    );
    let error = service
        .stage_file(&repository.root, "../secret")
        .await
        .unwrap_err();
    assert_eq!(
        refusal(error),
        reason(ErrorCode::BadRequest, "path_invalid")
    );
}

#[tokio::test]
async fn stage_all_and_unstage_all_keep_the_working_copy() {
    let repository = repo().await;
    repository.write("a.txt", "edited\n");
    repository.write("new.txt", "new\n");
    let service = repository.service();
    service.stage_all(&repository.root).await.unwrap();
    let staged = repository.git(&["diff", "--cached", "--name-only"]).await;
    assert_eq!(staged.lines().collect::<Vec<_>>(), ["a.txt", "new.txt"]);
    service.unstage_all(&repository.root).await.unwrap();
    assert_eq!(
        repository.git(&["diff", "--cached", "--name-only"]).await,
        ""
    );
    assert_eq!(
        (repository.read("a.txt"), repository.read("new.txt")),
        ("edited\n".to_owned(), "new\n".to_owned())
    );
}

#[tokio::test]
async fn discard_file_keeps_the_staged_version_and_removes_untracked() {
    let repository = repo().await;
    repository.write("a.txt", "beta\n");
    repository.git(&["add", "a.txt"]).await;
    repository.write("a.txt", "gamma\n");
    repository.write("new.txt", "new\n");
    repository.write("loose/inner.txt", "x\n");
    let service = repository.service();
    for path in ["a.txt", "new.txt", "loose"] {
        service.discard_file(&repository.root, path).await.unwrap();
    }
    assert_eq!(repository.read("a.txt"), "beta\n");
    assert!(!repository.root.join("new.txt").exists());
    assert!(!repository.root.join("loose").exists());
    let index = service
        .diff_index(&repository.root, false, Some(CAP), &never())
        .await
        .unwrap();
    assert_eq!(
        rows(&index.files),
        [("a.txt", GitFileStatus::Modified, 1, 1, true, false)]
    );
}

#[tokio::test]
async fn discard_file_never_follows_a_link_out_of_the_repository() {
    let repository = repo().await;
    let outside = repository.sandbox.root().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("keep.txt"), "keep").unwrap();
    std::os::unix::fs::symlink(&outside, repository.root.join("link")).unwrap();
    let service = repository.service();
    let _ = service
        .discard_file(&repository.root, "link/keep.txt")
        .await;
    assert_eq!(
        std::fs::read_to_string(outside.join("keep.txt")).unwrap(),
        "keep"
    );
}

#[tokio::test]
async fn discard_all_keeps_staged_ignored_nested_repositories_and_untouched_folders() {
    let repository = Repository::new().await;
    repository.write(".gitignore", "keep.log\n");
    repository.write("a.txt", "alpha\n");
    repository.write("b.txt", "one\n");
    repository.commit_all("initial").await;
    repository.write("a.txt", "edited\n");
    repository.write("b.txt", "two\n");
    repository.git(&["add", "b.txt"]).await;
    repository.write("b.txt", "three\n");
    repository.write("keep.log", "log\n");
    repository.write("gone/deep/x.txt", "x\n");
    repository.write("kept/y.txt", "y\n");
    std::fs::create_dir_all(repository.root.join("kept/empty")).unwrap();
    std::fs::create_dir(repository.root.join("emptydir")).unwrap();
    let nested = repository.root.join("nested");
    std::fs::create_dir(&nested).unwrap();
    repository.git_in(&nested, &["init", "-q"]).await;
    std::fs::write(nested.join("own.txt"), "own").unwrap();
    repository
        .service()
        .discard_all(&repository.root)
        .await
        .unwrap();
    assert_eq!(repository.read("a.txt"), "alpha\n");
    assert_eq!(repository.read("b.txt"), "two\n");
    assert_eq!(
        repository
            .git(&["diff", "--cached", "--name-only"])
            .await
            .trim(),
        "b.txt"
    );
    assert_eq!(repository.read("keep.log"), "log\n");
    assert_eq!(
        std::fs::read_to_string(nested.join("own.txt")).unwrap(),
        "own"
    );
    assert!(!repository.root.join("gone").exists());
    assert!(!repository.root.join("kept/y.txt").exists());
    assert!(repository.root.join("kept/empty").is_dir());
    assert!(repository.root.join("emptydir").is_dir());
}
