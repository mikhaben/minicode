use super::*;

fn foreign_after(
    others: &'static [&'static str],
    before: Arc<tokio::sync::Notify>,
    go: Arc<tokio::sync::Notify>,
) -> impl Fn(Vec<String>) -> futures::future::BoxFuture<'static, Result<Vec<String>, BackendError>> + Sync
{
    move |ids: Vec<String>| {
        let (before, go) = (Arc::clone(&before), Arc::clone(&go));
        Box::pin(async move {
            before.notify_one();
            go.notified().await;
            Ok(ids
                .into_iter()
                .filter(|id| others.contains(&id.as_str()))
                .collect())
        })
    }
}

#[tokio::test]
async fn an_agents_removal_never_stops_a_session_that_arrived_after_its_check() {
    let removal = Removal::with(ScriptedHarness::new(vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Completed,
        }),
    ]))
    .await;
    let tree = removal.create("feature").await;
    let other = removal.create("other").await;
    removal.save(&tree, "child", false, None).await;
    let late = session_in(&removal, &other).await;
    removal
        .engine
        .send(&late, "late-turn", "work")
        .await
        .unwrap();
    removal
        .engine
        .calls_until("the late session's turn", |calls| {
            calls.iter().any(|call| matches!(call, Call::Submit { .. }))
        })
        .await;
    removal
        .engine
        .until(&late, "the late session's turn ends", |value| {
            value.status == SessionStatus::Idle && !value.session.busy
        })
        .await;
    let (before, go) = (
        Arc::new(tokio::sync::Notify::new()),
        Arc::new(tokio::sync::Notify::new()),
    );
    let check = foreign_after(&[], Arc::clone(&before), Arc::clone(&go));
    let params = removal.params(&tree, false, false);
    let removing = removal
        .service
        .remove_as_agent(params, EveryApp, &check, &|| Ok(()));
    let arriving = async {
        before.notified().await;
        let moved = format!(
            "UPDATE sessions SET body = json_set(body, '$.session.cwd', '{0}', \
             '$.session.worktreeCwd', '{0}') WHERE id = '{late}'",
            text(&tree)
        );
        removal.engine.fixture.sql(&moved).await;
        go.notify_one();
    };
    let (refused, ()) = tokio::join!(removing, arriving);
    let refused = refused.unwrap();
    assert!(!refused.removed, "{refused:?}");
    assert!(
        !removal
            .engine
            .harness
            .calls()
            .iter()
            .any(|call| matches!(call, Call::Close { .. } | Call::Park { .. })),
        "the late session's process was stopped"
    );
}

fn foreign(
    others: &'static [&'static str],
) -> impl Fn(Vec<String>) -> futures::future::BoxFuture<'static, Result<Vec<String>, BackendError>> + Sync
{
    move |ids: Vec<String>| {
        Box::pin(async move {
            Ok(ids
                .into_iter()
                .filter(|id| others.contains(&id.as_str()))
                .collect())
        })
    }
}

#[tokio::test]
async fn an_agent_removes_a_worktree_its_own_children_used() {
    let removal = Removal::new().await;
    let tree = removal.create("feature").await;
    removal.save(&tree, "child-a", false, None).await;
    removal
        .save(&removal.root, "child-b", false, Some(&tree))
        .await;
    let params = removal.params(&tree, false, false);
    let removed = removal
        .service
        .remove_as_agent(params, EveryApp, &foreign(&[]), &|| Ok(()))
        .await
        .unwrap();
    assert!(removed.removed, "{removed:?}");
    for id in ["child-a", "child-b"] {
        let value = removal.engine.fixture.find(id).await.unwrap();
        assert_eq!(value.session.cwd, text(&removal.root));
        assert!(value.session.worktree_removed);
    }
    assert!(!tree.exists());
}

#[tokio::test]
async fn an_agent_never_moves_a_session_that_isnt_its_child() {
    let removal = Removal::new().await;
    let tree = removal.create("feature").await;
    removal.save(&tree, "child", false, None).await;
    removal.save(&tree, "users", false, None).await;
    let params = removal.params(&tree, false, false);
    let refused = removal
        .service
        .remove_as_agent(params, EveryApp, &foreign(&["users"]), &|| Ok(()))
        .await
        .unwrap();
    assert_eq!(reason(&refused), Some(RemovalReason::Sessions));
    let detail = refused.detail.clone().unwrap_or_default();
    assert!(
        detail.contains("users") && detail.contains("--force true"),
        "{detail}"
    );
    assert_eq!(
        removal
            .engine
            .fixture
            .find("users")
            .await
            .unwrap()
            .session
            .cwd,
        text(&tree)
    );
    assert!(tree.exists());
}

#[tokio::test]
async fn a_session_arriving_during_an_agents_removal_refuses_it() {
    let removal = Removal::new().await;
    let tree = removal.create("feature").await;
    removal.save(&tree, "child", false, None).await;
    let (before, go) = (
        Arc::new(tokio::sync::Notify::new()),
        Arc::new(tokio::sync::Notify::new()),
    );
    let check = foreign_after(&[], Arc::clone(&before), Arc::clone(&go));
    let params = removal.params(&tree, false, false);
    let removing = removal
        .service
        .remove_as_agent(params, EveryApp, &check, &|| Ok(()));
    let arriving = async {
        before.notified().await;
        removal.save(&tree, "late", false, None).await;
        go.notify_one();
    };
    let (refused, ()) = tokio::join!(removing, arriving);
    let refused = refused.unwrap();
    assert!(!refused.removed, "{refused:?}");
    assert_eq!(reason(&refused), Some(RemovalReason::Sessions));
    for id in ["child", "late"] {
        let value = removal.engine.fixture.find(id).await.unwrap();
        assert_eq!(value.session.cwd, text(&tree), "{id} moved");
        assert!(!value.session.worktree_removed);
    }
    assert_eq!(removal.journals().await, 0);
    assert!(tree.exists());
}

#[tokio::test]
async fn a_forced_agent_removal_discards_changes_and_keeps_every_session() {
    let removal = Removal::new().await;
    let tree = removal.create("feature").await;
    removal.save(&tree, "users", false, None).await;
    std::fs::write(tree.join("unsaved.txt"), "local work").unwrap();
    let head = removal.repo.git(&["rev-parse", "feature"]).await;
    let removed = removal
        .service
        .force_remove_as_agent(removal.params(&tree, true, true), EveryApp, &|| Ok(()))
        .await
        .unwrap();
    assert!(removed.removed, "{removed:?}");
    assert_eq!(removed.session_ids, Some(vec!["users".to_owned()]));
    assert!(!tree.exists());
    let kept = removal.engine.fixture.find("users").await.unwrap();
    assert_eq!(kept.session.cwd, text(&removal.root));
    assert!(kept.session.worktree_removed);
    assert_eq!(removal.repo.git(&["rev-parse", "feature"]).await, head);
}

#[tokio::test]
async fn a_forced_agent_removal_stops_when_the_agent_lost_its_permission() {
    let removal = Removal::new().await;
    let tree = removal.create("feature").await;
    removal.save(&tree, "users", false, None).await;
    let refused = removal
        .service
        .force_remove_as_agent(removal.params(&tree, true, true), EveryApp, &|| {
            Err(BackendError::new(ErrorCode::Forbidden, "no longer allowed"))
        })
        .await;
    assert!(refused.is_err(), "{refused:?}");
    assert!(tree.exists());
    let kept = removal.engine.fixture.find("users").await.unwrap();
    assert_eq!(kept.session.cwd, text(&tree));
}
