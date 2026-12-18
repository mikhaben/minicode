use super::*;

#[tokio::test]
async fn queue_update_replaces_clears_and_keeps_attachments_for_delivery() {
    let engine = Engine::start(ScriptedHarness::new(vec![
        submit(),
        ask_approval("hold"),
        ScriptStep::Respond,
        completed(),
        submit(),
        completed(),
        submit(),
        completed(),
    ]))
    .await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "approval", awaits_approval).await;
    let file = |name: &str| {
        let path = engine.fixture.sandbox.root().join(name);
        std::fs::write(&path, b"data").unwrap();
        json!({"path":path,"name":name,"mimeType":"text/plain","kind":"file","size":4})
    };
    let original = file("original.txt");
    let replacement = file("replacement.txt");
    for key in ["replace", "clear"] {
        run::<SessionsQueue>(
            &engine,
            key,
            &id,
            json!({"text":"Queued","followUp":"queue","attachments":[original]}),
        )
        .await
        .unwrap();
    }
    run::<SessionsQueueUpdate>(
        &engine,
        "replace-files",
        &id,
        json!({"queueId":"replace","text":"","attachments":[replacement]}),
    )
    .await
    .unwrap();
    let saved = engine.fixture.find(&id).await.unwrap();
    assert_eq!(
        serde_json::to_value(&saved.session.queued_messages[0].attachments).unwrap(),
        json!([replacement])
    );
    run::<SessionsQueueUpdate>(
        &engine,
        "keep-files",
        &id,
        json!({"queueId":"replace","text":"Edited"}),
    )
    .await
    .unwrap();
    run::<SessionsQueueUpdate>(
        &engine,
        "clear-files",
        &id,
        json!({"queueId":"clear","text":"Text kept","attachments":[]}),
    )
    .await
    .unwrap();
    let saved = engine.fixture.find(&id).await.unwrap();
    assert_eq!(
        serde_json::to_value(&saved.session.queued_messages[0].attachments).unwrap(),
        json!([replacement])
    );
    assert!(saved.session.queued_messages[1].attachments.is_empty());
    approve(&engine, &id, "hold").await;
    engine
        .until(&id, "edited queue delivered", |v| {
            idle(v) && users(v).len() == 3
        })
        .await;
    let calls = engine.harness.calls();
    let sent = submits(&calls);
    assert_eq!(sent[1].text, "Edited");
    assert_eq!(sent[1].attachments.len(), 1);
    assert_eq!(
        sent[1].attachments[0].path,
        PathBuf::from(replacement["path"].as_str().unwrap())
    );
    assert_eq!(sent[2].text, "Text kept");
    assert!(sent[2].attachments.is_empty());
    engine.stop().await;
}

