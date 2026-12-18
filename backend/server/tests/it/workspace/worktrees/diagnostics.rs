use super::*;

#[tokio::test]
async fn creating_a_worktree_from_an_umbrella_names_the_git_checkout_required() {
    let trees = Trees::new().await;
    let umbrella = trees.repo.sandbox.root().join("umbrella");
    std::fs::create_dir(&umbrella).unwrap();
    let project = trees
        .engine
        .core()
        .open_project(text(&umbrella))
        .await
        .unwrap();
    let error = trees
        .service
        .create_allowed(
            WorktreesCreateParams {
                project_id: project.id,
                branch: "feature/umbrella".to_owned(),
                ..Default::default()
            },
            &|| Ok(()),
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::BadRequest);
    assert_eq!(error.reason.as_deref(), Some("not_a_repository"));
    assert!(
        error.message.contains(&text(&umbrella)),
        "{}",
        error.message
    );
    assert!(
        error
            .message
            .contains("Choose the folder of the Git project"),
        "{}",
        error.message
    );
    let checkout = trees.create("feature/umbrella").await;
    assert_eq!(
        checkout.worktree.branch.as_deref(),
        Some("feature/umbrella")
    );
}

#[tokio::test]
async fn resolving_a_missing_project_folder_reports_which_folder_to_restore() {
    let trees = Trees::new().await;
    let missing = trees.repo.sandbox.root().join("gone");
    let error = trees
        .service
        .project(&text(&missing), &CancellationToken::new())
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    assert_eq!(error.reason.as_deref(), Some("project_folder_missing"));
    assert!(error.message.contains(&text(&missing)));
}
