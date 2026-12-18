use super::*;

#[tokio::test]
async fn a_dirty_worktree_needs_force_and_its_branch_stays() {
    let removal = Removal::new().await;
    let tree = removal.create("feature").await;
    let head = removal
        .repo
        .git_in(&tree, &["rev-parse", "HEAD"])
        .await
        .trim()
        .to_owned();
    std::fs::write(tree.join("dirty"), "untracked").unwrap();
    assert_eq!(
        removal.check(&tree, false).await,
        (false, Some(RemovalReason::Dirty))
    );
    assert_eq!(
        reason(&removal.remove(&tree, false, false).await),
        Some(RemovalReason::Dirty)
    );
    assert!(tree.join("dirty").exists());

    let removed = removal.remove(&tree, true, false).await;
    assert!(removed.removed, "{removed:?}");
    assert!(!tree.exists());
    let branch = removal.repo.git(&["rev-parse", "refs/heads/feature"]).await;
    assert_eq!(branch.trim(), head);
    assert_eq!(removal.journals().await, 0);
}

#[tokio::test]
async fn a_worktree_deleted_outside_the_app_detaches_its_session() {
    let harness = ScriptedHarness::new(Vec::new()).with_open_error(HarnessError::Spawn {
        message: "No such file or directory (os error 2)".into(),
    });
    let removal = Removal::with(harness).await;
    let tree = removal.create("feature").await;
    removal.save(&tree, "s1", false, None).await;
    let plain = removal.root.join("plain");
    removal.save(&plain, "s2", false, None).await;
    std::fs::remove_dir_all(&tree).unwrap();

    let sent = removal.engine.send("s1", "send-1", "Hi").await.unwrap();
    let moved = removal
        .engine
        .until("s1", "the session leaves the gone worktree", |value| {
            value.session.worktree_removed && !value.session.busy
        })
        .await;
    assert_eq!(
        (
            moved.session.cwd.as_str(),
            moved.session.worktree_cwd.as_deref()
        ),
        (text(&removal.root).as_str(), Some(text(&tree).as_str()))
    );
    let notice = format!(
        "The worktree {} no longer exists. Pick where this chat continues.",
        tree.display()
    );
    assert!(
        moved.session.blocks.iter().any(|block| matches!(
            &**block,
            Block::System(system) if system.text == notice
        )),
        "{:#?}",
        moved.session.blocks
    );
    assert_eq!(
        removal.engine.send("s1", "send-1", "Hi").await.unwrap(),
        sent
    );
    assert_eq!(removal.journals().await, 0);

    removal.engine.send("s2", "send-2", "Hi").await.unwrap();
    let failed = removal
        .engine
        .until("s2", "the turn fails", |value| {
            !value.session.busy && value.session.blocks.len() > 2
        })
        .await;
    assert!(!failed.session.worktree_removed);
    assert_eq!(failed.session.cwd, text(&plain));
}

#[tokio::test]
async fn a_worktree_holding_another_working_copy_is_never_removed() {
    let removal = Removal::new().await;
    let outer = removal.create("outer").await;
    let inner = outer.join("inner");
    removal
        .repo
        .git(&["worktree", "add", "-q", "-b", "inner", &text(&inner)])
        .await;
    let refused = removal.remove(&outer, true, false).await;
    assert_eq!(
        serde_json::to_value(reason(&refused)).unwrap(),
        json!("contains_worktree")
    );
    assert!(inner.join("file").is_file());
    assert!(outer.is_dir());
}

#[tokio::test]
async fn sessions_that_use_the_worktree_refuse_the_removal() {
    let removal = Removal::new().await;
    let tree = removal.create("feature").await;
    removal
        .save(&removal.root, "shared", false, Some(&tree))
        .await;
    removal
        .save(&removal.root, "archived", true, Some(&tree))
        .await;
    removal.save(&tree, "direct", false, None).await;
    removal.save(&removal.root, "main", false, None).await;
    let beside = PathBuf::from(format!("{}-other", text(&tree)));
    std::fs::create_dir(&beside).unwrap();
    removal.save(&beside, "beside", false, None).await;

    let mut ids = removal
        .engine
        .core()
        .session_ids_in_path(&tree, None)
        .await
        .unwrap();
    ids.sort();
    assert_eq!(ids, ["archived", "direct", "shared"]);
    let refused = removal.remove(&tree, true, false).await;
    assert_eq!(reason(&refused), Some(RemovalReason::Sessions));
    assert!(tree.exists());
    assert_eq!(removal.check(&tree, false).await, (true, None));
}

