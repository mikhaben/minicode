use super::*;

fn pending_test_question() -> ScriptStep {
    emit(HarnessEvent::QuestionAsked {
        request_id: RequestId("3".to_owned()),
        title: None,
        questions: vec![UserQuestion {
            id: "q1".to_owned(),
            header: None,
            prompt: "Choose".to_owned(),
            multi_select: false,
            allow_custom: false,
            options: vec![
                UserQuestionOption {
                    id: "yes".to_owned(),
                    label: "Yes".to_owned(),
                    description: None,
                },
                UserQuestionOption {
                    id: "other".to_owned(),
                    label: "Other".to_owned(),
                    description: None,
                },
            ],
        }],
        call_id: None,
        auto_resolve_at: None,
    })
}

fn answer_file() -> serde_json::Value {
    let path = std::env::current_exe().unwrap();
    json!({ "path": path, "name": "it", "mimeType": "application/octet-stream",
        "kind": "file", "size": 1 })
}

#[tokio::test]
async fn stores_a_pending_question_and_refuses_a_stale_answer() {
    let question = pending_test_question();
    let harness = ScriptedHarness::new(vec![submit(), question, ScriptStep::Respond]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "send", "Work").await.unwrap();
    let asked = engine
        .until(&id, "the question is stored", |value| {
            value.session.pending_question.is_some()
        })
        .await;
    let reply = SessionAnswerParams {
        app: None,
        session_id: id.clone(),
        run_id: asked.run_id.clone().unwrap(),
        request_id: RequestId("3".to_owned()),
        reply: QuestionReply::Answered {
            answers: [("q1".to_owned(), vec!["yes".to_owned()])].into(),
            custom: Default::default(),
            files: Default::default(),
        },
    };
    let params = serde_json::to_value(&reply).unwrap();
    let other = engine.create("create-other-question-session").await;
    for (index, patch, code) in [
        (
            0,
            json!({"requestId": "another-request"}),
            ErrorCode::Conflict,
        ),
        (1, json!({"sessionId": other}), ErrorCode::Conflict),
        (2, json!({"runId": "stale-run"}), ErrorCode::Conflict),
        (
            3,
            json!({"reply": {"kind": "answered", "answers": {"unknown": ["yes"]}}}),
            ErrorCode::BadRequest,
        ),
        (
            4,
            json!({"reply": {"kind": "answered", "answers": {"q1": ["unknown"]}}}),
            ErrorCode::BadRequest,
        ),
        (
            5,
            json!({"reply": {"kind": "answered", "answers": {}, "custom": {"unknown": "text"}}}),
            ErrorCode::BadRequest,
        ),
        (
            6,
            json!({"reply": {"kind": "answered", "answers": {}, "custom": {"q1": "not allowed"}}}),
            ErrorCode::BadRequest,
        ),
        (
            7,
            json!({"reply": {"kind": "answered", "answers": {}, "custom": {"q1": "a".repeat(10_001)}}}),
            ErrorCode::LimitExceeded,
        ),
        (
            8,
            json!({"reply": {"kind": "answered", "answers": {"q1": ["other"]}, "custom": {"q1": "Rust"}}}),
            ErrorCode::BadRequest,
        ),
        (
            9,
            json!({"reply": {"kind": "answered", "answers": {}, "files": {"q1": [answer_file()]}}}),
            ErrorCode::BadRequest,
        ),
        (
            10,
            json!({"reply": {"kind": "answered", "answers": {}, "files": {"q1": vec![answer_file(); 21]}}}),
            ErrorCode::LimitExceeded,
        ),
    ] {
        let mut invalid = params.clone();
        invalid
            .as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        let error = engine
            .command(
                SessionsAnswer::NAME,
                &format!("invalid-question-{index}"),
                invalid,
            )
            .await
            .unwrap_err();
        assert_eq!(error.code, code, "{error:?}");
        assert_eq!(
            engine
                .fixture
                .find(&id)
                .await
                .unwrap()
                .session
                .pending_question,
            asked.session.pending_question
        );
    }
    engine
        .command(SessionsAnswer::NAME, "answer", params.clone())
        .await
        .unwrap();
    let answered = engine.fixture.find(&id).await.unwrap();
    assert_eq!(answered.session.pending_question, None);
    assert_eq!(
        conflict_reason(engine.command(SessionsAnswer::NAME, "other", params).await),
        (ErrorCode::Conflict, Some("already_resolved".to_owned()))
    );
    let calls = engine
        .calls_until("the harness gets the answer", |calls| {
            !responds(calls).is_empty()
        })
        .await;
    assert_eq!(
        responds(&calls),
        [&InteractionReply::Answer(UserQuestionReply::Answered {
            answers: [("q1".to_owned(), vec!["yes".to_owned()])].into(),
            custom: Default::default(),
        })]
    );
    engine.stop().await;
}

