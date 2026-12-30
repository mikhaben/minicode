use super::*;

#[tokio::test]
async fn history_and_commits_read_their_parents() {
    let repository = repo().await;
    let first = repository
        .git(&["rev-parse", "HEAD"])
        .await
        .trim()
        .to_owned();
    repository.write("a.txt", "beta\n");
    repository.write("b.txt", "bee\n");
    let second = repository.commit_all("second").await;
    let service = repository.service();
    let history = service
        .history(&repository.root, None, None, &never())
        .await
        .unwrap();
    let shas: Vec<&str> = history
        .commits
        .iter()
        .map(|commit| commit.sha.as_str())
        .collect();
    assert_eq!(shas, [second.as_str(), first.as_str()]);
    assert_eq!(history.head.as_deref(), Some(second.as_str()));
    assert!(history.commits[0].head && !history.commits[1].head);
    assert_eq!(
        history.commits[0].parents.as_slice(),
        std::slice::from_ref(&first)
    );
    assert_eq!(history.commits[0].subject, "second");
    let error = service
        .history(&repository.root, Some(501), None, &never())
        .await
        .unwrap_err();
    let error = BackendError::from(error);
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert!(
        error
            .message
            .ends_with("git_history_commits=500, asked for 501"),
        "{}",
        error.message
    );

    let files = service
        .commit_files(&repository.root, &second, &never())
        .await
        .unwrap();
    assert_eq!(
        rows(&files),
        [
            ("a.txt", GitFileStatus::Modified, 1, 1, false, false),
            ("b.txt", GitFileStatus::Added, 1, 0, false, false),
        ]
    );
    let diff = service
        .commit_file_diff(&repository.root, &second[..7], "a.txt", &never())
        .await
        .unwrap();
    assert_eq!(
        (diff.original.as_str(), diff.current.as_str()),
        ("alpha\n", "beta\n")
    );
    let root = service
        .commit_file_diff(&repository.root, &first, "a.txt", &never())
        .await
        .unwrap();
    assert_eq!(
        (root.status, root.original.as_str()),
        (GitFileStatus::Added, "")
    );
    let error = service
        .commit_files(&repository.root, "not-hex", &never())
        .await
        .unwrap_err();
    assert_eq!(
        refusal(error),
        reason(ErrorCode::BadRequest, "commit_invalid")
    );
    let error = service
        .commit_files(&repository.root, "abcdef12", &never())
        .await
        .unwrap_err();
    assert_eq!(
        refusal(error),
        reason(ErrorCode::NotFound, "commit_not_found")
    );
    let outside = repository.sandbox.root().join("outside");
    std::fs::create_dir(&outside).unwrap();
    assert!(
        service
            .history(&outside, None, None, &never())
            .await
            .unwrap()
            .commits
            .is_empty()
    );
}

#[tokio::test]
async fn commit_amend_and_head_message() {
    let repository = Repository::new().await;
    let service = repository.service();
    let error = service
        .head_message(&repository.root, &never())
        .await
        .unwrap_err();
    assert_eq!(refusal(error), reason(ErrorCode::BadRequest, "no_commits"));
    repository.write("a.txt", "alpha\n");
    service.stage_all(&repository.root).await.unwrap();
    let error = service
        .commit(&repository.root, "  ", false)
        .await
        .unwrap_err();
    assert_eq!(
        refusal(error),
        reason(ErrorCode::BadRequest, "message_empty")
    );
    service
        .commit(&repository.root, "Subject\n\nBody", false)
        .await
        .unwrap();
    assert_eq!(
        service
            .head_message(&repository.root, &never())
            .await
            .unwrap(),
        "Subject\n\nBody"
    );
    service
        .commit(&repository.root, "Reworded", true)
        .await
        .unwrap();
    assert_eq!(
        repository
            .git(&["rev-list", "--count", "HEAD"])
            .await
            .trim(),
        "1"
    );
    assert_eq!(
        service
            .head_message(&repository.root, &never())
            .await
            .unwrap(),
        "Reworded"
    );
}

#[tokio::test]
async fn staged_context_reads_the_index_then_falls_back() {
    let repository = repo().await;
    let service = repository.service();
    let error = service
        .staged_context(&repository.root, &never())
        .await
        .unwrap_err();
    assert_eq!(
        refusal(error),
        reason(ErrorCode::BadRequest, "nothing_to_summarize")
    );
    repository.write("a.txt", "beta\n");
    repository.write("new.txt", "new\n");
    let context = service
        .staged_context(&repository.root, &never())
        .await
        .unwrap();
    assert!(context.patch.contains("+beta"), "{}", context.patch);
    assert!(
        context.summary.contains("Untracked files:\nnew.txt"),
        "{}",
        context.summary
    );
    repository.git(&["add", "a.txt"]).await;
    let context = service
        .staged_context(&repository.root, &never())
        .await
        .unwrap();
    assert!(
        !context.summary.contains("Untracked"),
        "{}",
        context.summary
    );
    assert_eq!(context.branch.as_deref(), Some("main"));
}