#[tokio::test]
async fn kept_sessions_move_to_the_main_checkout_with_their_conversations() {
    let removal = Removal::new().await;
    let tree = removal.create("feature").await;
    let originals = [
        removal
            .save(&removal.root, "shared", false, Some(&tree))
            .await,
        removal
            .save(&removal.root, "archived", true, Some(&tree))
            .await,
        removal.save(&tree, "direct", false, None).await,
    ];
    let removed = removal.remove(&tree, false, true).await;
    assert!(removed.removed, "{removed:?}");
    let mut moved = removed.session_ids.clone().unwrap();
    moved.sort();
    assert_eq!(moved, ["archived", "direct", "shared"]);
    assert_eq!(
        removed.project_cwd.as_deref(),
        Some(text(&removal.root).as_str())
    );
    for original in originals {
        let value = removal
            .engine
            .fixture
            .find(&original.session.id)
            .await
            .unwrap();
        assert_eq!(
            (value.archived, value.created_at, value.updated_at),
            (original.archived, 10, 20)
        );
        let session = &value.session;
        assert_eq!(session.cwd, text(&removal.root));
        assert_eq!(session.worktree_cwd.as_deref(), Some(text(&tree).as_str()));
        assert!(session.worktree_removed);
        assert_eq!(session.blocks, original.session.blocks);
        assert_eq!(session.title, "Keep title");
        assert_eq!(
            (
                &session.provider_session_id,
                &session.context,
                &session.branch
            ),
            (&None, &None, &None)
        );
    }
    assert_eq!(removal.journals().await, 0);
    assert!(!tree.exists());
}