#[tokio::test]
async fn an_uploaded_answer_file_reaches_the_harness_as_its_path_and_stays_with_the_session() {
    use minicode_runtime::blobs::{BlobId, BlobLimit, BlobStore, NewBlob};
    let mut question = pending_test_question();
    let ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::QuestionAsked { questions, .. })) =
        &mut question
    else {
        panic!("a question event");
    };
    questions[0].allow_custom = true;
    let engine = Engine::start(ScriptedHarness::new(vec![
        submit(),
        question,
        ScriptStep::Respond,
    ]))
    .await;
    let blobs = minicode_runtime::backend::blobs::Blobs::new(
        engine.fixture.store.clone(),
        engine.fixture.sandbox.root(),
        minicode_kernel::Clock::system(),
    );
    let blob = BlobId::new();
    let new = NewBlob {
        app: Some(AppId::MINICODE),
        id: blob.clone(),
        name: "shot.png".to_owned(),
        mime_type: "image/png".to_owned(),
        size: 3,
        limit: BlobLimit {
            name: "blob_upload_bytes",
            max: 20 * 1024 * 1024,
        },
    };
    blobs.write_chunk(&new, 0, b"png").await.unwrap();
    let id = engine.create("create").await;
    engine.send(&id, "send", "Work").await.unwrap();
    let asked = engine
        .until(&id, "the question", |value| {
            value.session.pending_question.is_some()
        })
        .await;
    let file = json!({ "blobId": blob.to_string(), "name": "shot.png", "mimeType": "image/png",
        "kind": "image", "size": 3 });
    engine
        .command(
            SessionsAnswer::NAME,
            "answer",
            json!({"sessionId": id, "runId": asked.run_id, "requestId": "3", "reply": {
                "kind": "answered", "answers": {"q1": ["other"]},
                "custom": {"q1": "Like this"}, "files": {"q1": [file]}}}),
        )
        .await
        .unwrap();
    let calls = engine
        .calls_until("the harness gets the answer", |calls| {
            !responds(calls).is_empty()
        })
        .await;
    let path = serde_json::Value::String(blobs.path(&blob).to_string_lossy().into_owned());
    assert_eq!(
        responds(&calls),
        [&InteractionReply::Answer(UserQuestionReply::Answered {
            answers: [("q1".into(), vec!["other".into()])].into(),
            custom: [(
                "q1".into(),
                format!("Like this\n\nAttached file (read from disk): {path}")
            )]
            .into(),
        })]
    );
    let owners = engine
        .fixture
        .rows(&format!(
            "SELECT owner_kind, owner_id FROM blob_refs WHERE blob_id = '{blob}'"
        ))
        .await;
    assert_eq!(owners.len(), 1);
    assert_eq!(owners[0][1].as_deref(), Some(id.as_str()));
    engine.stop().await;
}

