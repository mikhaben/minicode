use super::*;

#[tokio::test]
async fn a_queued_folder_keeps_its_path_when_it_drains_and_when_it_is_steered() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        ask_approval("hold"),
        ScriptStep::Respond,
        completed(),
        submit(),
        ask_approval("hold-2"),
        steer_taken(),
        ScriptStep::Respond,
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    queue_follow_ups(&engine).await;
    let (path, attachment) = folder(&engine.fixture);
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "the approval", awaits_approval).await;
    let queued_folder = json!({ "text": "", "attachments": [attachment.clone()] });
    run::<SessionsQueue>(&engine, "queued", &id, queued_folder.clone())
        .await
        .unwrap();
    approve(&engine, &id, "hold").await;
    engine
        .until(&id, "the queued turn's approval", |value| {
            awaits_approval(value) && users(value).len() == 2
        })
        .await;
    let calls = engine.harness.calls();
    let drained = submits(&calls)[1];
    assert_eq!(drained.attachments.len(), 1);
    assert_eq!(drained.attachments[0].path, path);

    run::<SessionsQueue>(&engine, "steered-folder", &id, queued_folder)
        .await
        .unwrap();
    let steer = json!({ "queueId": "steered-folder" });
    run::<SessionsQueueSteer>(&engine, "steer", &id, steer)
        .await
        .unwrap();
    let calls = engine
        .calls_until("the steer", |calls| steers(calls).len() == 1)
        .await;
    assert_eq!(steers(&calls)[0].attachments[0].path, path);
    approve(&engine, &id, "hold-2").await;
    engine
        .until(&id, "the second turn", |value| {
            idle(value) && users(value).len() == 3
        })
        .await;
    engine.stop().await;
}

#[tokio::test]
async fn a_large_local_file_goes_by_its_path_through_the_queue_too() {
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
    let (folder, _) = folder(&engine.fixture);
    let path = folder.join("huge.log");
    let file = std::fs::File::create(&path).unwrap();
    file.set_len(60 * 1024 * 1024).unwrap();
    let attachment = json!({ "path": path, "name": "huge.log", "mimeType": "text/plain",
        "kind": "file", "size": 60 * 1024 * 1024 });
    let id = engine.create("create").await;
    let first = json!({ "text": "Read this", "attachments": [attachment.clone()] });
    run::<SessionsSend>(&engine, "first", &id, first)
        .await
        .unwrap();
    engine.until(&id, "the approval", awaits_approval).await;
    let again = json!({ "text": "Again", "attachments": [attachment.clone()] });
    run::<SessionsQueue>(&engine, "queued", &id, again)
        .await
        .unwrap();
    approve(&engine, &id, "hold").await;
    engine
        .until(&id, "the queued turn", |value| {
            idle(value) && users(value).len() == 2
        })
        .await;
    let calls = engine.harness.calls();
    let inputs = submits(&calls);
    for input in &inputs {
        assert_eq!(input.attachments[0].path, path);
    }
    let mut gone = attachment;
    gone["path"] = json!(folder.join("gone.txt"));
    let missing = json!({ "text": "Gone", "attachments": [gone] });
    assert_eq!(
        refused(run::<SessionsQueue>(&engine, "missing", &id, missing).await).0,
        ErrorCode::NotFound
    );
    engine.stop().await;
}

#[tokio::test]
async fn steering_a_queued_message_whose_file_is_gone_is_refused() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        ask_approval("hold"),
        ScriptStep::Respond,
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    queue_follow_ups(&engine).await;
    let (folder, _) = folder(&engine.fixture);
    let path = folder.join("notes.txt");
    std::fs::write(&path, "notes").unwrap();
    let attachment = json!({ "path": path, "name": "notes.txt", "mimeType": "text/plain",
        "kind": "file", "size": 5 });
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "the approval", awaits_approval).await;
    let message = json!({ "text": "Read this", "attachments": [attachment] });
    run::<SessionsQueue>(&engine, "queued", &id, message)
        .await
        .unwrap();
    std::fs::remove_file(&path).unwrap();

    let steer = json!({ "queueId": "queued" });
    assert_eq!(
        refused(run::<SessionsQueueSteer>(&engine, "steer", &id, steer).await),
        (ErrorCode::NotFound, Some("path_not_found".to_owned()))
    );
    assert_eq!(
        queued(&engine.fixture.find(&id).await.unwrap()),
        ["Read this"]
    );
    assert!(steers(&engine.harness.calls()).is_empty());

    let remove = json!({ "queueId": "queued" });
    run::<SessionsQueueRemove>(&engine, "remove", &id, remove)
        .await
        .unwrap();
    approve(&engine, &id, "hold").await;
    engine.until(&id, "the first turn", idle).await;
    engine.stop().await;
}
