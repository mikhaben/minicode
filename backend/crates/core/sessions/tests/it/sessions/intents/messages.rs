use super::*;

#[tokio::test]
async fn keeps_a_timed_question_open_without_answering_it() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        emit(HarnessEvent::QuestionAsked {
            request_id: RequestId("7".to_owned()),
            title: None,
            questions: vec![UserQuestion {
                id: "choice".to_owned(),
                header: None,
                prompt: "Choose?".to_owned(),
                multi_select: false,
                allow_custom: false,
                options: Vec::new(),
            }],
            call_id: None,
            auto_resolve_at: Some(4_102_444_800_000),
        }),
        ScriptStep::Control(Ok(ControlOutcome::QuestionKeptOpen {
            notice: Some("The question stays open.".to_owned()),
        })),
        ScriptStep::Interrupt,
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        }),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "initial", "Work").await.unwrap();
    let asked = engine
        .until(&id, "the question", |value| {
            value.session.pending_question.is_some()
        })
        .await;
    let run_id = asked.run_id.clone().unwrap();
    run::<SessionsKeepQuestionOpen>(
        &engine,
        "keep",
        &id,
        json!({ "runId": run_id, "requestId": "7" }),
    )
    .await
    .unwrap();
    let kept = engine
        .until(&id, "the harness's line", |value| {
            texts(value).contains(&"The question stays open.".to_owned())
        })
        .await;
    assert!(kept.session.pending_question.is_some());
    assert_eq!(
        refused(
            run::<SessionsKeepQuestionOpen>(
                &engine,
                "stale",
                &id,
                json!({ "runId": "old-turn", "requestId": "7" }),
            )
            .await
        ),
        (ErrorCode::Conflict, Some("stale_run".to_owned()))
    );
    let calls = engine.harness.calls();
    assert!(
        controls(&calls).iter().any(|op| matches!(op,
            SessionControl::KeepQuestionOpen { request_id } if request_id.0 == "7")),
        "{calls:#?}"
    );
    assert!(
        !calls
            .iter()
            .any(|call| matches!(call, Call::Respond { .. }))
    );
    run::<SessionsCancel>(&engine, "stop", &id, json!({ "runId": run_id }))
        .await
        .unwrap();
    engine.until(&id, "the stop", idle).await;
    engine.stop().await;
}

#[tokio::test]
async fn drafts_are_kept_until_sent_with_their_files() {
    let harness = ScriptedHarness::new(vec![submit(), completed()]);
    let engine = Engine::start(harness).await;
    let notes = engine.fixture.sandbox.root().join("project/notes.txt");
    std::fs::write(&notes, "hello").unwrap();
    let id = engine.create("create").await;
    run::<SessionsDraft>(&engine, "draft-2", &id, json!({ "text": "Later" }))
        .await
        .unwrap();
    run::<SessionsRemoveDraft>(
        &engine,
        "remove-2",
        &id,
        json!({ "draftBlockId": "draft-2" }),
    )
    .await
    .unwrap();
    let removed = engine.fixture.find(&id).await.unwrap();
    assert!(removed.session.blocks.is_empty());
    assert!(
        engine.harness.calls().is_empty(),
        "a draft started the harness"
    );

    let file = json!({ "path": notes, "name": "notes.txt", "mimeType": "text/plain",
        "kind": "file", "size": 5 });
    run::<SessionsDraft>(
        &engine,
        "draft-1",
        &id,
        json!({ "text": "Plan this", "attachments": [file] }),
    )
    .await
    .unwrap();
    let drafted = engine.fixture.find(&id).await.unwrap();
    assert!(users(&drafted)[0].draft);
    assert_eq!(users(&drafted)[0].attachments.len(), 1);
    run::<SessionsSend>(
        &engine,
        "send-draft",
        &id,
        json!({ "text": "Plan this", "draftBlockId": "draft-1" }),
    )
    .await
    .unwrap();
    let sent = engine
        .until(&id, "the turn", |value| {
            idle(value) && value.run_id.is_some()
        })
        .await;
    let ids: Vec<String> = users(&sent).into_iter().map(|user| user.id).collect();
    assert_eq!(ids, ["send-draft"]);
    let calls = engine.harness.calls();
    let input = submits(&calls)[0];
    assert_eq!(input.attachments.len(), 1);
    assert_eq!(input.attachments[0].path, notes);

    run::<SessionsDraft>(&engine, "draft-3", &id, json!({ "text": "Next" }))
        .await
        .unwrap();
    let anchor = engine
        .fixture
        .rows(&format!(
            "SELECT turn_block_id FROM sessions WHERE id = '{id}'"
        ))
        .await;
    assert_eq!(anchor[0][0].as_deref(), Some("send-draft"));
    engine.stop().await;
}

#[tokio::test]
async fn a_note_card_goes_with_its_message_and_the_created_title_stays() {
    let harness = ScriptedHarness::new(vec![submit(), completed()]);
    let engine = Engine::start(harness).await;
    let created = engine
        .command(
            SessionsCreate::NAME,
            "titled-create",
            json!({ "projectId": engine.fixture.project.id, "harness": "claude",
                "model": "claude:sonnet-5", "runtimeMode": "supervised",
                "presentation": { "title": "Continue" } }),
        )
        .await
        .unwrap();
    let id = created.session_id;
    let session = engine.fixture.find(&id).await.unwrap();
    assert_eq!(session.session.title, "Continue");

    let note = json!({ "id": "note", "slug": "design", "title": "Design",
        "body": "Saved note body" });
    run::<SessionsSend>(
        &engine,
        "note-only",
        &id,
        json!({ "text": "", "presentation": { "noteCard": note } }),
    )
    .await
    .unwrap();
    let sent = engine
        .until(&id, "the turn", |value| {
            idle(value) && value.run_id.is_some()
        })
        .await;
    let user = &users(&sent)[0];
    assert_eq!(user.text, "");
    assert_eq!(
        user.note_card.as_ref().map(|card| card.slug.as_str()),
        Some("design")
    );
    assert_eq!(sent.session.title, "Continue");
    let stored = engine
        .fixture
        .rows(&format!(
            "SELECT body FROM session_blocks WHERE session_id = '{id}' AND block_id = 'note-only'"
        ))
        .await;
    let body = stored[0][0].clone().unwrap();
    assert!(!body.contains("Saved note body"), "{body}");
    let calls = engine.harness.calls();
    assert!(submits(&calls)[0].text.contains("Saved note body"));
    engine.stop().await;
}
