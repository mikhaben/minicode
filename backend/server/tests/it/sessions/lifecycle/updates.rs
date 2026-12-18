use super::*;

fn issue(number: u64) -> LinkedWorkItem {
    LinkedWorkItem {
        kind: WorkItemKind::Issue,
        repo: "example/repo".to_owned(),
        number,
        url: format!("https://github.com/example/repo/issues/{number}"),
    }
}

#[tokio::test]
async fn the_owner_can_choose_fallback_models_for_one_session() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("client-a", &check).await;
    let params = json!({
        "projectId": host.fixture.project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised"
    });
    let create = |id: &str| {
        client.command::<minicode_protocol::sessions::SessionsCreate>(
            CommandId(id.to_owned()),
            serde_json::from_value(params.clone()).unwrap(),
        )
    };
    let id = create("captain").await.unwrap().session_id;
    let other = create("other").await.unwrap().session_id;
    let backup = json!([{"harness": "claude", "model": "claude:haiku-5-5"}]);
    let set = |key: &str, fallback: serde_json::Value| {
        client.command::<SessionsUpdate>(
            CommandId(key.to_owned()),
            update(&host, &id, json!({"fallbackModels": fallback})),
        )
    };
    set("custom", backup.clone()).await.unwrap();
    let captain = host.fixture.find(&id).await.unwrap().session;
    assert_eq!(
        serde_json::to_value(captain.fallback_models).unwrap(),
        backup
    );
    assert!(!captain.fallback_disabled);
    let other = host.fixture.find(&other).await.unwrap().session;
    assert!(other.fallback_models.is_empty());
    assert!(!other.fallback_disabled);
    assert_eq!(captain.model, other.model);

    set("off", json!([])).await.unwrap();
    let captain = host.fixture.find(&id).await.unwrap().session;
    assert!(captain.fallback_models.is_empty());
    assert!(captain.fallback_disabled);
    set("inherit", serde_json::Value::Null).await.unwrap();
    let captain = host.fixture.find(&id).await.unwrap().session;
    assert!(captain.fallback_models.is_empty());
    assert!(!captain.fallback_disabled);
    let too_many = refused(set("over-limit", json!(vec![backup[0].clone(); 6])).await);
    assert_eq!(too_many.code, ErrorCode::LimitExceeded);
    assert!(too_many.message.ends_with("fallback_models=5, asked for 6"));
}

