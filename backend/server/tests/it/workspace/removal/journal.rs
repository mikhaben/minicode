use super::*;

#[tokio::test]
async fn a_restart_settles_an_interrupted_removal_by_whether_git_removed_it() {
    for removed in [false, true] {
        let removal = Removal::new().await;
        let tree = removal.create("feature").await;
        let original = removal.save(&tree, "direct", false, None).await;
        let identity = removal.service.mark_for_removal(&tree).await.unwrap();
        let journal = removal
            .engine
            .core()
            .detach_for_removal(&tree, &removal.root, None, Some(identity), None)
            .await
            .unwrap();
        assert_eq!(journal.len(), 1);
        if removed {
            removal
                .repo
                .git(&["worktree", "remove", "--force", text(&tree).as_str()])
                .await;
        }
        let Removal { engine, repo, .. } = removal;
        let fixture = engine.stop().await;
        let engine = Engine::boot(
            fixture,
            ScriptedHarness::new(Vec::new()),
            minicode_kernel::Clock::system(),
        )
        .await;
        let value = engine.fixture.find("direct").await.unwrap();
        if removed {
            assert!(value.session.worktree_removed, "{removed}");
            assert_eq!(
                value.session.worktree_cwd.as_deref(),
                Some(text(&tree).as_str())
            );
        } else {
            assert_eq!(place(&value), place(&original), "{removed}");
        }
        drop(repo);
        let rows = engine
            .fixture
            .rows("SELECT path FROM worktree_removals")
            .await;
        assert!(rows.is_empty(), "{removed}: {rows:?}");
    }
}

#[tokio::test]
async fn restart_returns_a_staged_checkout_and_its_sessions_without_overwriting_a_new_folder() {
    for occupied in [false, true] {
        let removal = Removal::new().await;
        let tree = removal.create("feature").await;
        let original = removal.save(&tree, "direct", false, None).await;
        let identity = removal.service.mark_for_removal(&tree).await.unwrap();
        let staged = identity.staged_checkout(&tree).unwrap();
        removal
            .engine
            .core()
            .detach_for_removal(&tree, &removal.root, None, Some(identity), None)
            .await
            .unwrap();
        std::fs::create_dir(staged.parent().unwrap()).unwrap();
        std::fs::rename(&tree, &staged).unwrap();
        if occupied {
            std::fs::create_dir(&tree).unwrap();
            std::fs::write(tree.join("new"), "keep the new folder").unwrap();
        }
        let Removal {
            engine, repo, root, ..
        } = removal;
        let fixture = engine.stop().await;
        let engine = Engine::boot(fixture, ScriptedHarness::new(Vec::new()), Clock::system()).await;
        let value = engine.fixture.find("direct").await.unwrap();
        if occupied {
            assert_detached(&value, &root, &tree);
            assert_eq!(
                std::fs::read_to_string(tree.join("new")).unwrap(),
                "keep the new folder"
            );
            assert_eq!(
                std::fs::read_to_string(staged.join("file")).unwrap(),
                "initial\n"
            );
        } else {
            assert_eq!(place(&value), place(&original));
            assert_eq!(
                repo.git_in(&tree, &["branch", "--show-current"])
                    .await
                    .trim(),
                "feature"
            );
            assert_eq!(
                std::fs::read_to_string(tree.join("file")).unwrap(),
                "initial\n"
            );
            assert!(!staged.exists());
        }
        assert!(
            engine
                .fixture
                .rows("SELECT path FROM worktree_removals")
                .await
                .is_empty()
        );
    }
}

#[tokio::test]
async fn settling_a_journal_never_overwrites_a_session_moved_since() {
    let removal = Removal::new().await;
    let tree = removal.create("feature").await;
    removal.save(&tree, "direct", false, None).await;
    let identity = removal.service.mark_for_removal(&tree).await.unwrap();
    let journal = removal
        .engine
        .core()
        .detach_for_removal(&tree, &removal.root, None, Some(identity), None)
        .await
        .unwrap();
    let moved = removal.engine.fixture.find("direct").await.unwrap();
    let mut back = moved.clone();
    back.revision += 1;
    back.session.worktree_removed = false;
    back.session.title = "Newer".to_owned();
    removal
        .engine
        .fixture
        .save(&back, Some(&moved), fields(), SaveEvent::Changed)
        .await;
    removal
        .engine
        .core()
        .finish_removal(&tree, journal)
        .await
        .unwrap();
    let value = removal.engine.fixture.find("direct").await.unwrap();
    assert_eq!(value.session.cwd, text(&removal.root));
    assert_eq!(value.session.title, "Newer");
    assert!(!value.session.worktree_removed);
    assert_eq!(removal.journals().await, 0);
}

