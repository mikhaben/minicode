use super::*;
use minicode_protocol::worktrees::{
    Worktree, WorktreeRemovalReview, WorktreesList, WorktreesListParams, WorktreesRemoveReviewed,
    WorktreesRemoveReviewedParams,
};

fn reviewed(project: &str, tree: &Worktree) -> WorktreesRemoveReviewedParams {
    let branch = tree.branch.clone().unwrap();
    let head = tree.head.clone();
    let review = if tree.missing {
        WorktreeRemovalReview::Missing { branch, head }
    } else {
        WorktreeRemovalReview::Clean {
            identity: tree.removal_identity.clone().unwrap(),
            branch,
            head,
        }
    };
    WorktreesRemoveReviewedParams {
        project_id: project.into(),
        path: tree.path.clone(),
        review,
        app: None,
    }
}

async fn listed(client: &TestClient, project: &str) -> Vec<Worktree> {
    client
        .call::<WorktreesList>(WorktreesListParams {
            project_id: project.into(),
            app: None,
        })
        .await
        .unwrap()
        .worktrees
}

#[tokio::test(flavor = "multi_thread")]
async fn reviewed_removals_keep_a_later_checkout_that_gained_a_commit_or_was_replaced() {
    const PAUSE: &str = "workspace.remove.after_preflight";
    let repo = Repository::new().await;
    repo.write("file", "initial\n");
    repo.commit_all("initial").await;
    repo.git(&["update-ref", "refs/remotes/origin/main", "HEAD"])
        .await;
    let (daemon, client, project, first) =
        daemon_with_worktree(&repo, vec![("MINICODE_TEST_PAUSE".into(), PAUSE.into())]).await;
    let mut approve = Vec::new();
    for branch in ["later-commit", "later-replaced"] {
        let added = client
            .call::<WorktreesCreate>(WorktreesCreateParams {
                project_id: project.clone(),
                branch: branch.into(),
                ..Default::default()
            })
            .await
            .unwrap();
        approve.push(added.worktree.path);
    }
    let snapshot = listed(&client, &project).await;
    let approved = |path: &str| {
        let tree = snapshot.iter().find(|tree| tree.path == path).unwrap();
        assert_eq!(tree.unpushed, Some(0));
        reviewed(&project, tree)
    };
    let first_request = approved(&first);
    let removing = tokio::spawn({
        let client = daemon.connect().await;
        async move {
            client
                .call::<WorktreesRemoveReviewed>(first_request)
                .await
                .unwrap()
        }
    });
    let pause_dir = daemon.sandbox().root().join("pause");
    wait_for_file(&pause_dir.join(format!("{PAUSE}.reached")));
    repo.git_in(
        Path::new(&approve[0]),
        &["commit", "--allow-empty", "-qm", "Late commit"],
    )
    .await;
    repo.git(&["worktree", "remove", &approve[1]]).await;
    repo.git(&["worktree", "add", &approve[1], "later-replaced"])
        .await;
    std::fs::write(pause_dir.join(format!("{PAUSE}.release")), b"").unwrap();
    assert!(removing.await.unwrap().removed);
    assert!(!Path::new(&first).exists());
    for path in &approve {
        let result = client
            .call::<WorktreesRemoveReviewed>(approved(path))
            .await
            .unwrap();
        assert!(!result.removed, "{result:?}");
        assert!(Path::new(path).join("file").exists());
    }
}

