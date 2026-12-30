use super::*;

async fn matching(repository: &Repository) {
    repository
        .git(&["config", "push.default", "matching"])
        .await;
}

async fn remote_head(repository: &Repository, branch: &str) -> String {
    let reference = format!("refs/heads/{branch}");
    repository
        .git_in(&repository.bare, &["rev-parse", &reference])
        .await
        .trim()
        .to_owned()
}

#[tokio::test]
async fn push_names_the_upstream_destination() {
    let repository = repo().await;
    let service = repository.service();
    service.push(&repository.root).await.unwrap();
    repository.git(&["checkout", "-qb", "other"]).await;
    repository.write("o.txt", "o\n");
    repository.commit_all("other").await;
    service.push(&repository.root).await.unwrap();
    let other_pushed = remote_head(&repository, "other").await;
    repository.write("o.txt", "local only\n");
    let other_local = repository.commit_all("other again").await;
    repository.git(&["checkout", "-q", "main"]).await;
    repository.write("a.txt", "main again\n");
    let main_local = repository.commit_all("main again").await;
    matching(&repository).await;
    service.push(&repository.root).await.unwrap();
    assert_eq!(remote_head(&repository, "main").await, main_local);
    assert_eq!(remote_head(&repository, "other").await, other_pushed);
    assert_ne!(other_pushed, other_local);
}

#[tokio::test]
async fn push_refuses_a_mirror_remote_before_pushing() {
    let repository = repo().await;
    repository
        .git(&["config", "remote.origin.mirror", "true"])
        .await;
    let service = repository.service();
    let error = service.push(&repository.root).await.unwrap_err();
    assert_eq!(
        refusal(error),
        reason(ErrorCode::BadRequest, "mirror_remote")
    );
    let refs = repository.git_in(&repository.bare, &["for-each-ref"]).await;
    assert_eq!(refs, "", "nothing reached the remote");
    let error = service.sync(&repository.root).await.unwrap_err();
    assert_eq!(
        refusal(error),
        reason(ErrorCode::BadRequest, "mirror_remote")
    );
}

#[tokio::test]
async fn push_pull_and_sync_through_a_bare_remote() {
    let repository = repo().await;
    let service = repository.service();
    let error = service.pull(&repository.root).await.unwrap_err();
    assert_eq!(refusal(error), reason(ErrorCode::BadRequest, "no_upstream"));
    service.push(&repository.root).await.unwrap();
    let peer = repository.clone_remote("peer").await;
    repository.write("a.txt", "beta\n");
    repository.commit_all("from a").await;
    service.push(&repository.root).await.unwrap();
    service.pull(&peer).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(peer.join("a.txt")).unwrap(),
        "beta\n"
    );
    std::fs::write(peer.join("b.txt"), "from b\n").unwrap();
    repository.git_in(&peer, &["add", "b.txt"]).await;
    repository.git_in(&peer, &["commit", "-qm", "from b"]).await;
    repository.write("c.txt", "from a\n");
    repository.commit_all("from a again").await;
    service.sync(&repository.root).await.unwrap();
    service.sync(&peer).await.unwrap();
    service.sync(&repository.root).await.unwrap();
    assert!(repository.root.join("b.txt").exists());
    assert!(peer.join("c.txt").exists());
    let index = service
        .diff_index(&repository.root, true, Some(CAP), &never())
        .await
        .unwrap();
    assert_eq!(
        (index.sync.ahead, index.sync.behind, index.sync.head_pushed),
        (0, 0, true)
    );
    assert_eq!(index.sync.upstream.as_deref(), Some("origin/main"));
}

async fn pushed_repo() -> Repository {
    let repository = repo().await;
    repository
        .git(&["push", "-q", "-u", "origin", "main"])
        .await;
    repository
}

#[tokio::test]
async fn sync_counts_unpushed_commits_against_the_upstream() {
    let repository = pushed_repo().await;
    repository.write("a.txt", "beta\n");
    repository.commit_all("unpushed").await;
    let sync = repository
        .service()
        .diff_index(&repository.root, true, Some(CAP), &never())
        .await
        .unwrap()
        .sync;
    assert_eq!(sync.remote.as_deref(), Some("origin"));
    assert_eq!(sync.upstream.as_deref(), Some("origin/main"));
    assert_eq!(sync.default_branch.as_deref(), Some("main"));
    assert_eq!((sync.ahead, sync.behind, sync.ahead_of_default), (1, 0, 1));
}

#[tokio::test]
async fn sync_counts_a_branch_without_upstream_against_the_default_branch() {
    let repository = pushed_repo().await;
    repository.git(&["checkout", "-qb", "feature"]).await;
    repository.write("a.txt", "beta\n");
    repository.commit_all("feature work").await;
    let service = repository.service();
    let index = service
        .diff_index(&repository.root, true, Some(CAP), &never())
        .await
        .unwrap();
    assert_eq!(index.branch.as_deref(), Some("feature"));
    assert_eq!(index.sync.upstream, None);
    assert_eq!((index.sync.ahead, index.sync.ahead_of_default), (1, 1));
    let context = service
        .range_context(&repository.root, &never())
        .await
        .unwrap();
    assert_eq!(
        (
            context.base.as_str(),
            context.head.as_str(),
            context.commit_summary.as_str()
        ),
        ("main", "feature", "feature work\n")
    );
}

#[tokio::test]
async fn head_pushed_holds_without_an_upstream() {
    let repository = pushed_repo().await;
    repository.git(&["checkout", "-qb", "feature"]).await;
    repository.write("a.txt", "beta\n");
    repository.commit_all("feature").await;
    let service = repository.service();
    let index = service
        .diff_index(&repository.root, true, Some(CAP), &never())
        .await
        .unwrap();
    assert!(!index.sync.head_pushed);
    repository.git(&["push", "-q", "origin", "feature"]).await;
    let sync = service
        .diff_index(&repository.root, true, Some(CAP), &never())
        .await
        .unwrap()
        .sync;
    assert_eq!((sync.upstream, sync.head_pushed), (None, true));
}
