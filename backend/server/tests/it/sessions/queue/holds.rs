use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn evicted_teardown_keeps_replacement_hold() {
    use crate::transport::{Raw, req};
    const BEFORE: &str = "transport.replaced.before_teardown";
    const AFTER: &str = "transport.replaced.after_teardown";
    let flow = Flow::with_env(
        &["sessions/queue_hold.jsonl"],
        &[(
            "MINICODE_TEST_PAUSE",
            "transport.replaced.before_teardown,transport.replaced.after_teardown",
        )],
    );
    let admin = flow.daemon.connect().await;
    queue_follow_ups_over(&admin).await;
    let project = flow.open_project(&admin).await;
    let session = create(&admin, "takeover-create", &project).await;
    let mut follower = Follower::new(&admin, &session).await;
    send(&admin, "takeover-send", &session, "List the files")
        .await
        .unwrap();
    follower.until("approval", awaits_approval).await;
    command::<SessionsQueue>(
        &admin,
        "takeover-queued",
        json!({"sessionId":session,"text":"Later"}),
    )
    .await
    .unwrap();
    let over = || async {
        Raw::over(Box::new(
            tokio::net::UnixStream::connect(flow.daemon.endpoint().socket)
                .await
                .unwrap(),
        ))
        .await
    };
    let mut old = over().await;
    old.hello("takeover-holder").await;
    let mut new = over().await;
    new.hello("takeover-holder").await;
    let pause = flow.daemon.sandbox().root().join("pause");
    crate::support::daemon::wait_for_file(&pause.join(format!("{BEFORE}.reached")));
    let hold = json!({"sessionId":session,"queueId":"takeover-queued"});
    new.send(&req(
        1,
        "sessions.queue.hold",
        hold.clone(),
        Some("takeover-hold"),
    ))
    .await;
    new.res(1).await.0.unwrap();
    std::fs::write(pause.join(format!("{BEFORE}.release")), b"").unwrap();
    crate::support::daemon::wait_for_file(&pause.join(format!("{AFTER}.reached")));
    assert_eq!(old.bye().await.0, minicode_protocol::ByeReason::Replaced);
    let refused = command::<SessionsQueueRelease>(&admin, "takeover-outsider-release", hold).await;
    assert_eq!(code_of(refused), ErrorCode::Forbidden);
    new.send(&req(2, "backend.ping", json!({}), None)).await;
    assert_eq!(new.res(2).await.0.unwrap(), json!({}));
    std::fs::write(pause.join(format!("{AFTER}.release")), b"").unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_keeps_the_head_until_its_client_disconnects() {
    let flow = Flow::start(&["sessions/queue_hold.jsonl"]);
    let holder = flow.daemon.connect().await;
    let other = flow.daemon.connect().await;
    queue_follow_ups_over(&holder).await;
    let project = flow.open_project(&holder).await;
    let session = create(&holder, "create-1", &project).await;
    let mut follower = Follower::new(&other, &session).await;
    send(&holder, "send-1", &session, "List the files")
        .await
        .unwrap();
    let waiting = follower
        .until("the permission request", awaits_approval)
        .await
        .clone();
    let later = json!({ "sessionId": session, "text": "Then read the README" });
    command::<SessionsQueue>(&holder, "queued", later)
        .await
        .unwrap();
    let hold = json!({ "sessionId": session, "queueId": "queued" });
    let receipt = command::<SessionsQueueHold>(&holder, "hold", hold.clone())
        .await
        .unwrap();
    assert_eq!(
        command::<SessionsQueueHold>(&holder, "hold", hold.clone())
            .await
            .unwrap(),
        receipt
    );
    let theirs = command::<SessionsQueueRelease>(&other, "other-release", hold.clone()).await;
    assert_eq!(code_of(theirs), ErrorCode::Forbidden);
    let edit =
        json!({ "sessionId": session, "queueId": "queued", "text": "Mine", "attachments": [] });
    let theirs = command::<SessionsQueueUpdate>(&other, "other-edit", edit).await;
    assert_eq!(code_of(theirs), ErrorCode::Forbidden);

    let approval = json!({ "sessionId": session, "runId": waiting.run_id.clone().unwrap(),
        "requestId": pending_approval(&waiting).unwrap(), "decision": "allow" });
    command::<SessionsApprove>(&holder, "approve-1", approval)
        .await
        .unwrap();
    follower
        .until("the first turn", |value| {
            idle(value) && texts(value, "assistant").contains(&"Two entries.".to_owned())
        })
        .await;
    assert_eq!(
        command::<SessionsQueueHold>(&holder, "hold", hold)
            .await
            .unwrap(),
        receipt
    );
    let held = Follower::new(&other, &session).await.value;
    assert!(idle(&held));
    assert_eq!(queued(&held), ["Then read the README"]);
    assert_eq!(
        held.session.editing_queued_message_id.as_deref(),
        Some("queued")
    );
    assert_eq!(user_texts(&flow.fake.log()), ["List the files"]);

    drop(holder);
    let done = follower
        .until("the queued turn", |value| {
            idle(value)
                && texts(value, "assistant").contains(&"It describes the project.".to_owned())
        })
        .await;
    assert!(queued(done).is_empty());
    assert_eq!(done.session.editing_queued_message_id, None);
    assert_eq!(
        user_texts(&flow.fake.log()),
        ["List the files", "Then read the README"]
    );
}
