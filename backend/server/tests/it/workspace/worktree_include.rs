use super::removal::Removal;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::worktrees::WorktreesCreateParams;
use tokio_util::sync::CancellationToken;

const LISTING_FILES: usize = 20_500;

fn ignored_tree_past_the_listing_cap(removal: &Removal) {
    let mut folder = removal.repo.root.join("cache");
    for level in ['a', 'b', 'c'] {
        folder.push(level.to_string().repeat(240));
    }
    std::fs::create_dir_all(&folder).unwrap();
    for index in 0..LISTING_FILES {
        std::fs::File::create(folder.join(format!("{index:0>120}"))).unwrap();
    }
}

#[tokio::test]
async fn worktreeinclude_lists_only_what_it_names_and_a_listing_past_its_cap_creates_nothing() {
    let removal = Removal::new().await;
    removal.repo.write(".gitignore", ".env\ncache/\n");
    removal.repo.write(".worktreeinclude", ".env\n");
    removal.repo.commit_all("ignore").await;
    removal.repo.write(".env", "TOKEN=local\n");
    ignored_tree_past_the_listing_cap(&removal);

    let tree = removal.create("seeded").await;
    assert_eq!(
        std::fs::read_to_string(tree.join(".env")).unwrap(),
        "TOKEN=local\n"
    );
    assert!(!tree.join("cache").exists());

    removal.repo.write(".worktreeinclude", "cache/\n");
    let failed = removal
        .service
        .create(
            WorktreesCreateParams {
                project_id: removal.project.id.clone(),
                branch: "past-the-cap".to_owned(),
                base: None,
                existing: None,
                cwd: None,
                app: None,
            },
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert_eq!(failed.code, ErrorCode::LimitExceeded, "{}", failed.message);
    assert!(
        failed.message.contains(".worktreeinclude")
            && failed
                .message
                .contains("git_output_bytes=16777216, asked for "),
        "{}",
        failed.message
    );
    let branches = removal
        .repo
        .git(&["branch", "--list", "past-the-cap"])
        .await;
    assert!(branches.trim().is_empty(), "the branch was created");
    let listed = removal.repo.git(&["worktree", "list", "--porcelain"]).await;
    assert!(
        !listed.contains("past-the-cap"),
        "the worktree was created: {listed}"
    );
}
