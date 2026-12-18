use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn resized_image_steering_leaves_the_queue_once_and_preserves_the_original_message() {
    let flow = Flow::with_fake(
        crate::support::fake::Fake::new("pi", &["pi/steer-image-receipt.jsonl"]),
        &[],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = command::<minicode_protocol::sessions::SessionsCreate>(
        &client, "create", json!({"projectId":project.id,"harness":"pi","model":"pi:anthropic/claude-sonnet-5","runtimeMode":"full-access"}),
    ).await.unwrap().session_id;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "first", &session, "A").await.unwrap();
    follower
        .until("working", |v| texts(v, "assistant") == ["Working"])
        .await;
    let path = flow.project_dir.join("screenshot.png");
    std::fs::write(&path, b"synthetic image bytes").unwrap();
    command::<SessionsSteer>(&client, "steer", json!({
        "sessionId":session,"text":"Check these images",
        "attachments":[{"path":path,"name":"screenshot.png","mimeType":"image/png","kind":"image","size":21}]
    })).await.unwrap();
    let delivered = follower
        .until("the delivered steer leaves the queue", |v| {
            v.session.queued_messages.is_empty() && texts(v, "user") == ["A", "Check these images"]
        })
        .await;
    assert!(delivered.session.busy);
    assert_eq!(texts(delivered, "user"), ["A", "Check these images"]);
    let requests = stdin(&flow.fake.log());
    let steers: Vec<_> = requests
        .iter()
        .filter(|v| v["streamingBehavior"] == "steer")
        .collect();
    assert_eq!(steers.len(), 1);
    assert_eq!(steers[0]["images"].as_array().unwrap().len(), 1);
    assert!(
        steers[0]["message"]
            .as_str()
            .unwrap()
            .contains("kind=\"delivery\"")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn pi_stop_returns_admitted_steers_to_the_queue_for_resume() {
    let mut flow = Flow::with_fake(
        crate::support::fake::Fake::new(
            "pi",
            &["pi/stop-custody.jsonl", "pi/stop-custody-next.jsonl"],
        ),
        &[],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = command::<minicode_protocol::sessions::SessionsCreate>(&client, "create", json!({"projectId":project.id,"harness":"pi","model":"pi:anthropic/claude-sonnet-5","runtimeMode":"full-access"})).await.unwrap().session_id;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "first", &session, "A").await.unwrap();
    follower
        .until("working", |v| texts(v, "assistant") == ["Working"])
        .await;
    let attachments: Vec<_> = ["a", "b"]
        .into_iter()
        .map(|name| {
            let path = flow.project_dir.join(name);
            std::fs::create_dir(&path).unwrap();
            json!({"path":path,"name":name,"mimeType":"inode/directory","kind":"file","size":0})
        })
        .collect();
    command::<SessionsQueue>(
        &client,
        "ordinary",
        json!({"sessionId":session,"text":"S","attachments":[attachments[1]],"followUp":"queue"}),
    )
    .await
    .unwrap();
    command::<SessionsSteer>(
        &client,
        "steer",
        json!({"sessionId":session,"text":"S","attachments":[attachments[0]]}),
    )
    .await
    .unwrap();
    follower
        .until("native queue admission", |v| {
            texts(v, "assistant").iter().any(|s| s.contains("Receipt"))
        })
        .await;
    command::<SessionsQueueSteer>(
        &client,
        "select",
        json!({"sessionId":session,"queueId":"ordinary"}),
    )
    .await
    .unwrap();
    follower
        .until("second native admission", |v| {
            texts(v, "assistant").iter().any(|s| s.contains("Receipt2"))
        })
        .await;
    command::<SessionsCancel>(&client, "stop", json!({"sessionId":session}))
        .await
        .unwrap();
    let stopped = follower.until("stopped", idle).await;
    assert_eq!(
        queued(stopped),
        ["S", "S"],
        "native admission lost the original envelope"
    );
    assert_eq!(
        texts(stopped, "user"),
        ["A"],
        "admission was fabricated as consumption"
    );
    assert_eq!(stopped.session.queue_status, Some(QueueStatus::Paused));
    assert!(
        stopped.session.uncertain_queue_ids.is_empty(),
        "Pi answered the abort, so neither steer can still arrive"
    );
    assert!(
        !texts(stopped, "system")
            .iter()
            .any(|text| text.contains("uncertain")),
        "{:?}",
        texts(stopped, "system")
    );
    let original = stopped.session.queued_messages.clone();
    assert_eq!(original[0].id, "ordinary");
    assert_eq!(original[1].id, "steer");
    assert_eq!(
        original[0].attachments[0],
        serde_json::from_value(attachments[1].clone()).unwrap()
    );
    assert_eq!(
        original[1].attachments[0],
        serde_json::from_value(attachments[0].clone()).unwrap()
    );
    let conn = rusqlite::Connection::open(flow.daemon.data("db/host.db")).unwrap();
    assert_eq!(
        conn.query_row(
            "SELECT coalesce(json_array_length(body, '$.queuedDeliveries'), 0) FROM sessions WHERE id=?1",
            [&session],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    drop(conn);
    drop(follower);
    drop(client);
    flow.daemon.stop();
    flow.daemon.restart();
    let client = flow.daemon.connect().await;
    let mut follower = Follower::new(&client, &session).await;
    assert_eq!(follower.value.session.queued_messages, original);
    assert_eq!(
        follower.value.session.queue_status,
        Some(QueueStatus::Paused)
    );
    command::<SessionsQueueResume>(&client, "resume", json!({"sessionId":session}))
        .await
        .unwrap();
    let next = follower
        .until("the continue and both returned messages ran", |v| {
            idle(v) && texts(v, "assistant").iter().any(|s| s == "Third clean")
        })
        .await;
    assert!(queued(next).is_empty(), "{:?}", queued(next));
    let users: Vec<_> = next
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) if user.text == "S" => Some(user.attachments.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        users,
        [
            original[0].attachments.clone(),
            original[1].attachments.clone(),
        ],
        "each returned message runs once, in queue order, with its own files"
    );
    assert!(!texts(next, "assistant").iter().any(|s| s.contains("STALE")));
    assert_eq!(
        stdin(&flow.fake.log())
            .iter()
            .filter(|l| l["type"] == "prompt" && l["streamingBehavior"] == "steer")
            .count(),
        2
    );
}