#[tokio::test]
async fn updates_change_the_metadata_and_keep_the_times() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("client-a", &check).await;
    let receipt = client
        .command::<minicode_protocol::sessions::SessionsCreate>(
            CommandId("create".to_owned()),
            serde_json::from_value(json!({ "projectId": host.fixture.project.id,
                "harness": "claude", "model": "claude:sonnet-5", "runtimeMode": "supervised" }))
            .unwrap(),
        )
        .await
        .unwrap();
    let id = receipt.session_id.clone();
    let before = host.fixture.find(&id).await.unwrap();
    let mut events = host.events();

    let params = update(
        &host,
        &id,
        json!({ "title": "  Codex · Renamed ", "archived": true,
            "linkedWorkItem": issue(42) }),
    );
    let updated = client
        .command::<SessionsUpdate>(CommandId("update-1".to_owned()), params.clone())
        .await
        .unwrap()
        .session;
    assert_eq!(updated.title, "Codex · Renamed");
    assert!(updated.archived);
    assert_eq!(updated.linked_work_item, Some(issue(42)));
    assert_eq!(updated.revision, before.revision + 1);
    assert_eq!(
        (updated.created_at, updated.updated_at),
        (before.created_at, before.updated_at)
    );
    loop {
        if let SessionEvent::ListChanged { .. } = events.recv().await.unwrap() {
            break;
        }
    }
    let listed = host.fixture.store.clone();
    let summaries = minicode_sessions::store::SessionStore::read(&listed, {
        let project = host.fixture.project.id.clone();
        move |conn| {
            minicode_sessions::store::SessionStore::summaries(
                conn,
                AppId::MINICODE,
                &project,
                false,
            )
        }
    })
    .await
    .unwrap();
    assert_eq!(summaries, std::slice::from_ref(&updated));
    let sync = minicode_sessions::store::SessionStore::read(&listed, {
        let id = id.clone();
        let base = before.revision;
        move |conn| {
            minicode_sessions::store::SessionStore::sync(conn, &id, Some(base), SessionView::Full)
        }
    })
    .await
    .unwrap();
    assert!(matches!(sync, SessionSync::Delta { .. }), "{sync:?}");

    let replayed = client
        .command::<SessionsUpdate>(CommandId("update-1".to_owned()), params)
        .await
        .unwrap();
    assert_eq!(replayed.session, updated);
    let changed = update(&host, &id, json!({ "archived": false }));
    let conflict = refused(
        client
            .command::<SessionsUpdate>(CommandId("update-1".to_owned()), changed)
            .await,
    );
    assert_eq!(
        (conflict.code, conflict.reason.as_deref()),
        (ErrorCode::Conflict, Some("command_signature_mismatch"))
    );

    let cleared = client
        .command::<SessionsUpdate>(
            CommandId("update-2".to_owned()),
            update(&host, &id, json!({ "linkedWorkItem": null })),
        )
        .await
        .unwrap()
        .session;
    assert_eq!(cleared.linked_work_item, None);
    assert_eq!(cleared.title, "Codex · Renamed");
    assert_eq!(cleared.revision, updated.revision + 1);

    let wrong_link = LinkedWorkItem {
        number: 2,
        ..issue(1)
    };
    let cases = [
        (json!({}), ErrorCode::BadRequest, Some("empty_update")),
        (
            json!({ "title": " \t" }),
            ErrorCode::BadRequest,
            Some("blank_title"),
        ),
        (
            json!({ "title": "x".repeat(201) }),
            ErrorCode::LimitExceeded,
            None,
        ),
        (
            json!({ "linkedWorkItem": wrong_link }),
            ErrorCode::BadRequest,
            Some("work_item_mismatch"),
        ),
    ];
    for (n, (patch, code, reason)) in cases.into_iter().enumerate() {
        let error = refused(
            client
                .command::<SessionsUpdate>(
                    CommandId(format!("bad-{n}")),
                    update(&host, &id, patch.clone()),
                )
                .await,
        );
        assert_eq!(
            (error.code, error.reason.as_deref()),
            (code, reason),
            "{patch}"
        );
    }
    let mut foreign = update(&host, &id, json!({ "archived": true }));
    foreign.project_id = "another-project".to_owned();
    let error = refused(
        client
            .command::<SessionsUpdate>(CommandId("foreign".to_owned()), foreign)
            .await,
    );
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::BadRequest, Some("session_in_other_project"))
    );
    let error = refused(
        client
            .command::<SessionsUpdate>(
                CommandId("unknown".to_owned()),
                update(&host, "no-such-session", json!({ "archived": true })),
            )
            .await,
    );
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::NotFound, Some("session_not_found"))
    );
    let after = host.fixture.find(&id).await.unwrap();
    assert_eq!(after.revision, cleared.revision, "a refused update saved");
    check.assert_clean();
}

#[tokio::test]
async fn a_draft_shows_on_the_summary_until_it_is_sent() {
    let engine = Engine::start(ScriptedHarness::new(vec![submit(), completed()])).await;
    let id = engine.create("create").await;
    let draft = json!({ "sessionId": id, "text": "Plan this" });
    engine
        .command(SessionsDraft::NAME, "draft-1", draft)
        .await
        .unwrap();
    let summary = |engine: &Engine| {
        let store = engine.fixture.store.clone();
        let id = SessionId(id.clone());
        async move {
            read_summary(&store, AppId::MINICODE, &id)
                .await
                .unwrap()
                .unwrap()
        }
    };
    assert!(summary(&engine).await.draft);
    let send = json!({ "sessionId": id, "text": "Plan this", "draftBlockId": "draft-1" });
    engine
        .command(SessionsSend::NAME, "send-1", send)
        .await
        .unwrap();
    assert!(!summary(&engine).await.draft);
    engine.until(&id, "the turn settles", idle).await;
    engine.stop().await;
}