#[tokio::test]
async fn reviewed_missing_removal_keeps_a_restored_folder_and_clears_an_absent_registration() {
    let repo = Repository::new().await;
    repo.write("file", "initial\n");
    repo.commit_all("initial").await;
    let (_daemon, client, project, tree) = daemon_with_worktree(&repo, Vec::new()).await;
    let parked = repo.sandbox.root().join("parked-checkout");
    std::fs::rename(&tree, &parked).unwrap();
    let snapshot = listed(&client, &project).await;
    let missing = snapshot.iter().find(|listed| listed.path == tree).unwrap();
    assert!(missing.missing);
    let request = reviewed(&project, missing);

    std::fs::rename(&parked, &tree).unwrap();
    std::fs::write(Path::new(&tree).join("local"), "Keep this local file").unwrap();
    let refused = client
        .call::<WorktreesRemoveReviewed>(request.clone())
        .await
        .unwrap();
    assert!(!refused.removed);
    assert!(
        refused
            .detail
            .unwrap()
            .contains("working folder is present")
    );
    assert_eq!(
        std::fs::read_to_string(Path::new(&tree).join("local")).unwrap(),
        "Keep this local file"
    );

    std::fs::rename(&tree, &parked).unwrap();
    assert!(
        client
            .call::<WorktreesRemoveReviewed>(request)
            .await
            .unwrap()
            .removed
    );
    assert!(
        !listed(&client, &project)
            .await
            .iter()
            .any(|listed| listed.path == tree)
    );
    assert!(parked.join("local").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn reviewed_removal_keeps_a_checkout_changed_at_the_final_handoff() {
    const PAUSE: &str = "workspace.remove.before_mutation";
    for missing in [true, false] {
        let repo = Repository::new().await;
        repo.write("file", "initial\n");
        repo.write(".gitignore", ".env\n");
        repo.commit_all("initial").await;
        repo.git(&["update-ref", "refs/remotes/origin/main", "HEAD"])
            .await;
        let (daemon, client, project, tree) =
            daemon_with_worktree(&repo, vec![("MINICODE_TEST_PAUSE".into(), PAUSE.into())]).await;
        let path = Path::new(&tree);
        std::fs::write(path.join(".env"), "keep this file").unwrap();
        let parked = repo.sandbox.root().join("parked-checkout");
        if missing {
            std::fs::rename(path, &parked).unwrap();
        }
        let snapshot = listed(&client, &project).await;
        let entry = snapshot.iter().find(|entry| entry.path == tree).unwrap();
        let request = reviewed(&project, entry);
        let removing = tokio::spawn(async move {
            client
                .call::<WorktreesRemoveReviewed>(request)
                .await
                .unwrap()
        });
        let pause_dir = daemon.sandbox().root().join("pause");
        wait_for_file(&pause_dir.join(format!("{PAUSE}.reached")));
        if missing {
            std::fs::rename(&parked, path).unwrap();
        } else {
            repo.git_in(path, &["commit", "--allow-empty", "-qm", "Late commit"])
                .await;
        }
        std::fs::write(pause_dir.join(format!("{PAUSE}.release")), b"").unwrap();
        let result = removing.await.unwrap();
        assert!(!result.removed, "removed a changed checkout: {result:?}");
        assert_eq!(
            std::fs::read_to_string(path.join(".env")).unwrap(),
            "keep this file"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn reviewed_removal_never_deletes_the_folder_that_reoccupied_the_claimed_path() {
    const PAUSE: &str = "workspace.remove.after_checkout_claim";
    let repo = Repository::new().await;
    repo.write("file", "initial\n");
    repo.commit_all("initial").await;
    repo.git(&["update-ref", "refs/remotes/origin/main", "HEAD"])
        .await;
    let (daemon, client, project, tree) =
        daemon_with_worktree(&repo, vec![("MINICODE_TEST_PAUSE".into(), PAUSE.into())]).await;
    let snapshot = listed(&client, &project).await;
    let entry = snapshot.iter().find(|entry| entry.path == tree).unwrap();
    let request = reviewed(&project, entry);
    let removing = tokio::spawn({
        let client = daemon.connect().await;
        async move {
            client
                .call::<WorktreesRemoveReviewed>(request)
                .await
                .unwrap()
        }
    });
    let pause_dir = daemon.sandbox().root().join("pause");
    wait_for_file(&pause_dir.join(format!("{PAUSE}.reached")));
    let path = Path::new(&tree);
    assert!(!path.exists());
    std::fs::create_dir(path).unwrap();
    std::fs::write(path.join(".env"), "new folder data").unwrap();
    std::fs::write(pause_dir.join(format!("{PAUSE}.release")), b"").unwrap();
    let result = removing.await.unwrap();
    assert!(result.removed, "{result:?}");
    assert_eq!(
        std::fs::read_to_string(path.join(".env")).unwrap(),
        "new folder data"
    );
    assert!(
        listed(&client, &project)
            .await
            .iter()
            .all(|tree| tree.path != entry.path)
    );
}
