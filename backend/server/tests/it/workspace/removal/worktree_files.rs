use super::*;

#[tokio::test]
async fn a_worktree_lands_by_merge_or_squash_on_its_branch_or_upstream() {
    let removal = Removal::new().await;
    let main = removal.repo.git(&["symbolic-ref", "--short", "HEAD"]).await;
    let main = main.trim();
    let fresh = removal.create("fresh").await;
    let ahead = removal.create("ahead").await;
    removal.commit_in(&ahead, "ahead.txt").await;
    let merged = removal.create("merged").await;
    removal.commit_in(&merged, "merged.txt").await;
    removal
        .repo
        .git(&["merge", "-q", "--no-ff", "-m", "merge", "merged"])
        .await;
    let squashed = removal.create("squashed").await;
    removal.commit_in(&squashed, "one.txt").await;
    removal.commit_in(&squashed, "two.txt").await;
    removal
        .repo
        .git(&["merge", "-q", "--squash", "squashed"])
        .await;
    removal.repo.git(&["commit", "-qm", "squash"]).await;
    let rebased = removal.create("rebased").await;
    removal.commit_in(&rebased, "rebased.txt").await;
    removal.repo.git(&["cherry-pick", "rebased"]).await;
    removal.repo.write("later.txt", "after the squash\n");
    removal.repo.commit_all("later").await;
    removal
        .repo
        .write(".gitattributes", "driven.txt merge=ours\n");
    removal.repo.write("driven.txt", "base\n");
    removal.repo.commit_all("attributes").await;
    removal
        .repo
        .git(&["config", "merge.ours.driver", "true"])
        .await;
    let driven = removal.create("driven").await;
    std::fs::write(driven.join("driven.txt"), "the branch's change\n").unwrap();
    removal
        .repo
        .git_in(&driven, &["commit", "-qam", "driven"])
        .await;
    removal.repo.write("driven.txt", "the target's change\n");
    removal.repo.commit_all("target").await;
    let upstream = removal.create("upstream").await;
    removal.commit_in(&upstream, "pr.txt").await;
    removal.repo.git(&["push", "-qu", "origin", main]).await;
    removal.repo.git(&["checkout", "-qb", "landing"]).await;
    removal
        .repo
        .git(&["merge", "-q", "--squash", "upstream"])
        .await;
    removal
        .repo
        .git(&["commit", "-qm", "squash on the forge"])
        .await;
    removal
        .repo
        .git(&["push", "-q", "origin", &format!("landing:{main}")])
        .await;
    removal.repo.git(&["checkout", "-q", main]).await;
    removal.repo.git(&["branch", "-qD", "landing"]).await;
    removal.repo.git(&["fetch", "-q", "origin"]).await;

    assert_eq!(removal.listed(&removal.root).await.landed, None);
    for (tree, landed) in [
        (&fresh, true),
        (&ahead, false),
        (&merged, true),
        (&squashed, true),
        (&rebased, true),
        (&driven, false),
        (&upstream, true),
    ] {
        assert_eq!(removal.listed(tree).await.landed, Some(landed), "{tree:?}");
    }
}

#[tokio::test]
async fn a_new_worktree_starts_with_the_ignored_files_worktreeinclude_names() {
    let removal = Removal::new().await;
    removal.repo.write(".gitignore", ".env\nbuild/\n");
    removal.repo.write(".worktreeinclude", ".env\nnotes.txt\n");
    removal.repo.commit_all("ignore").await;
    removal.repo.write(".env", "TOKEN=local\n");
    removal.repo.write("build/out.bin", "built\n");
    removal.repo.write("notes.txt", "untracked\n");

    let tree = removal.create("seeded").await;
    assert_eq!(
        std::fs::read_to_string(tree.join(".env")).unwrap(),
        "TOKEN=local\n"
    );
    assert!(!tree.join("build").exists());
    assert!(!tree.join("notes.txt").exists());
    assert_eq!(removal.listed(&tree).await.dirty, Some(false));
}

#[tokio::test]
async fn an_included_file_is_never_copied_through_a_link_in_the_new_worktree() {
    let removal = Removal::new().await;
    let outside = removal.repo.sandbox.root().join("outside");
    std::fs::create_dir(&outside).unwrap();
    removal.repo.write(".gitignore", "config/secret.env\n");
    removal
        .repo
        .write(".worktreeinclude", "config/secret.env\n");
    removal.repo.write("config/keep.txt", "tracked\n");
    removal.repo.commit_all("config").await;
    let main = removal.repo.git(&["symbolic-ref", "--short", "HEAD"]).await;
    removal.repo.git(&["checkout", "-qb", "linked"]).await;
    removal.repo.git(&["rm", "-rq", "config"]).await;
    std::os::unix::fs::symlink(&outside, removal.root.join("config")).unwrap();
    removal.repo.commit_all("link").await;
    removal.repo.git(&["checkout", "-q", main.trim()]).await;
    removal.repo.write("config/secret.env", "TOKEN=local\n");

    let params = WorktreesCreateParams {
        project_id: removal.project.id.clone(),
        branch: "through-link".to_owned(),
        base: Some("linked".to_owned()),
        ..Default::default()
    };
    let failed = removal
        .service
        .create(params, &CancellationToken::new())
        .await
        .unwrap_err();
    assert!(
        failed.message.contains("isn't a folder"),
        "{}",
        failed.message
    );
    assert!(!outside.join("secret.env").exists());
}

#[tokio::test]
async fn a_change_to_a_path_git_cannot_be_told_exactly_is_never_landed() {
    let removal = Removal::new().await;
    let tree = removal.create("bytes").await;
    let blob = removal
        .repo
        .git_in(&tree, &["hash-object", "-w", "--stdin"])
        .await;
    let blob = blob.trim();
    let mut listing = removal.repo.runner.options();
    let mut entries = removal
        .repo
        .git_in(&tree, &["ls-tree", "HEAD"])
        .await
        .into_bytes();
    entries.extend_from_slice(format!("100644 blob {blob}\t").as_bytes());
    entries.extend_from_slice(b"caf\xe9.txt\n");
    listing.input = Some(entries);
    let made = removal
        .repo
        .runner
        .output(&tree, &["mktree"], listing)
        .await
        .unwrap();
    let made = String::from_utf8(made.stdout).unwrap();
    let commit = removal
        .repo
        .git_in(
            &tree,
            &["commit-tree", made.trim(), "-p", "HEAD", "-m", "bytes"],
        )
        .await;
    removal
        .repo
        .git_in(&tree, &["update-ref", "refs/heads/bytes", commit.trim()])
        .await;

    assert_eq!(removal.listed(&tree).await.landed, None);
}