#[tokio::test]
async fn repeated_question_choices_are_refused_without_resolving_the_question() {
    let mut question = pending_test_question();
    let ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::QuestionAsked { questions, .. })) =
        &mut question
    else {
        panic!("a question event");
    };
    questions[0].multi_select = true;
    let engine = Engine::start(ScriptedHarness::new(vec![
        submit(),
        question,
        ScriptStep::Respond,
    ]))
    .await;
    let id = engine.create("create").await;
    engine.send(&id, "send", "Work").await.unwrap();
    let asked = engine
        .until(&id, "the question", |value| {
            value.session.pending_question.is_some()
        })
        .await;
    let params = json!({"sessionId": id, "runId": asked.run_id, "requestId": "3", "reply": {"kind": "answered", "answers": {"q1": ["yes", "yes"]}}});
    let error = engine
        .command(SessionsAnswer::NAME, "duplicate", params)
        .await
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::BadRequest);
    assert_eq!(
        engine
            .fixture
            .find(&id)
            .await
            .unwrap()
            .session
            .pending_question,
        asked.session.pending_question
    );
    engine.command(SessionsAnswer::NAME, "valid", json!({"sessionId": id, "runId": asked.run_id, "requestId": "3", "reply": {"kind": "answered", "answers": {"q1": ["yes", "other"]}}})).await.unwrap();
    let calls = engine
        .calls_until("the distinct choices reach the harness", |calls| {
            !responds(calls).is_empty()
        })
        .await;
    assert_eq!(
        responds(&calls),
        [&InteractionReply::Answer(UserQuestionReply::Answered {
            answers: [("q1".into(), vec!["yes".into(), "other".into()])].into(),
            custom: Default::default(),
        })]
    );
    engine.stop().await;
}

#[tokio::test]
async fn questions_can_be_skipped_or_answered_empty_and_cancelled_questions_stay_resolved() {
    for (reply, native) in [
        (json!({"kind": "skipped"}), UserQuestionReply::Skipped),
        (
            json!({"kind": "answered", "answers": {}}),
            UserQuestionReply::Answered {
                answers: Default::default(),
                custom: Default::default(),
            },
        ),
    ] {
        let engine = Engine::start(ScriptedHarness::new(vec![
            submit(),
            pending_test_question(),
            ScriptStep::Respond,
        ]))
        .await;
        let id = engine.create("create").await;
        engine.send(&id, "send", "Work").await.unwrap();
        let asked = engine
            .until(&id, "the question", |value| {
                value.session.pending_question.is_some()
            })
            .await;
        engine
            .command(
                SessionsAnswer::NAME,
                "answer",
                json!({"sessionId": id, "runId": asked.run_id, "requestId": "3", "reply": reply}),
            )
            .await
            .unwrap();
        let calls = engine
            .calls_until("the harness receives the reply", |calls| {
                !responds(calls).is_empty()
            })
            .await;
        assert_eq!(responds(&calls), [&InteractionReply::Answer(native)]);
        assert!(
            engine
                .fixture
                .find(&id)
                .await
                .unwrap()
                .session
                .pending_question
                .is_none()
        );
        engine.stop().await;
    }
    let engine = Engine::start(ScriptedHarness::new(vec![
        submit(),
        pending_test_question(),
        ScriptStep::Interrupt,
        settle(TurnOutcome::Cancelled),
    ]))
    .await;
    let id = engine.create("create").await;
    engine.send(&id, "send", "Work").await.unwrap();
    let asked = engine
        .until(&id, "the question", |value| {
            value.session.pending_question.is_some()
        })
        .await;
    engine
        .command(
            SessionsCancel::NAME,
            "cancel",
            json!({"sessionId": id, "runId": asked.run_id}),
        )
        .await
        .unwrap();
    engine.until(&id, "cancelled", idle).await;
    let error = engine.command(SessionsAnswer::NAME, "stale-question", json!({"sessionId": id, "runId": asked.run_id, "requestId": "3", "reply": {"kind": "answered", "answers": {"q1": ["yes"]}}})).await.unwrap_err();
    assert_eq!(error.code, ErrorCode::Conflict);
    assert!(responds(&engine.harness.calls()).is_empty());
    engine.stop().await;
}

