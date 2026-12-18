use super::*;

const PROBE: &str = "MINICODE_SESSIONS_PROBE";

fn in_probe() -> bool {
    std::env::var_os(PROBE).is_some()
}

async fn synced_to(subscription: &mut minicode_client::Subscription<SessionTopic>, revision: u64) {
    loop {
        let step = tokio::time::timeout(WAIT, subscription.next())
            .await
            .expect("the subscription went quiet")
            .expect("the subscription closed")
            .unwrap();
        let sync = match step {
            Step::Snapshot { data, .. } | Step::Event { data, .. } => data,
            other => panic!("unexpected step {other:?}"),
        };
        let at = match sync {
            SessionSync::Snapshot { value, .. } | SessionSync::Delta { value, .. } => {
                value.revision
            }
            SessionSync::Unchanged { revision } => revision,
            SessionSync::Unknown => panic!("an unknown sync"),
        };
        assert!(at <= revision, "published {at} before {revision}");
        if at == revision {
            return;
        }
    }
}

const FLUSH: &str = "sessions.flush.between_effects";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_published_revision_is_saved() {
    if !in_probe() {
        return pause::run_alone(
            module_path!(),
            PROBE,
            "every_published_revision_is_saved",
            FLUSH,
        );
    }
    let harness = ScriptedHarness::new(vec![
        submit(),
        ask_approval("1"),
        ScriptStep::Respond,
        delta("after the decision"),
    ]);
    let host = Host::with(harness).await;
    let check = SchemaCheck::default();
    let client = host.client("client-a", &check).await;
    let created = client
        .command::<SessionsCreate>(
            CommandId("create".to_owned()),
            create_params(&host.fixture, None),
        )
        .await
        .unwrap();
    let id = created.session_id;
    let before = host.fixture.find(&id).await.unwrap();
    let mut bound = before.clone();
    bound.revision = 2;
    bound.session.provider_session_id = Some("conversation".to_owned());
    host.publish(&bound, Some(&before), fields()).await;

    let mut subscription = client
        .subscribe::<SessionTopic>(
            SessionTopicParams {
                app: None,
                session_id: id.clone(),
                view: SessionView::Full,
                window: None,
            },
            None,
        )
        .await
        .unwrap();
    synced_to(&mut subscription, 2).await;
    let sent = client
        .command::<SessionsSend>(
            CommandId("send".to_owned()),
            minicode_protocol::sessions::SessionSendParams {
                session_id: id.clone(),
                text: "Work".to_owned(),
                attachments: Vec::new(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(sent.revision, 3);

    for (saved, what) in [
        (4, "dispatch stamp"),
        (5, "acceptance stamp"),
        (6, "approval"),
    ] {
        reached(FLUSH).await;
        let held = revision(&host.fixture, &id).await;
        release_each(FLUSH).await;
        assert_eq!(held, saved, "the {what} was published before it was saved");
    }
    synced_to(&mut subscription, 6).await;
    let asked = host.fixture.find(&id).await.unwrap();
    let decided = client
        .command::<SessionsApprove>(
            CommandId("allow".to_owned()),
            SessionApproveParams {
                app: None,
                session_id: id.clone(),
                run_id: asked.run_id.unwrap(),
                request_id: RequestId("1".to_owned()),
                decision: ApprovalDecision::Allow,
            },
        )
        .await
        .unwrap();
    assert_eq!(decided.revision, 7);

    reached(FLUSH).await;
    let held = revision(&host.fixture, &id).await;
    release_each(FLUSH).await;
    assert_eq!(held, 8, "the output was published before it was saved");
    synced_to(&mut subscription, 8).await;
    let value = host.fixture.find(&id).await.unwrap();
    assert_eq!(said(&value), "after the decision");
    check.assert_clean();
}

const RESERVE: &str = "fence.reserve.after_count";
const ADMIT: &str = "sessions.admit.before_commit";
const BUILD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reserve_and_send_interleave_one_wins() {
    if !in_probe() {
        return pause::run_alone(
            module_path!(),
            PROBE,
            "reserve_and_send_interleave_one_wins",
            &format!("{RESERVE},{ADMIT}"),
        );
    }
    let engine = Engine::start(ScriptedHarness::new(vec![submit()])).await;
    let id = "s1";
    let value = engine.fixture.session(id, Vec::new());
    engine
        .fixture
        .save(
            &value,
            None,
            fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;

    let reserving = tokio::spawn({
        let fence = engine.fence.clone();
        async move { fence.reserve(BUILD).await }
    });
    reached(RESERVE).await;
    let sending = tokio::spawn({
        let core = engine.core().clone();
        let params = json!({ "sessionId": id, "text": "First" });
        async move {
            core.command(SessionsSend::NAME, params, super::super::ctx("first"))
                .await
        }
    });
    release(RESERVE);
    assert_eq!(reserving.await.unwrap().unwrap(), ReserveOutcome::Reserved);
    let sent = tokio::select! {
        sent = sending => sent.unwrap(),
        () = reached(ADMIT) => {
            release(ADMIT);
            panic!("a turn reached its commit while the update was reserved");
        }
    };
    assert_eq!(
        conflict_reason(sent),
        (ErrorCode::Busy, Some("update_reserved".to_owned()))
    );
    assert_eq!(
        engine.fixture.find(id).await.unwrap().status,
        SessionStatus::Idle
    );
    engine.fence.release().await.unwrap();

    let sending = tokio::spawn({
        let core = engine.core().clone();
        let params = json!({ "sessionId": id, "text": "Second" });
        async move {
            core.command(SessionsSend::NAME, params, super::super::ctx("second"))
                .await
        }
    });
    reached(ADMIT).await;
    let reserving = tokio::spawn({
        let fence = engine.fence.clone();
        async move { fence.reserve(BUILD).await }
    });
    release(ADMIT);
    sending.await.unwrap().unwrap();
    assert!(matches!(
        reserving.await.unwrap().unwrap(),
        ReserveOutcome::Declined { .. }
    ));
    assert_eq!(
        engine.fixture.find(id).await.unwrap().status,
        SessionStatus::Running
    );
    engine.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_saved_idle_holds_no_work() {
    if !in_probe() {
        return pause::run_alone(module_path!(), PROBE, "a_saved_idle_holds_no_work", FLUSH);
    }
    let engine = Engine::start(ScriptedHarness::new(vec![submit(), completed()])).await;
    let id = engine.create("create").await;
    engine.send(&id, "send", "Go").await.unwrap();
    let mut refused = 0;
    loop {
        reached(FLUSH).await;
        let status = engine.fixture.find(&id).await.unwrap().status;
        let outcome = engine.fence.reserve(BUILD).await.unwrap();
        if status == SessionStatus::Running {
            release_each(FLUSH).await;
            assert!(
                matches!(outcome, ReserveOutcome::Declined { .. }),
                "an update was reserved under a running turn: {outcome:?}"
            );
            refused += 1;
            continue;
        }
        engine.fence.release().await.unwrap();
        release_each(FLUSH).await;
        assert_eq!(status, SessionStatus::Idle);
        assert_eq!(
            outcome,
            ReserveOutcome::Reserved,
            "the saved idle still held work"
        );
        break;
    }
    assert!(refused > 0, "no flush held the running turn");
    engine.stop().await;
}

#[tokio::test]
async fn a_create_is_refused_while_an_update_is_reserved() {
    let engine = Engine::start(ScriptedHarness::new(Vec::new())).await;
    assert_eq!(
        engine.fence.reserve(BUILD).await.unwrap(),
        ReserveOutcome::Reserved
    );
    let params = json!({ "projectId": engine.fixture.project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised" });
    assert_eq!(
        conflict_reason(
            engine
                .command(SessionsCreate::NAME, "create", params.clone())
                .await
        ),
        (ErrorCode::Busy, Some("update_reserved".to_owned()))
    );
    assert!(
        engine
            .fixture
            .rows("SELECT id FROM sessions")
            .await
            .is_empty()
    );

    engine.fence.release().await.unwrap();
    engine
        .command(SessionsCreate::NAME, "create", params)
        .await
        .unwrap();
    engine.stop().await;
}
