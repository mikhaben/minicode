use super::*;

#[tokio::test]
async fn configure_reaches_the_next_turn_and_only_a_launch_change_reopens() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![
            submit(),
            completed(),
            submit(),
            completed(),
            submit(),
            ask_approval("hold"),
            ScriptStep::Respond,
            completed(),
            submit(),
            completed(),
        ])
        .then(vec![submit(), completed()]);
    let mut descriptor = harness.descriptor().clone();
    descriptor.models = minicode_integrations::claude::harness().descriptor().models;
    let harness = harness.with_descriptor(descriptor);
    let (engine, account) = boot(vec![harness]).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "the first turn", idle).await;

    let opus = json!({ "model": "claude:opus", "modelSettings": { "effort": "high" },
        "runtimeMode": "full-access" });
    let receipt = run::<SessionsConfigure>(&engine, "opus", &id, opus.clone())
        .await
        .unwrap();
    assert_eq!(
        run::<SessionsConfigure>(&engine, "opus", &id, opus)
            .await
            .unwrap(),
        receipt
    );
    engine.send(&id, "second", "Second").await.unwrap();
    engine
        .until(&id, "the second turn", |value| {
            idle(value) && users(value).len() == 2
        })
        .await;

    engine.send(&id, "third", "Third").await.unwrap();
    engine
        .until(&id, "the third turn's approval", awaits_approval)
        .await;
    let before = engine.harness.calls().len();
    let sonnet = json!({ "model": "claude:sonnet-5", "runtimeMode": "supervised" });
    run::<SessionsConfigure>(&engine, "mid-turn", &id, sonnet)
        .await
        .unwrap();
    let running = engine.fixture.find(&id).await.unwrap();
    assert_eq!(running.status, SessionStatus::Running);
    approve(&engine, &id, "hold").await;
    engine
        .until(&id, "the third turn", |value| {
            idle(value) && users(value).len() == 3
        })
        .await;
    let calls = engine.harness.calls();
    assert!(
        calls[before..]
            .iter()
            .all(|call| matches!(call, Call::Respond { .. })),
        "a mid-turn configure touched the turn: {:#?}",
        &calls[before..]
    );

    engine.send(&id, "fourth", "Fourth").await.unwrap();
    engine
        .until(&id, "the fourth turn", |value| {
            idle(value) && users(value).len() == 4
        })
        .await;
    *account.lock().unwrap() = Some("work".to_owned());
    engine.send(&id, "fifth", "Fifth").await.unwrap();
    engine
        .until(&id, "the fifth turn", |value| {
            idle(value) && users(value).len() == 5
        })
        .await;

    let calls = engine.harness.calls();
    let inputs = submits(&calls);
    let configs: Vec<(Option<&str>, RuntimeMode)> = inputs
        .iter()
        .map(|input| (input.config.model.as_deref(), input.config.runtime_mode))
        .collect();
    assert_eq!(
        configs,
        [
            (Some("claude-sonnet-5"), RuntimeMode::Supervised),
            (Some("opus"), RuntimeMode::FullAccess),
            (Some("opus"), RuntimeMode::FullAccess),
            (Some("claude-sonnet-5"), RuntimeMode::Supervised),
            (Some("claude-sonnet-5"), RuntimeMode::Supervised),
        ]
    );
    assert_eq!(
        inputs[1]
            .config
            .model_settings
            .get("effort")
            .map(String::as_str),
        Some("high")
    );
    let opened = opens(&calls);
    assert_eq!(opened.len(), 2, "only the account change reopens");
    assert_eq!(opened[0].resume, None);
    assert_eq!(opened[1].resume, Some(ResumeRef("scripted-0".to_owned())));
    assert_eq!(
        opened[1]
            .account
            .as_ref()
            .map(|account| account.place_id.as_str()),
        Some("work")
    );
    let park = calls
        .iter()
        .position(|call| matches!(call, Call::Park { session: 0 }))
        .expect("the first process parked");
    let reopen = calls
        .iter()
        .rposition(|call| matches!(call, Call::Open(_)))
        .unwrap();
    assert!(park < reopen, "{calls:#?}");
    engine.stop().await;
}

#[tokio::test]
async fn compaction_runs_once_as_a_turn_and_keeps_its_marker() {
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Control(Ok(ControlOutcome::Compaction(Admission::Accepted))),
        emit(HarnessEvent::Status {
            text: "Compacted context".to_owned(),
        }),
        completed(),
        ScriptStep::Control(Ok(ControlOutcome::Compaction(Admission::rejected(
            "Claude Code did not confirm context compaction",
        )))),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    run::<SessionsDraft>(&engine, "draft", &id, json!({ "text": "Later" }))
        .await
        .unwrap();
    let receipt = run::<SessionsCompact>(&engine, "compact", &id, json!({}))
        .await
        .unwrap();
    assert_eq!(
        run::<SessionsCompact>(&engine, "compact", &id, json!({}))
            .await
            .unwrap(),
        receipt
    );
    let compacted = engine
        .until(&id, "the compaction settles", |value| {
            idle(value) && value.revision > receipt.revision
        })
        .await;
    assert_eq!(texts(&compacted), ["/compact", "Compacted context"]);
    assert!(users(&compacted).iter().all(|user| !user.draft));
    assert_eq!(
        users(&compacted)[0].compaction,
        Some(Compaction {
            origin: CompactionOrigin::User
        })
    );

    run::<SessionsCompact>(&engine, "again", &id, json!({}))
        .await
        .unwrap();
    let refused = engine
        .until(&id, "the refused compaction", |value| {
            idle(value) && users(value).len() == 2
        })
        .await;
    assert_eq!(
        texts(&refused).last().map(String::as_str),
        Some("Claude Code did not confirm context compaction")
    );
    let calls = engine.harness.calls();
    let compactions = controls(&calls)
        .into_iter()
        .filter(|op| matches!(op, SessionControl::Compact { .. }))
        .count();
    assert_eq!((compactions, submits(&calls).len()), (2, 0));
    engine.stop().await;
}

#[tokio::test]
async fn a_sent_compact_text_is_no_compaction() {
    let engine = Engine::start(ScriptedHarness::new(vec![submit(), completed()])).await;
    let id = engine.create("create").await;
    engine.send(&id, "literal", "/compact").await.unwrap();
    let sent = engine
        .until(&id, "the sent text settles", |value| {
            idle(value) && !users(value).is_empty()
        })
        .await;
    let sent = users(&sent);
    assert_eq!(
        (sent[0].id.as_str(), sent[0].text.as_str()),
        ("literal", "/compact")
    );
    assert_eq!(sent[0].compaction, None);
    assert_eq!(submits(&engine.harness.calls()).len(), 1);
    engine.stop().await;
}

#[tokio::test]
async fn a_turn_refused_as_signed_out_offers_sign_in() {
    let refused = Admission::rejected_by(HarnessError::NotAuthenticated {
        hint: "Run `claude /login`.".to_owned(),
    });
    let engine = Engine::start(ScriptedHarness::new(vec![ScriptStep::Submit(refused)])).await;
    let id = engine.create("create").await;
    engine.send(&id, "send", "Hello").await.unwrap();
    let settled = engine
        .until(&id, "the refused turn settles", |value| {
            idle(value)
                && value
                    .session
                    .blocks
                    .iter()
                    .any(|block| matches!(&**block, Block::System(_)))
        })
        .await;
    let notice = settled
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::System(system) => Some(system.clone()),
            _ => None,
        })
        .unwrap();
    assert!(notice.auth_required, "{notice:?}");
    engine.stop().await;
}