#[tokio::test]
async fn a_journal_failure_stops_before_git_and_a_cleanup_failure_still_removes() {
    let removal = Removal::new().await;
    let tree = removal.create("feature").await;
    removal.save(&tree, "direct", false, None).await;
    removal
        .engine
        .fixture
        .sql(
            "CREATE TRIGGER fail_journal BEFORE INSERT ON worktree_removals \
             BEGIN SELECT RAISE(ABORT, 'journal unavailable'); END",
        )
        .await;
    let refused = removal.remove(&tree, true, true).await;
    assert_eq!(reason(&refused), Some(RemovalReason::GitRefused));
    assert!(
        refused
            .detail
            .as_deref()
            .unwrap()
            .contains("journal unavailable"),
        "{refused:?}"
    );
    assert!(tree.exists());
    let kept = removal.engine.fixture.find("direct").await.unwrap();
    assert!(!kept.session.worktree_removed);

    removal
        .engine
        .fixture
        .sql(
            "DROP TRIGGER fail_journal; CREATE TRIGGER fail_cleanup BEFORE DELETE ON \
             worktree_removals BEGIN SELECT RAISE(ABORT, 'cleanup unavailable'); END",
        )
        .await;
    let removed = removal.remove(&tree, true, true).await;
    assert!(removed.removed, "{removed:?}");
    assert_eq!(removal.journals().await, 1);
    removal
        .engine
        .fixture
        .sql("DROP TRIGGER fail_cleanup")
        .await;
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
    assert!(
        engine
            .fixture
            .find("direct")
            .await
            .unwrap()
            .session
            .worktree_removed
    );
    assert!(
        engine
            .fixture
            .rows("SELECT path FROM worktree_removals")
            .await
            .is_empty()
    );
}

async fn recreated_after_a_stale_journal(removal: &Removal) -> PathBuf {
    let tree = removal.create("feature").await;
    removal.save(&tree, "direct", false, None).await;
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
    assert_eq!(removal.journals().await, 1);
    removal
        .engine
        .fixture
        .sql("DROP TRIGGER fail_cleanup")
        .await;
    assert_eq!(removal.reopen("feature").await, tree);
    assert!(tree.join(".git").exists());
    tree
}

#[tokio::test]
async fn a_worktree_recreated_at_a_removed_path_is_removed_again_without_its_old_sessions() {
    let removal = Removal::new().await;
    let tree = recreated_after_a_stale_journal(&removal).await;
    let removed = removal.remove(&tree, true, true).await;
    assert!(removed.removed, "{removed:?}");
    assert_eq!(removed.session_ids, Some(Vec::new()));
    assert!(!tree.exists());
    let value = removal.engine.fixture.find("direct").await.unwrap();
    assert_detached(&value, &removal.root, &tree);
    assert_eq!(removal.journals().await, 0);
}