#[tokio::test]
async fn a_file_keeps_the_device_that_sent_it_through_edit_steer_and_restart() {
    let engine = Engine::start(ScriptedHarness::new(vec![
        submit(),
        ask_approval("hold"),
        steer_taken(),
        ScriptStep::Respond,
        completed(),
        submit(),
        completed(),
    ]))
    .await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "approval", awaits_approval).await;
    let file = |name: &str| {
        let path = engine.fixture.sandbox.root().join(name);
        std::fs::write(&path, b"data").unwrap();
        json!({"path":path,"name":name,"mimeType":"text/plain","kind":"file","size":4,
            "origin":{"kind":"web","deviceId":"forged"}})
    };
    let (desk, phone, later) = (file("desk.txt"), file("phone.txt"), file("later.txt"));
    let desktop = |command: &str| from(ClientKind::Desktop, None, command);
    let mobile = |command: &str| from(ClientKind::Mobile, Some("phone-1"), command);
    let core = engine.core();
    core.command(
        SessionsQueue::NAME,
        json!({"sessionId":id,"text":"Look","followUp":"queue","attachments":[desk]}),
        desktop("from-desk"),
    )
    .await
    .unwrap();
    let on_desk = json!({"kind":"desktop"});
    let on_phone = json!({"kind":"mobile","deviceId":"phone-1"});
    let saved = engine.fixture.find(&id).await.unwrap();
    assert_eq!(
        origins(&saved.session.queued_messages[0].attachments),
        std::slice::from_ref(&on_desk)
    );
    core.command(
        SessionsQueueUpdate::NAME,
        json!({"sessionId":id,"queueId":"from-desk","text":"Look at both",
            "attachments":[desk, phone]}),
        mobile("edit-on-phone"),
    )
    .await
    .unwrap();
    core.command(
        SessionsQueue::NAME,
        json!({"sessionId":id,"text":"Later","followUp":"queue","attachments":[later]}),
        mobile("from-phone"),
    )
    .await
    .unwrap();
    let saved = engine.fixture.find(&id).await.unwrap();
    let queued = &saved.session.queued_messages;
    assert_eq!(
        origins(&queued[0].attachments),
        [on_desk.clone(), on_phone.clone()]
    );
    assert_eq!(
        origins(&queued[1].attachments),
        std::slice::from_ref(&on_phone)
    );
    core.command(
        SessionsQueueSteer::NAME,
        json!({"sessionId":id,"queueId":"from-desk"}),
        desktop("steer"),
    )
    .await
    .unwrap();
    engine
        .calls_until("the steer", |calls| steers(calls).len() == 1)
        .await;
    approve(&engine, &id, "hold").await;
    engine
        .until(&id, "the phone's message drained", |v| {
            idle(v) && users(v).len() == 3
        })
        .await;
    let fixture = engine.stop().await;
    let engine = Engine::boot(fixture, ScriptedHarness::new(Vec::new()), Clock::system()).await;
    let reloaded = engine.fixture.find(&id).await.unwrap();
    let sent: Vec<Vec<Value>> = reloaded
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) if !user.draft => Some(origins(&user.attachments)),
            _ => None,
        })
        .collect();
    assert_eq!(
        sent,
        [vec![], vec![on_desk, on_phone.clone()], vec![on_phone]]
    );
    engine.stop().await;
}

fn origins(files: &[Attachment]) -> Vec<Value> {
    files
        .iter()
        .map(|file| serde_json::to_value(&file.origin).unwrap())
        .collect()
}

#[tokio::test]
async fn queue_update_refuses_an_empty_result_without_changing_the_row() {
    let engine = Engine::start(ScriptedHarness::new(vec![submit(), ask_approval("hold")])).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "approval", awaits_approval).await;
    let (_, attachment) = folder(&engine.fixture);
    run::<SessionsQueue>(
        &engine,
        "queued",
        &id,
        json!({"text":"","attachments":[attachment],"followUp":"queue"}),
    )
    .await
    .unwrap();
    let before = engine
        .fixture
        .find(&id)
        .await
        .unwrap()
        .session
        .queued_messages;
    let result = run::<SessionsQueueUpdate>(
        &engine,
        "empty",
        &id,
        json!({"queueId":"queued","text":"  ","attachments":[]}),
    )
    .await;
    assert_eq!(
        refused(result),
        (ErrorCode::BadRequest, Some("empty_message".to_owned()))
    );
    assert_eq!(
        engine
            .fixture
            .find(&id)
            .await
            .unwrap()
            .session
            .queued_messages,
        before
    );
    engine.stop().await;
}

#[tokio::test]
async fn queue_update_validates_attachments_like_send() {
    let engine = Engine::start(ScriptedHarness::new(vec![submit(), ask_approval("hold")])).await;
    let id = engine.create("create").await;
    let send_id = engine.create("create-validation").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "approval", awaits_approval).await;
    run::<SessionsQueue>(
        &engine,
        "queued",
        &id,
        json!({"text":"Queued","followUp":"queue"}),
    )
    .await
    .unwrap();
    let (_, valid) = folder(&engine.fixture);
    let mut both = valid.clone();
    both["blobId"] = json!("blob");
    let mut relative = valid.clone();
    relative["path"] = json!("relative");
    let mut missing = valid.clone();
    missing["path"] = json!(engine.fixture.sandbox.root().join("missing"));
    let mut blob = valid.clone();
    blob.as_object_mut().unwrap().remove("path");
    blob["mimeType"] = json!("text/plain");
    blob["blobId"] = json!("missing-blob");
    for (index, attachments) in [
        json!([both]),
        json!([relative]),
        json!([missing]),
        json!([blob]),
        json!(vec![valid; 21]),
    ]
    .into_iter()
    .enumerate()
    {
        let send = run::<SessionsSend>(
            &engine,
            &format!("bad-send-{index}"),
            &send_id,
            json!({"text":"Edited","attachments":attachments}),
        )
        .await;
        let update = run::<SessionsQueueUpdate>(
            &engine,
            &format!("bad-update-{index}"),
            &id,
            json!({"queueId":"queued","text":"Edited","attachments":attachments}),
        )
        .await;
        assert_eq!(refused(update), refused(send), "case {index}");
        assert_eq!(queued(&engine.fixture.find(&id).await.unwrap()), ["Queued"]);
    }
    engine.stop().await;
}