#[tokio::test]
async fn a_missing_worktree_is_removed_with_force_and_its_sessions_never_come_back() {
    let removal = Removal::new().await;
    let tree = removal.create("feature").await;
    removal.save(&tree, "direct", false, None).await;
    std::fs::remove_dir_all(&tree).unwrap();
    let listed = removal
        .service
        .list(&removal.project.id, &CancellationToken::new())
        .await
        .unwrap();
    assert!(
        listed
            .worktrees
            .iter()
            .any(|worktree| worktree.path == text(&tree) && worktree.missing),
        "{listed:?}"
    );

    removal
        .engine
        .fixture
        .sql(
            "CREATE TRIGGER fail_cleanup BEFORE DELETE ON worktree_removals \
             BEGIN SELECT RAISE(ABORT, 'cleanup unavailable'); END",
        )
        .await;
    let removed = removal.remove(&tree, true, true).await;
    assert!(removed.removed, "{removed:?}");
    assert_eq!(removed.session_ids, Some(vec!["direct".to_owned()]));
    let value = removal.engine.fixture.find("direct").await.unwrap();
    assert_detached(&value, &removal.root, &tree);
    assert_eq!(removal.journals().await, 1);
    removal
        .engine
        .fixture
        .sql("DROP TRIGGER fail_cleanup")
        .await;

    assert_eq!(removal.reopen("feature").await, tree);
    let Removal {
        engine,
        repo: _repo,
        root,
        ..
    } = removal;
    let fixture = engine.stop().await;
    let engine = Engine::boot(
        fixture,
        ScriptedHarness::new(Vec::new()),
        minicode_kernel::Clock::system(),
    )
    .await;
    let value = engine.fixture.find("direct").await.unwrap();
    assert_detached(&value, &root, &tree);
    assert!(
        engine
            .fixture
            .rows("SELECT path FROM worktree_removals")
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn a_second_daemons_removal_leaves_the_first_daemons_journal_recoverable() {
    let removal = Removal::new().await;
    let tree = removal.create("feature").await;
    let original = removal.save(&tree, "direct", false, None).await;
    let first = removal.service.mark_for_removal(&tree).await.unwrap();
    removal
        .engine
        .core()
        .detach_for_removal(&tree, &removal.root, None, Some(first), None)
        .await
        .unwrap();

    let other = Engine::start(ScriptedHarness::new(Vec::new())).await;
    let service = other.worktree_service(
        removal.repo.runner.clone(),
        None,
        Arc::new(Terminals::default()),
    );
    let second = service.mark_for_removal(&tree).await.unwrap();
    other
        .core()
        .detach_for_removal(&tree, &removal.root, None, Some(second), None)
        .await
        .unwrap();
    let fixture = other.stop().await;
    let other = Engine::boot(
        fixture,
        ScriptedHarness::new(Vec::new()),
        minicode_kernel::Clock::system(),
    )
    .await;
    assert!(
        other
            .fixture
            .rows("SELECT path FROM worktree_removals")
            .await
            .is_empty()
    );

    let Removal {
        engine,
        repo: _repo,
        ..
    } = removal;
    let fixture = engine.stop().await;
    let engine = Engine::boot(
        fixture,
        ScriptedHarness::new(Vec::new()),
        minicode_kernel::Clock::system(),
    )
    .await;
    let value = engine.fixture.find("direct").await.unwrap();
    assert_eq!(place(&value), place(&original));
    assert!(
        engine
            .fixture
            .rows("SELECT path FROM worktree_removals")
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn a_worktree_whose_folder_cannot_be_read_is_not_removed_as_missing() {
    let removal = Removal::new().await;
    let tree = removal.create("feature").await;
    let original = removal.save(&tree, "direct", false, None).await;
    std::fs::remove_dir_all(&tree).unwrap();
    std::os::unix::fs::symlink(&tree, &tree).unwrap();

    let refused = removal.remove(&tree, true, true).await;
    assert!(reason(&refused).is_some(), "{refused:?}");
    assert!(
        refused.detail.as_deref().unwrap().contains(&text(&tree)),
        "{refused:?}"
    );
    assert_eq!(removal.journals().await, 0);
    let value = removal.engine.fixture.find("direct").await.unwrap();
    assert_eq!(place(&value), place(&original));
    let listed = removal.repo.git(&["worktree", "list", "--porcelain"]).await;
    assert!(
        listed.contains(&format!("worktree {}\n", text(&tree))),
        "{listed}"
    );
}

#[tokio::test]
async fn targets_that_are_not_removable_are_refused_with_their_reasons() {
    let removal = Removal::new().await;
    let main = removal.remove(&removal.root, false, false).await;
    assert_eq!(
        (main.reason, main.detail.as_deref()),
        (
            Some(RemovalReason::MainCheckout),
            Some("The main working copy cannot be removed.")
        )
    );
    let other = removal.repo.sandbox.root().join("plain");
    std::fs::create_dir(&other).unwrap();
    assert_eq!(
        reason(&removal.remove(&other, false, false).await),
        Some(RemovalReason::NotWorktree)
    );
    let tree = removal.create("feature").await;
    let shown = text(&tree);
    removal
        .repo
        .git(&["worktree", "lock", shown.as_str()])
        .await;
    assert_eq!(
        reason(&removal.remove(&tree, false, false).await),
        Some(RemovalReason::Locked)
    );
    removal
        .repo
        .git(&["worktree", "unlock", shown.as_str()])
        .await;
    let spawning = removal
        .service
        .path_lifecycle()
        .reserve_spawn(&tree)
        .unwrap();
    let busy = removal.remove(&tree, false, false).await;
    assert_eq!(reason(&busy), Some(RemovalReason::Busy));
    assert!(
        busy.detail
            .as_deref()
            .unwrap()
            .contains("starting a process"),
        "{busy:?}"
    );
    drop(spawning);
    removal
        .repo
        .git_in(&tree, &["checkout", "-q", "--detach"])
        .await;
    assert_eq!(
        reason(&removal.remove(&tree, false, false).await),
        Some(RemovalReason::Detached)
    );
    assert!(removal.service.path_lifecycle().removals().is_empty());
}