#[tokio::test]
async fn a_restart_never_restores_old_sessions_into_a_worktree_recreated_at_their_path() {
    let removal = Removal::new().await;
    let tree = recreated_after_a_stale_journal(&removal).await;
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
    assert!(tree.join(".git").exists());
    assert!(
        engine
            .fixture
            .rows("SELECT path FROM worktree_removals")
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn git_deletes_a_file_in_the_worktree_admin_dir_with_the_worktree() {
    let removal = Removal::new().await;
    let tree = removal.create("feature").await;
    let admin = removal
        .repo
        .git_in(&tree, &["rev-parse", "--absolute-git-dir"])
        .await;
    let admin = PathBuf::from(admin.trim());
    assert!(admin.is_dir() && admin != tree.join(".git"), "{admin:?}");
    let marker = admin.join("minicode-removal");
    std::fs::write(&marker, "token").unwrap();
    let status = removal
        .repo
        .git_in(
            &tree,
            &["status", "--porcelain", "--untracked-files=normal"],
        )
        .await;
    assert_eq!(status, "");
    let removed = removal.remove(&tree, false, false).await;
    assert!(removed.removed, "{removed:?}");
    assert!(!marker.exists() && !admin.exists() && !tree.exists());
}

fn token_file(admin_dir: &str, token: &str) -> PathBuf {
    Path::new(admin_dir).join(format!("minicode-removal-{token}"))
}

async fn corrupt_journal(removal: &Removal, tree: &Path) {
    removal
        .engine
        .fixture
        .sql(&format!(
            "INSERT INTO worktree_removals (path, journal, created_at) VALUES ('{}', 'not json', 1)",
            text(tree)
        ))
        .await;
}

#[tokio::test]
async fn a_corrupt_journal_holds_the_removal_and_stays() {
    let removal = Removal::new().await;
    let tree = removal.create("feature").await;
    let original = removal.save(&tree, "direct", false, None).await;
    corrupt_journal(&removal, &tree).await;
    let refused = removal.remove(&tree, true, true).await;
    assert_eq!(reason(&refused), Some(RemovalReason::GitRefused));
    assert!(
        refused.detail.as_deref().unwrap().contains(&text(&tree)),
        "{refused:?}"
    );
    assert!(tree.exists());
    assert_eq!(removal.journals().await, 1);
    let value = removal.engine.fixture.find("direct").await.unwrap();
    assert_eq!(place(&value), place(&original));
}

#[tokio::test]
async fn a_start_refuses_a_corrupt_journal_naming_its_worktree() {
    let removal = Removal::new().await;
    let tree = removal.create("feature").await;
    corrupt_journal(&removal, &tree).await;
    let Removal {
        engine,
        repo: _repo,
        ..
    } = removal;
    let fixture = engine.stop().await;
    let booted = AssertUnwindSafe(Engine::boot(
        fixture,
        ScriptedHarness::new(Vec::new()),
        minicode_kernel::Clock::system(),
    ))
    .catch_unwind()
    .await;
    let Err(failed) = booted else {
        panic!("the start settled a corrupt journal");
    };
    let message = failed.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(
        message.contains(&text(&tree)) && message.contains("cannot decode"),
        "{message}"
    );
}

#[tokio::test]
async fn a_journal_whose_token_is_a_link_holds_the_removal_and_stays() {
    let removal = Removal::new().await;
    let tree = removal.create("feature").await;
    removal.save(&tree, "direct", false, None).await;
    let identity = removal.service.mark_for_removal(&tree).await.unwrap();
    let marker = token_file(&identity.admin_dir, &identity.token);
    removal
        .engine
        .core()
        .detach_for_removal(&tree, &removal.root, None, Some(identity), None)
        .await
        .unwrap();
    let kept = removal.repo.sandbox.root().join("token");
    std::fs::copy(&marker, &kept).unwrap();
    std::fs::remove_file(&marker).unwrap();
    std::os::unix::fs::symlink(&kept, &marker).unwrap();
    let moved = removal.engine.fixture.find("direct").await.unwrap();

    let refused = removal.remove(&tree, true, true).await;
    assert_eq!(reason(&refused), Some(RemovalReason::GitRefused));
    assert!(
        refused.detail.as_deref().unwrap().contains(&text(&tree)),
        "{refused:?}"
    );
    assert!(tree.exists());
    assert_eq!(removal.journals().await, 1);
    assert_eq!(removal.engine.fixture.find("direct").await.unwrap(), moved);
}

#[tokio::test]
async fn a_restart_keeps_sessions_out_of_a_work_tree_deleted_without_its_admin_dir() {
    let removal = Removal::new().await;
    let tree = removal.create("feature").await;
    removal.save(&tree, "direct", false, None).await;
    let identity = removal.service.mark_for_removal(&tree).await.unwrap();
    let marker = token_file(&identity.admin_dir, &identity.token);
    removal
        .engine
        .core()
        .detach_for_removal(&tree, &removal.root, None, Some(identity), None)
        .await
        .unwrap();
    std::fs::remove_dir_all(&tree).unwrap();
    assert!(marker.exists());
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

#[tokio::test(flavor = "multi_thread")]
async fn kill9_between_detach_and_git_restores_on_restart() {
    let repo = Repository::new().await;
    repo.write("file", "initial\n");
    repo.commit_all("initial").await;
    let pause = vec![("MINICODE_TEST_PAUSE".to_owned(), AFTER_JOURNAL.to_owned())];
    let (mut daemon, client, project, tree) = daemon_with_worktree(&repo, pause).await;
    let create = json!({ "projectId": project, "harness": "claude", "model": "claude:sonnet-5",
        "runtimeMode": "supervised", "worktreeCwd": tree });
    let session = crate::flow::command::<SessionsCreate>(&client, "create", create)
        .await
        .unwrap()
        .session_id;
    let params = WorktreesRemoveParams {
        project_id: project,
        path: tree.clone(),
        force: Some(true),
        keep_sessions: Some(true),
        ..Default::default()
    };
    let removing = tokio::spawn({
        let params = params.clone();
        async move { client.call::<WorktreesRemove>(params).await }
    });
    let paused = daemon.sandbox().root().join("pause");
    wait_for_file(&paused.join(format!("{AFTER_JOURNAL}.reached")));
    daemon.kill9();
    let _ = removing.await;
    std::fs::write(paused.join(format!("{AFTER_JOURNAL}.release")), b"").unwrap();
    daemon.restart();

    let client = daemon.connect().await;
    let mut follower = Follower::new(&client, &session).await;
    let value = follower
        .until("the session is back in its worktree", |value| {
            !value.session.worktree_removed
        })
        .await;
    assert_eq!(value.session.cwd, tree);
    assert!(Path::new(&tree).exists());
    let removed = client.call::<WorktreesRemove>(params).await.unwrap();
    assert!(removed.removed, "{removed:?}");
    assert_eq!(removed.session_ids, Some(vec![session]));
}