fn question_answer_blocks(value: &HostSession) -> Vec<&minicode_protocol::sessions::SystemBlock> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::System(system) if system.question_answer.is_some() => Some(system),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn accepted_question_answer_persists_ordered_display_card_and_isolates_cli_and_handoff() {
    let clock = minicode_kernel::ManualClock::new(1_700_000_000_000);
    let post_answer_gate = Gate::default();
    let harness = ScriptedHarness::new(vec![
        submit(),
        ScriptStep::Emit(HarnessSignal::Bound {
            resume: ResumeRef("provider-conv-1".to_owned()),
            model: None,
            transcript: None,
        }),
        delta("Before question"),
        emit(HarnessEvent::QuestionAsked {
            request_id: RequestId("q-req-1".to_owned()),
            title: Some("Clarify scope".to_owned()),
            questions: vec![
                UserQuestion {
                    id: "q1".to_owned(),
                    header: Some("Target".to_owned()),
                    prompt: "Which layer?".to_owned(),
                    multi_select: true,
                    allow_custom: false,
                    options: vec![
                        UserQuestionOption {
                            id: "opt-be".to_owned(),
                            label: "Backend".to_owned(),
                            description: None,
                        },
                        UserQuestionOption {
                            id: "opt-ui".to_owned(),
                            label: "Desktop".to_owned(),
                            description: None,
                        },
                    ],
                },
                UserQuestion {
                    id: "q2".to_owned(),
                    header: Some("Notes".to_owned()),
                    prompt: "Any constraints?".to_owned(),
                    multi_select: false,
                    allow_custom: true,
                    options: vec![UserQuestionOption {
                        id: minicode_harness::shared::questions::CUSTOM_OPTION_ID.to_owned(),
                        label: "Other".to_owned(),
                        description: None,
                    }],
                },
            ],
            call_id: None,
            auto_resolve_at: None,
        }),
        ScriptStep::Respond,
        ScriptStep::Wait(post_answer_gate.clone()),
        emit(HarnessEvent::Status {
            text: "Working on Backend".to_owned(),
        }),
        delta(" after question"),
        emit(HarnessEvent::MessageSnapshot {
            text: "Before question after question.".to_owned(),
        }),
        emit(HarnessEvent::MessageCompleted),
        settle(TurnOutcome::Completed),
    ]);
    let engine = Engine::boot(Fixture::new().await, harness, clock.clock()).await;
    let id = engine.create("create-qa").await;
    engine.send(&id, "send-1", "Original prompt").await.unwrap();
    let asked = engine
        .until(&id, "question pending", |value| {
            value.session.pending_question.is_some()
        })
        .await;
    let active_reply = asked
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::Assistant(reply) if reply.streaming && reply.text == "Before question" => {
                Some(reply.id.as_str())
            }
            _ => None,
        })
        .unwrap();
    clock.set_ms(1_700_000_005_000);
    let local_file = engine.fixture.sandbox.root().join("secret-dir/spec.md");
    std::fs::create_dir_all(local_file.parent().unwrap()).unwrap();
    std::fs::write(&local_file, "file body must never leak").unwrap();
    let answer_params = json!({
        "sessionId": id,
        "runId": asked.run_id,
        "requestId": "q-req-1",
        "reply": {
            "kind": "answered",
            "answers": {
                "q1": ["opt-be", "opt-ui"],
                "q2": [minicode_harness::shared::questions::CUSTOM_OPTION_ID]
            },
            "custom": { "q2": "Keep it minimal" },
            "files": {
                "q2": [{
                    "path": local_file.to_string_lossy(),
                    "name": "nested/dir/spec.md",
                    "mimeType": "text/markdown",
                    "kind": "file",
                    "size": 25
                }]
            }
        }
    });
    let receipt = engine
        .command(SessionsAnswer::NAME, "ans-1", answer_params.clone())
        .await
        .unwrap();
    let replay = engine
        .command(SessionsAnswer::NAME, "ans-1", answer_params)
        .await
        .unwrap();
    assert_eq!(replay, receipt);
    let accepted = engine
        .until(&id, "question answer persisted", |value| {
            !question_answer_blocks(value).is_empty()
        })
        .await;
    assert!(accepted.session.blocks.iter().any(|block| matches!(
        &**block,
        Block::Assistant(reply) if reply.id == active_reply && reply.streaming
    )));
    post_answer_gate.release();
    let _ = engine
        .until(&id, "turn settled with question answer", |value| {
            idle(value) && !question_answer_blocks(value).is_empty()
        })
        .await;
    let settled = engine.fixture.find(&id).await.unwrap();
    assert_eq!(settled.status, SessionStatus::Idle);
    assert_eq!(
        settled.session.provider_session_id.as_deref(),
        Some("provider-conv-1")
    );
    let cards = question_answer_blocks(&settled);
    assert_eq!(cards.len(), 1, "expected exactly one card: {cards:?}");
    let card = cards[0];
    assert_eq!(card.text, "Answered question");
    assert_eq!(card.notice, None);
    let qa = card.question_answer.as_ref().unwrap();
    assert_eq!(qa.title.as_deref(), Some("Clarify scope"));
    assert_eq!(qa.agent_id, None);
    assert_eq!(qa.agent_name, None);
    assert_eq!(qa.answered_at, 1_700_000_005_000);
    assert_eq!(qa.items.len(), 2);
    assert_eq!(qa.items[0].header.as_deref(), Some("Target"));
    assert_eq!(qa.items[0].prompt, "Which layer?");
    assert_eq!(qa.items[0].selected, vec!["Backend", "Desktop"]);
    assert_eq!(qa.items[0].custom, None);
    assert!(qa.items[0].files.is_empty());
    assert_eq!(qa.items[1].header.as_deref(), Some("Notes"));
    assert_eq!(qa.items[1].prompt, "Any constraints?");
    assert!(qa.items[1].selected.is_empty());
    assert_eq!(qa.items[1].custom.as_deref(), Some("Keep it minimal"));
    assert_eq!(qa.items[1].files, vec!["spec.md"]);
    let raw_json = serde_json::to_string(card).unwrap();
    assert!(!raw_json.contains("secret-dir"), "{raw_json}");
    assert!(
        !raw_json.contains("file body must never leak"),
        "{raw_json}"
    );

    let assistant_pos = settled
        .session
        .blocks
        .iter()
        .position(|block| {
            matches!(&**block, Block::Assistant(reply) if reply.id == active_reply && !reply.streaming)
        })
        .unwrap();
    let qa_pos = settled
        .session
        .blocks
        .iter()
        .position(|block| matches!(&**block, Block::System(s) if s.question_answer.is_some()))
        .unwrap();
    assert_eq!(qa_pos, assistant_pos + 1);
    let assistant_texts: Vec<_> = settled
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::Assistant(a) => Some(a.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(assistant_texts, ["Before question after question."]);

    let calls = engine.harness.calls();
    let sent = responds(&calls);
    assert_eq!(sent.len(), 1);
    let InteractionReply::Answer(UserQuestionReply::Answered { answers, custom }) = sent[0] else {
        panic!("expected answered reply");
    };
    assert_eq!(
        answers.get("q1").cloned(),
        Some(vec!["opt-be".to_owned(), "opt-ui".to_owned()])
    );
    assert!(
        custom
            .get("q2")
            .is_some_and(|text| text.contains("Keep it minimal") && text.contains("spec.md")),
        "harness must still receive original expanded answer input: {custom:?}"
    );

    let card_id = card.id.clone();
    let search_text: Option<String> =
        minicode_sessions::store::SessionStore::read(&engine.fixture.store, move |conn| {
            conn.query_row(
                "SELECT search_text FROM session_blocks WHERE block_id = ?1",
                [card_id],
                |row| row.get(0),
            )
            .map_err(Into::into)
        })
        .await
        .unwrap();
    assert_eq!(search_text, None);

    let handoff = minicode_transcript::handoff::ended_turn_messages(&settled.session.blocks);
    let handoff_text: String = handoff.iter().map(|m| m.text.as_str()).collect();
    assert!(!handoff_text.contains("Keep it minimal"), "{handoff:?}");
    assert!(!handoff_text.contains("Which layer?"), "{handoff:?}");
    assert!(!handoff_text.contains("Answered question"), "{handoff:?}");
    assert!(
        handoff.iter().any(|m| {
            m.role == minicode_transcript::handoff::Role::Assistant
                && m.text == "Before question after question."
        }),
        "expected the complete assistant reply in handoff: {handoff:?}"
    );

    let fixture = engine.stop().await;
    let restarted = Engine::boot(
        fixture,
        ScriptedHarness::new(vec![
            submit(),
            delta("Second"),
            settle(TurnOutcome::Completed),
        ]),
        clock.clock(),
    )
    .await;
    let reopened = restarted.fixture.find(&id).await.unwrap();
    assert_eq!(question_answer_blocks(&reopened).len(), 1);
    assert_eq!(
        question_answer_blocks(&reopened)[0].question_answer,
        Some(qa.clone())
    );
    for view in [SessionView::Full, SessionView::Chat] {
        let key = id.clone();
        let synced =
            minicode_sessions::store::SessionStore::read(&restarted.fixture.store, move |conn| {
                minicode_sessions::store::SessionStore::sync(conn, &key, None, view)
            })
            .await
            .unwrap();
        let SessionSync::Snapshot { value, .. } = synced else {
            panic!("expected snapshot");
        };
        assert_eq!(question_answer_blocks(&value).len(), 1, "{view:?}");
    }
    restarted.send(&id, "send-2", "Next turn").await.unwrap();
    restarted.until(&id, "second turn settled", idle).await;
    let restarted_calls = restarted.harness.calls();
    let resumed_open = opens(&restarted_calls);
    assert_eq!(
        resumed_open[0].resume.as_ref().map(|r| r.0.as_str()),
        Some("provider-conv-1")
    );
    restarted.stop().await;
}

