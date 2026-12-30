use super::*;

#[tokio::test]
async fn committed_edits_in_nested_repo_leave_parent_review() {
    let place = Place::new().await;
    place
        .commit(&[("edit.txt", "A\n"), ("gone/delete.txt", "A\n")])
        .await;
    let parent = place.root().parent().unwrap();
    let cwd = parent.display().to_string();
    place.service.ensure("s1", parent).await.unwrap();
    place
        .edit_in(
            "s1",
            parent,
            &[
                ("repository/edit.txt", Some("B\n")),
                ("repository/created.txt", Some("B\n")),
                ("repository/gone/delete.txt", None),
            ],
        )
        .await;
    std::fs::remove_dir(place.root().join("gone")).unwrap();
    let status = place.service.status("s1", &cwd).await.unwrap();
    let relatives: Vec<_> = status
        .files
        .iter()
        .map(|file| file.relative.as_str())
        .collect();
    assert_eq!(
        relatives,
        [
            "repository/created.txt",
            "repository/edit.txt",
            "repository/gone/delete.txt"
        ]
    );
    assert!(status.files.iter().all(|file| file.undoable));
    place
        .service
        .settle("s1", parent, Vec::new())
        .await
        .unwrap();
    place.repo.commit_all("B").await;
    assert!(
        place
            .service
            .status("s1", &cwd)
            .await
            .unwrap()
            .files
            .is_empty()
    );
}

#[tokio::test]
async fn undo_in_nested_repo_leaves_its_index() {
    let place = Place::new().await;
    place
        .commit(&[("edit.txt", "A\n"), ("delete.txt", "A\n")])
        .await;
    let parent = place.root().parent().unwrap();
    let cwd = parent.display().to_string();
    place.service.ensure("s1", parent).await.unwrap();
    place
        .edit_in(
            "s1",
            parent,
            &[
                ("repository/edit.txt", Some("B\n")),
                ("repository/created.txt", Some("B\n")),
                ("repository/delete.txt", None),
            ],
        )
        .await;
    place.repo.git(&["add", "-A"]).await;
    let staged = place.repo.git(&["diff", "--cached"]).await;
    let status = place.service.undo("s1", &cwd, None, None).await.unwrap();
    assert!(status.files.is_empty());
    assert_eq!(place.read("edit.txt").as_deref(), Some("A\n"));
    assert_eq!(place.read("delete.txt").as_deref(), Some("A\n"));
    assert_eq!(place.read("created.txt"), None);
    assert_eq!(place.repo.git(&["diff", "--cached"]).await, staged);
}

#[tokio::test]
async fn parent_review_keeps_repositories_and_plain_paths_separate() {
    let place = Place::new().await;
    place.commit(&[("app.txt", "A\n")]).await;
    let parent = place.root().parent().unwrap();
    let cwd = parent.display().to_string();
    let other = parent.join("other");
    std::fs::create_dir(&other).unwrap();
    place.repo.git_in(&other, &["init"]).await;
    write_in(&other, "app.txt", b"A\n");
    place.repo.git_in(&other, &["add", "-A"]).await;
    place.repo.git_in(&other, &["commit", "-qm", "A"]).await;
    write_in(parent, "plain/app.txt", b"A\n");
    place.service.ensure("s1", parent).await.unwrap();
    place
        .edit_in(
            "s1",
            parent,
            &[
                ("repository/app.txt", Some("B\n")),
                ("other/app.txt", Some("B\n")),
                ("plain/app.txt", Some("B\n")),
            ],
        )
        .await;
    let status = place.service.status("s1", &cwd).await.unwrap();
    assert_eq!(status.files.len(), 3);
    place.repo.commit_all("B").await;
    let status = place.service.status("s1", &cwd).await.unwrap();
    let relatives: Vec<_> = status
        .files
        .iter()
        .map(|file| file.relative.as_str())
        .collect();
    assert_eq!(relatives, ["other/app.txt", "plain/app.txt"]);
    place.repo.git_in(&other, &["add", "-A"]).await;
    let staged = place.repo.git_in(&other, &["diff", "--cached"]).await;
    place.service.undo("s1", &cwd, None, None).await.unwrap();
    assert_eq!(read_in(&other, "app.txt").as_deref(), Some("A\n"));
    assert_eq!(read_in(parent, "plain/app.txt").as_deref(), Some("A\n"));
    assert_eq!(place.read("app.txt").as_deref(), Some("B\n"));
    assert_eq!(
        place.repo.git_in(&other, &["diff", "--cached"]).await,
        staged
    );
}

