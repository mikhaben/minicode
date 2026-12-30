use super::*;

#[tokio::test]
async fn diff_index_lists_modified_and_untracked() {
    let repository = repo().await;
    repository.write("a.txt", "beta\n");
    repository.write("new.txt", "new\n");
    let index = repository
        .service()
        .diff_index(&repository.root, true, Some(CAP), &never())
        .await
        .unwrap();
    assert_eq!(
        rows(&index.files),
        [
            ("a.txt", GitFileStatus::Modified, 1, 1, false, true),
            ("new.txt", GitFileStatus::Untracked, 1, 0, false, true),
        ]
    );
    assert_eq!(
        index.files[0].path,
        repository.root.join("a.txt").to_string_lossy()
    );
    assert_eq!(index.branch.as_deref(), Some("main"));
    assert!(index.head.is_some());
    assert_eq!(
        (index.additions, index.deletions, index.truncated),
        (2, 1, false)
    );
    assert_eq!(index.sync.remote.as_deref(), Some("origin"));
}

#[tokio::test]
async fn diff_files_keep_paths_relative_to_a_nested_folder() {
    let repository = repo().await;
    repository.write("src/app.ts", "old\n");
    repository.commit_all("app").await;
    repository.write("src/app.ts", "new\n");
    repository.write("src/loose.ts", "loose\n");
    let nested = repository.root.join("src");
    let service = repository.service();
    let index = service
        .diff_index(&nested, false, Some(CAP), &never())
        .await
        .unwrap();
    let relative: Vec<&str> = index
        .files
        .iter()
        .map(|file| file.relative.as_str())
        .collect();
    assert_eq!(relative, ["app.ts", "loose.ts"]);
    assert_eq!(index.sync.remote, None, "no sync was asked for");
    let diff = service
        .file_diff(&nested, "app.ts", false, &never())
        .await
        .unwrap();
    assert_eq!(
        (diff.original.as_str(), diff.current.as_str()),
        ("old\n", "new\n")
    );
}

#[tokio::test]
async fn changes_before_the_first_commit_combine_index_and_working_tree() {
    let repository = Repository::new().await;
    repository.write("staged.txt", "one\ntwo\n");
    repository.git(&["add", "staged.txt"]).await;
    repository.write("loose.txt", "x\n");
    let index = repository
        .service()
        .diff_index(&repository.root, false, Some(CAP), &never())
        .await
        .unwrap();
    assert_eq!(index.head, None);
    assert_eq!(
        rows(&index.files),
        [
            ("loose.txt", GitFileStatus::Untracked, 1, 0, false, true),
            ("staged.txt", GitFileStatus::Added, 2, 0, true, false),
        ]
    );
}

#[tokio::test]
async fn the_changes_list_cuts_each_section_at_its_cap_and_reports_totals() {
    let repository = repo().await;
    for index in 0..CAP + 5 {
        repository.write(&format!("many/f{index}.txt"), "x\n");
    }
    repository.write("z-staged.txt", "staged\n");
    repository.git(&["add", "z-staged.txt"]).await;
    repository.write("a.txt", "edited\n");
    let service = repository.service();
    let index = service
        .diff_index(&repository.root, false, Some(CAP), &never())
        .await
        .unwrap();
    assert!(index.truncated);
    assert_eq!(
        (index.total, index.staged_total, index.unstaged_total),
        (CAP as u64 + 7, 1, CAP as u64 + 6)
    );
    assert_eq!(index.files.len(), CAP + 1);
    let a = index.files.iter().find(|file| file.relative == "a.txt");
    assert!(
        a.is_some_and(|file| file.status == GitFileStatus::Modified),
        "a tracked edit is listed before untracked files"
    );
    assert!(
        index
            .files
            .iter()
            .any(|file| file.relative == "z-staged.txt" && file.staged)
    );
    let every = service
        .diff_index(&repository.root, false, None, &never())
        .await
        .unwrap();
    assert!(!every.truncated);
    assert_eq!(every.files.len(), CAP + 7);
}