#[tokio::test]
async fn skipped_refused_and_minibot_answers_persist_no_question_answer_card() {
    let skipped = Engine::start(ScriptedHarness::new(vec![
        submit(),
        pending_test_question(),
        ScriptStep::Respond,
        settle(TurnOutcome::Completed),
    ]))
    .await;
    let id = skipped.create("create-skip").await;
    skipped.send(&id, "send-skip", "Work").await.unwrap();
    let asked = skipped
        .until(&id, "pending", |v| v.session.pending_question.is_some())
        .await;
    skipped
        .command(
            SessionsAnswer::NAME,
            "skip-1",
            json!({"sessionId": id, "runId": asked.run_id, "requestId": "3", "reply": {"kind": "skipped"}}),
        )
        .await
        .unwrap();
    let settled = skipped.until(&id, "settled", idle).await;
    assert!(question_answer_blocks(&settled).is_empty());
    skipped.stop().await;

    let finish_refused = Gate::default();
    let refused = Engine::start(
        ScriptedHarness::new(vec![
            submit(),
            delta("Before refused"),
            pending_test_question(),
            ScriptStep::Wait(finish_refused.clone()),
            delta(" after refused"),
            settle(TurnOutcome::Completed),
        ])
        .with_respond_error(minicode_harness::api::HarnessError::Closed),
    )
    .await;
    let id = refused.create("create-refuse").await;
    refused.send(&id, "send-refuse", "Work").await.unwrap();
    let asked = refused
        .until(&id, "pending", |v| v.session.pending_question.is_some())
        .await;
    refused
        .command(
            SessionsAnswer::NAME,
            "refuse-1",
            json!({"sessionId": id, "runId": asked.run_id, "requestId": "3", "reply": {"kind": "answered", "answers": {"q1": ["yes"]}}}),
        )
        .await
        .unwrap();
    refused
        .calls_until("refused respond reached harness", |calls| {
            calls
                .iter()
                .any(|call| matches!(call, Call::Respond { .. }))
        })
        .await;
    finish_refused.release();
    let settled = refused.until(&id, "settled", idle).await;
    assert!(question_answer_blocks(&settled).is_empty());
    let refused_assistant_texts: Vec<_> = settled
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::Assistant(a) => Some(a.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        refused_assistant_texts,
        vec!["Before refused after refused"]
    );
    let refused_handoff =
        minicode_transcript::handoff::ended_turn_messages(&settled.session.blocks);
    assert!(
        refused_handoff.iter().any(|m| {
            m.role == minicode_transcript::handoff::Role::Assistant
                && m.text == "Before refused after refused"
        }),
        "refused answer must not split logical stream in handoff: {refused_handoff:?}"
    );
    refused.stop().await;

    let minibot = Engine::start(ScriptedHarness::new(vec![
        submit(),
        pending_test_question(),
        ScriptStep::Respond,
        settle(TurnOutcome::Completed),
    ]))
    .await;
    let minibot_ctx = |id: &str| minicode_sessions::decide::CommandContext {
        user_origin: true,
        ..minicode_sessions::decide::CommandContext::system(
            CommandId(id.into()),
            AppId::new("minibot"),
        )
    };
    let created = minibot
        .core()
        .command(
            SessionsCreate::NAME,
            json!({
                "projectId": minibot.fixture.project.id,
                "harness": "claude",
                "model": "claude:sonnet-5",
                "runtimeMode": "supervised"
            }),
            minibot_ctx("create-minibot"),
        )
        .await
        .unwrap();
    minibot
        .core()
        .command(
            SessionsSend::NAME,
            json!({"sessionId": created.session_id, "text": "Work"}),
            minibot_ctx("send-minibot"),
        )
        .await
        .unwrap();
    let asked = minibot
        .until(&created.session_id, "pending", |v| {
            v.session.pending_question.is_some()
        })
        .await;
    minibot
        .core()
        .command(
            SessionsAnswer::NAME,
            json!({"sessionId": created.session_id, "runId": asked.run_id, "requestId": "3", "reply": {"kind": "answered", "answers": {"q1": ["yes"]}}}),
            minibot_ctx("ans-minibot"),
        )
        .await
        .unwrap();
    let settled = minibot.until(&created.session_id, "settled", idle).await;
    assert!(question_answer_blocks(&settled).is_empty());
    minibot.stop().await;

    let child_engine = Engine::start(ScriptedHarness::new(vec![
        submit(),
        pending_test_question(),
        ScriptStep::Respond,
        settle(TurnOutcome::Completed),
    ]))
    .await;
    let parent_id = child_engine.create("create-parent").await;
    let child = child_engine
        .command(
            SessionsCreate::NAME,
            "create-child",
            json!({
                "projectId": child_engine.fixture.project.id,
                "harness": "claude",
                "model": "claude:sonnet-5",
                "runtimeMode": "supervised",
                "parentSessionId": parent_id
            }),
        )
        .await
        .unwrap();
    let child_id = child.session_id;
    child_engine
        .send(&child_id, "send-child", "Child work")
        .await
        .unwrap();
    let asked = child_engine
        .until(&child_id, "child pending", |v| {
            v.session.pending_question.is_some()
        })
        .await;
    child_engine
        .command(
            SessionsAnswer::NAME,
            "ans-child",
            json!({"sessionId": child_id, "runId": asked.run_id, "requestId": "3", "reply": {"kind": "answered", "answers": {"q1": ["yes"]}}}),
        )
        .await
        .unwrap();
    let child_settled = child_engine
        .until(&child_id, "child settled with answer", |v| {
            idle(v) && !question_answer_blocks(v).is_empty()
        })
        .await;
    assert_eq!(question_answer_blocks(&child_settled).len(), 1);
    let parent_state = child_engine.fixture.find(&parent_id).await.unwrap();
    assert!(question_answer_blocks(&parent_state).is_empty());
    child_engine.stop().await;
}