#[tokio::test]
async fn nested_correction_relative_aliases_keep_the_tool_path() {
    let place = Place::new().await;
    place.commit(&[("app.txt", "A\n")]).await;
    let parent = place.root().parent().unwrap();
    std::os::unix::fs::symlink(place.root(), parent.join("alias")).unwrap();
    let mut aliases = vec!["alias"];
    if std::fs::canonicalize(parent.join("REPOSITORY")).ok()
        == Some(std::fs::canonicalize(place.root()).unwrap())
    {
        aliases.push("REPOSITORY");
    }
    for (index, alias) in aliases.into_iter().enumerate() {
        let id = format!("alias{index}");
        let path = format!("{alias}/app.txt");
        place.service.ensure(&id, parent).await.unwrap();
        place
            .service
            .prepare(&id, parent, std::slice::from_ref(&path))
            .await
            .unwrap();
        place.write("app.txt", "B\n");
        place
            .service
            .capture(&id, parent, std::slice::from_ref(&path))
            .await
            .unwrap();
        if alias == "REPOSITORY" {
            let status = place
                .service
                .status(&id, &parent.display().to_string())
                .await
                .unwrap();
            assert_eq!(status.files[0].relative, path);
        }
        place.service.forget(&id).await.unwrap();
        place.write("app.txt", "A\n");
    }
    let outside = place.repo.sandbox.root().join("outside");
    let project = parent.join("project");
    std::fs::create_dir(&outside).unwrap();
    std::fs::create_dir(&project).unwrap();
    write_in(&outside, "app.txt", b"private\n");
    std::os::unix::fs::symlink(&outside, project.join("escape")).unwrap();
    place.service.ensure("escape", &project).await.unwrap();
    place
        .service
        .prepare("escape", &project, &["escape/app.txt".to_owned()])
        .await
        .unwrap();
    place
        .service
        .capture("escape", &project, &["escape/app.txt".to_owned()])
        .await
        .unwrap();
    assert!(
        place
            .service
            .status("escape", &project.display().to_string())
            .await
            .unwrap()
            .files
            .is_empty()
    );
    assert_eq!(read_in(&outside, "app.txt").as_deref(), Some("private\n"));
}

#[tokio::test]
async fn nested_correction_unavailable_repository_keeps_snapshot_review() {
    for nested in [false, true] {
        let place = Place::new().await;
        place.commit(&[("app.txt", "A\n")]).await;
        let root = if nested {
            place.root().parent().unwrap()
        } else {
            place.root()
        };
        let path = if nested {
            "repository/app.txt"
        } else {
            "app.txt"
        };
        let cwd = root.display().to_string();
        place.service.ensure("s1", root).await.unwrap();
        place.edit_in("s1", root, &[(path, Some("B\n"))]).await;
        std::fs::rename(
            place.root().join(".git"),
            place.repo.sandbox.root().join("saved-git"),
        )
        .unwrap();
        let status = place.service.status("s1", &cwd).await.unwrap();
        assert_eq!(status.files.len(), 1, "nested={nested}");
        assert_eq!(status.files[0].relative, path);
        assert!(status.files[0].undoable);
        place.service.undo("s1", &cwd, None, None).await.unwrap();
        assert_eq!(place.read("app.txt").as_deref(), Some("A\n"));
    }
}

#[tokio::test]
async fn nested_correction_deleted_repository_keeps_snapshot_review() {
    let place = Place::new().await;
    place.commit(&[("app.txt", "A\n")]).await;
    let parent = place.root().parent().unwrap();
    let cwd = parent.display().to_string();
    place.service.ensure("s1", parent).await.unwrap();
    place
        .edit_in("s1", parent, &[("repository/app.txt", Some("B\n"))])
        .await;
    std::fs::rename(place.root(), parent.join("moved-repository")).unwrap();
    let status = place.service.status("s1", &cwd).await.unwrap();
    assert_eq!(status.files.len(), 1);
    assert_eq!(status.files[0].relative, "repository/app.txt");
    assert!(!status.files[0].undoable);
}

#[tokio::test]
async fn nested_correction_ensure_ignores_repository_directory_entries() {
    let place = Place::new().await;
    place.commit(&[("app.txt", "A\n")]).await;
    let inner = place.root().join("inner");
    std::fs::create_dir(&inner).unwrap();
    place.repo.git_in(&inner, &["init"]).await;
    write_in(&inner, "app.txt", b"inner A\n");
    place.repo.git_in(&inner, &["add", "-A"]).await;
    place.repo.git_in(&inner, &["commit", "-qm", "A"]).await;
    place.service.ensure("s1", place.root()).await.unwrap();
    place
        .edit(
            "s1",
            &[
                ("inner/app.txt", Some("inner B\n")),
                ("app.txt", Some("B\n")),
            ],
        )
        .await;
    assert_eq!(place.relatives("s1").await, ["app.txt", "inner/app.txt"]);
    place.repo.git_in(&inner, &["add", "-A"]).await;
    place.repo.git_in(&inner, &["commit", "-qm", "B"]).await;
    assert_eq!(place.relatives("s1").await, ["app.txt"]);
    place
        .service
        .undo("s1", &place.cwd(), None, None)
        .await
        .unwrap();
    assert_eq!(place.read("app.txt").as_deref(), Some("A\n"));
    assert_eq!(read_in(&inner, "app.txt").as_deref(), Some("inner B\n"));
}
