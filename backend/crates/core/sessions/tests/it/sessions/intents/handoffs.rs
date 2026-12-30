use super::*;

#[tokio::test]
async fn a_retry_after_a_switch_handoff_sends_one_envelope() {
    let claude = scripted(HarnessId::new("claude"), vec![submit(), completed()]);
    let codex = scripted(HarnessId::new("codex"), Vec::new())
        .then(vec![ScriptStep::Submit(Admission::rejected_by(
            HarnessError::ConversationLost {
                message: "the conversation is gone".to_owned(),
            },
        ))])
        .then(vec![
            ScriptStep::LoseResume(FreshReason::ConversationMissing),
            submit(),
            completed(),
        ]);
    let (engine, _) = boot(vec![claude, codex.clone()]).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "the first turn", idle).await;
    let switch = json!({ "harness": "codex", "model": "codex:test", "runtimeMode": "supervised" });
    run::<SessionsConfigure>(&engine, "switch", &id, switch)
        .await
        .unwrap();
    engine.send(&id, "second", "Second").await.unwrap();
    let done = engine
        .until(&id, "the retried turn", |value| {
            idle(value)
                && users(value)
                    .get(1)
                    .and_then(|user| user.turn.as_ref())
                    .is_some_and(|turn| turn.state == TurnState::Settled)
        })
        .await;
    let calls = codex.calls();
    assert_eq!(opens(&calls).len(), 2);
    let sent = submits(&calls);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].text, sent[1].text);
    let retried = &sent[1].text;
    assert_eq!(retried.matches("kind=\"handoff\"").count(), 1, "{retried}");
    assert!(retried.contains("[user]\nFirst"), "{retried}");
    assert!(retried.ends_with("</minicode>\n\nSecond"), "{retried}");
    assert_eq!(
        users(&done)[1]
            .handoff
            .as_ref()
            .map(|handoff| handoff.reason),
        Some(HandoffReason::Switch)
    );
    assert_eq!(done.session.handoff, None);
    engine.stop().await;
}

#[tokio::test]
async fn a_harness_switch_waits_for_the_turn_and_hands_over_once() {
    let claude = scripted(
        HarnessId::new("claude"),
        vec![
            submit(),
            emit(HarnessEvent::Context {
                used: Some(10),
                window: Some(200),
            }),
            completed(),
            submit(),
            ask_approval("hold"),
            ScriptStep::Respond,
            completed(),
        ],
    );
    let codex = scripted(
        HarnessId::new("codex"),
        vec![submit(), completed(), submit(), completed()],
    );
    let (engine, _) = boot(vec![claude.clone(), codex.clone()]).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "the first turn", idle).await;
    let conversation = engine
        .fixture
        .find(&id)
        .await
        .unwrap()
        .session
        .provider_session_id;
    engine.send(&id, "second", "Second").await.unwrap();
    engine
        .until(&id, "the second turn's approval", awaits_approval)
        .await;

    let switch = json!({ "harness": "codex", "model": "codex:test", "runtimeMode": "supervised" });
    run::<SessionsConfigure>(&engine, "switch", &id, switch)
        .await
        .unwrap();
    engine
        .command(
            "sessions.queue",
            "queued",
            json!({ "sessionId": id, "text": "Queued" }),
        )
        .await
        .unwrap();
    engine
        .command(
            "sessions.steer",
            "steered",
            json!({ "sessionId": id, "text": "Steered" }),
        )
        .await
        .unwrap();
    let switched = engine.fixture.find(&id).await.unwrap();
    assert_eq!(switched.status, SessionStatus::Running);
    assert_eq!(switched.session.harness, HarnessId::new("codex"));
    assert_eq!(switched.session.provider_session_id, None);
    let handoff = switched.session.handoff.clone().expect("a pending handoff");
    assert_eq!(handoff.from, HarnessId::new("claude"));
    assert_eq!(handoff.conversation, conversation);
    let waiting: Vec<&str> = switched
        .session
        .queued_messages
        .iter()
        .map(|message| message.id.as_str())
        .collect();
    assert_eq!(waiting, ["steered", "queued"]);
    assert_eq!(
        switched.session.context.as_ref().and_then(|c| c.window),
        None
    );

    let before = claude.calls().len();
    approve(&engine, &id, "hold").await;
    let done = engine
        .until(&id, "both waiting messages, on the new harness", |value| {
            idle(value) && users(value).len() == 4
        })
        .await;
    let old = claude.calls();
    assert!(
        old[before..]
            .iter()
            .all(|call| matches!(call, Call::Respond { .. } | Call::Park { .. })),
        "the switch touched the old harness's turn: {:#?}",
        &old[before..]
    );
    let new = codex.calls();
    let sent = submits(&new);
    assert_eq!(sent.len(), 2);
    assert!(
        sent[0]
            .text
            .starts_with("<minicode kind=\"handoff\" from=\"claude\""),
        "{}",
        sent[0].text
    );
    assert!(sent[0].text.contains("[user]\nFirst"), "{}", sent[0].text);
    assert!(sent[0].text.contains("[user]\nSecond"), "{}", sent[0].text);
    assert!(
        sent[0].text.ends_with("</minicode>\n\nSteered"),
        "{}",
        sent[0].text
    );
    assert_eq!(sent[1].text, "Queued");
    assert_eq!(opens(&new).len(), 1);
    assert_eq!(opens(&new)[0].resume, None);
    let turns = users(&done);
    assert_eq!(turns[2].text, "Steered");
    let carried = turns[2]
        .handoff
        .as_ref()
        .expect("the record of the handoff");
    assert_eq!(carried.from, HarnessId::new("claude"));
    assert_eq!((carried.messages, carried.omitted), (4, 0));
    assert_eq!(turns[3].handoff, None);
    assert_eq!(done.session.handoff, None);

    engine.stop().await;
}