#[tokio::test]
async fn queue_update_binds_new_uploads_before_delivery() {
    use minicode_runtime::backend::blobs::Blobs;
    use minicode_runtime::blobs::{BlobId, BlobLimit, BlobStore, NewBlob};

    let engine = Engine::start(ScriptedHarness::new(vec![
        submit(),
        ask_approval("hold"),
        ScriptStep::Respond,
        completed(),
        submit(),
        completed(),
    ]))
    .await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "approval", awaits_approval).await;
    run::<SessionsQueue>(
        &engine,
        "queued",
        &id,
        json!({"text":"Queued","followUp":"queue"}),
    )
    .await
    .unwrap();
    let blobs = Blobs::new(
        engine.fixture.store.clone(),
        engine.fixture.sandbox.root(),
        Clock::system(),
    );
    let blob_id = BlobId::new();
    let upload = NewBlob {
        app: Some(AppId::MINICODE),
        id: blob_id.clone(),
        name: "new.txt".to_owned(),
        mime_type: "text/plain".to_owned(),
        size: 4,
        limit: BlobLimit {
            name: "blob_upload_bytes",
            max: 20 * 1024 * 1024,
        },
    };
    blobs.write_chunk(&upload, 0, b"data").await.unwrap();
    let attachment = json!({"blobId":blob_id.to_string(),"name":"new.txt","mimeType":"text/plain","kind":"file","size":4});
    run::<SessionsQueueUpdate>(
        &engine,
        "new-upload",
        &id,
        json!({"queueId":"queued","text":"Edited","attachments":[attachment]}),
    )
    .await
    .unwrap();
    assert_eq!(
        engine
            .fixture
            .rows("SELECT blob_id, owner_kind, owner_id FROM blob_refs")
            .await,
        [[
            Some(blob_id.to_string()),
            Some("session".to_owned()),
            Some(id.clone())
        ]]
    );
    approve(&engine, &id, "hold").await;
    engine
        .until(&id, "upload delivered", |v| idle(v) && users(v).len() == 2)
        .await;
    let calls = engine.harness.calls();
    assert_eq!(submits(&calls)[1].attachments[0].path, blobs.path(&blob_id));
    engine.stop().await;
}

#[tokio::test]
async fn queue_edits_are_saved_and_drain_in_order() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        ask_approval("hold"),
        ScriptStep::Respond,
        completed(),
        submit(),
        completed(),
        submit(),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    queue_follow_ups(&engine).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "the approval", awaits_approval).await;
    let queue = |queue_id: &'static str, text: &'static str| {
        run::<SessionsQueue>(&engine, queue_id, &id, json!({ "text": text }))
    };
    queue("second", "Second").await.unwrap();
    let third = queue("third", "Third").await.unwrap();
    assert_eq!(queue("third", "Third").await.unwrap(), third);
    queue("removed", "Remove me").await.unwrap();
    let edit = json!({ "queueId": "third", "text": "Edited third" });
    run::<SessionsQueueUpdate>(&engine, "edit-third", &id, edit)
        .await
        .unwrap();
    let remove = json!({ "queueId": "removed" });
    run::<SessionsQueueRemove>(&engine, "remove", &id, remove)
        .await
        .unwrap();
    let saved = engine.fixture.find(&id).await.unwrap();
    assert_eq!(queued(&saved), ["Second", "Edited third"]);
    assert_eq!(saved.session.queue_status, Some(QueueStatus::Active));
    assert_eq!(submitted_texts(&engine), ["First"]);

    approve(&engine, &id, "hold").await;
    let done = engine
        .until(&id, "both queued turns", |value| {
            idle(value) && users(value).len() == 3
        })
        .await;
    assert_eq!(
        submitted_texts(&engine),
        ["First", "Second", "Edited third"]
    );
    assert!(queued(&done).is_empty());
    assert_eq!(done.session.queue_status, None);
    assert_eq!(
        user_ids(&done),
        [
            "first".to_owned(),
            drain_id(&id, "second"),
            drain_id(&id, "third")
        ]
    );
    engine.stop().await;
}