#[tokio::test]
async fn file_diff_separates_staged_and_unstaged_sides() {
    let repository = repo().await;
    repository.write("a.txt", "beta\n");
    repository.git(&["add", "a.txt"]).await;
    repository.write("a.txt", "gamma\n");
    let service = repository.service();
    let staged = service
        .file_diff(&repository.root, "a.txt", true, &never())
        .await
        .unwrap();
    assert_eq!(
        (staged.original.as_str(), staged.current.as_str()),
        ("alpha\n", "beta\n")
    );
    let unstaged = service
        .file_diff(&repository.root, "a.txt", false, &never())
        .await
        .unwrap();
    assert_eq!(
        (unstaged.original.as_str(), unstaged.current.as_str()),
        ("beta\n", "gamma\n")
    );
    repository.write("new.txt", "fresh\n");
    let untracked = service
        .file_diff(&repository.root, "new.txt", false, &never())
        .await
        .unwrap();
    assert_eq!(
        (untracked.status, untracked.original.as_str()),
        (GitFileStatus::Untracked, "")
    );
    let error = service
        .file_diff(&repository.root, "../x", false, &never())
        .await
        .unwrap_err();
    assert_eq!(
        refusal(error),
        reason(ErrorCode::BadRequest, "path_invalid")
    );
    let outside = repository.sandbox.root().join("outside");
    std::fs::create_dir(&outside).unwrap();
    let error = service
        .file_diff(&outside, "a.txt", false, &never())
        .await
        .unwrap_err();
    assert_eq!(
        refusal(error),
        reason(ErrorCode::BadRequest, "not_a_repository")
    );
}

#[tokio::test]
async fn diff_stats_count_net_changes_and_untracked_lines() {
    let repository = repo().await;
    let service = repository.service();
    repository.write("a.txt", "beta\n");
    repository.git(&["add", "a.txt"]).await;
    repository.write("a.txt", "alpha\n");
    repository.write("new.txt", "one\ntwo\n");
    let stats = service
        .diff_stats(&repository.root, &never())
        .await
        .unwrap();
    assert_eq!((stats.files, stats.additions, stats.deletions), (1, 2, 0));
    let outside = repository.sandbox.root().join("outside");
    std::fs::create_dir(&outside).unwrap();
    let stats = service.diff_stats(&outside, &never()).await.unwrap();
    assert_eq!(stats.files, 0);
}

#[tokio::test]
async fn non_ascii_paths_and_split_staged_renames() {
    let repository = Repository::new().await;
    repository.write("a.txt", "alpha\n");
    repository.write("файл.txt", "one\n");
    repository.commit_all("initial").await;
    repository.git(&["mv", "a.txt", "b.txt"]).await;
    repository.write("файл.txt", "one\ntwo\n");
    let service = repository.service();
    let index = service
        .diff_index(&repository.root, false, None, &never())
        .await
        .unwrap();
    assert_eq!(
        rows(&index.files),
        [
            ("a.txt", GitFileStatus::Deleted, 0, 1, true, false),
            ("b.txt", GitFileStatus::Added, 1, 0, true, false),
            ("файл.txt", GitFileStatus::Modified, 1, 0, false, true),
        ]
    );
    let stats = service
        .diff_stats(&repository.root, &never())
        .await
        .unwrap();
    assert_eq!((stats.files, stats.additions, stats.deletions), (3, 2, 1));
    let head = repository.commit_all("rename and edit").await;
    let files = service
        .commit_files(&repository.root, &head, &never())
        .await
        .unwrap();
    let files: Vec<(&str, GitFileStatus, u64)> = files
        .iter()
        .map(|file| (file.relative.as_str(), file.status, file.additions))
        .collect();
    assert_eq!(
        files,
        [
            ("a.txt", GitFileStatus::Deleted, 0),
            ("b.txt", GitFileStatus::Added, 1),
            ("файл.txt", GitFileStatus::Modified, 1),
        ]
    );
}

#[tokio::test]
async fn a_symbolic_links_diff_shows_its_target_name() {
    let repository = repo().await;
    let secret = repository.sandbox.root().join("secret.txt");
    std::fs::write(&secret, "outside content\n").unwrap();
    std::os::unix::fs::symlink(&secret, repository.root.join("link")).unwrap();
    let diff = repository
        .service()
        .file_diff(&repository.root, "link", false, &never())
        .await
        .unwrap();
    assert_eq!(diff.current, secret.display().to_string());
    assert!(!diff.current.contains("outside content"), "{diff:?}");
}