#[tokio::test]
async fn an_edit_over_a_message_changed_meanwhile_is_refused_with_the_newer_one() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        ask_approval("hold"),
        ScriptStep::Respond,
        completed(),
        submit(),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    queue_follow_ups(&engine).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "the approval", awaits_approval).await;
    run::<SessionsQueue>(&engine, "second", &id, json!({ "text": "Second" }))
        .await
        .unwrap();
    let theirs = json!({ "queueId": "second", "text": "Second, from the phone" });
    run::<SessionsQueueUpdate>(&engine, "phone", &id, theirs)
        .await
        .unwrap();
    let before = engine
        .fixture
        .find(&id)
        .await
        .unwrap()
        .session
        .queued_messages;

    let stale = json!({ "text": "Second" });
    let mine =
        json!({ "queueId": "second", "text": "Second, from the desk", "expected": stale.clone() });
    let saved = run::<SessionsQueueUpdate>(&engine, "desk", &id, mine).await;
    let removed = run::<SessionsQueueRemove>(
        &engine,
        "desk-remove",
        &id,
        json!({ "queueId": "second", "expected": stale }),
    )
    .await;
    for result in [saved, removed] {
        let error = result.expect_err("refused");
        assert_eq!(
            (error.code, error.reason.as_deref()),
            (ErrorCode::Conflict, Some("queued_message_changed"))
        );
        let current: QueuedMessage =
            serde_json::from_value(*error.current.expect("the newer message")).unwrap();
        assert_eq!(current, before[0]);
    }
    assert_eq!(
        engine
            .fixture
            .find(&id)
            .await
            .unwrap()
            .session
            .queued_messages,
        before
    );

    let kept = json!({
        "queueId": "second",
        "text": "Second, from the desk",
        "expected": { "text": "Second, from the phone" },
    });
    run::<SessionsQueueUpdate>(&engine, "desk-again", &id, kept)
        .await
        .unwrap();
    approve(&engine, &id, "hold").await;
    engine
        .until(&id, "the queued turn", |value| {
            idle(value) && users(value).len() == 2
        })
        .await;
    assert_eq!(submitted_texts(&engine), ["First", "Second, from the desk"]);
    engine.stop().await;
}

#[tokio::test]
async fn an_edit_the_drain_beat_is_told_apart_from_a_gone_session() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        ask_approval("hold"),
        ScriptStep::Respond,
        completed(),
        submit(),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    queue_follow_ups(&engine).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "the approval", awaits_approval).await;
    run::<SessionsQueue>(&engine, "queued", &id, json!({ "text": "Second" }))
        .await
        .unwrap();
    approve(&engine, &id, "hold").await;
    engine
        .until(&id, "the queued turn", |value| {
            idle(value) && users(value).len() == 2
        })
        .await;

    let edit = json!({ "queueId": "queued", "text": "Edited" });
    let late = run::<SessionsQueueUpdate>(&engine, "late", &id, edit.clone()).await;
    assert_eq!(
        refused(late),
        (
            ErrorCode::NotFound,
            Some("queued_message_not_found".to_owned())
        )
    );
    let gone = run::<SessionsQueueUpdate>(&engine, "gone", "no-such-session", edit).await;
    assert_eq!(
        refused(gone),
        (ErrorCode::NotFound, Some("session_not_found".to_owned()))
    );
    engine.stop().await;
}
