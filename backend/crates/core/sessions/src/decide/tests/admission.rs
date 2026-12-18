use super::*;

#[test]
fn create_takes_one_timestamp_and_later_commands_advance_only_updated_at() {
    let created = admit_json(
        &state(Vec::new()),
        SessionsCreate::NAME,
        "create",
        json!({ "projectId": PROJECT, "harness": "claude", "model": "claude:sonnet-5",
            "runtimeMode": "supervised" }),
        1_000,
    )
    .unwrap();
    let value = &created.next;
    assert_eq!(
        (value.created_at, value.updated_at, value.revision),
        (1_000, 1_000, 1)
    );
    assert_eq!(
        (
            value.status,
            value.session.title.as_str(),
            value.session.cwd.as_str()
        ),
        (SessionStatus::Idle, "claude", "/repo")
    );
    assert_eq!(created.effects, vec![Effect::Publish]);
    assert_eq!(created.receipt.revision, 1);

    let id = value.session.id.clone();
    let current = state(vec![SessionState::saved(value.clone())]);
    let sent = send(&current, &id, "u1", "Work", 2_000);
    assert_eq!(
        (
            sent.next.created_at,
            sent.next.updated_at,
            sent.next.revision
        ),
        (1_000, 2_000, 2)
    );
}

#[test]
fn a_send_starts_a_turn_with_its_user_block() {
    let current = state(vec![SessionState::saved(value("s1", Vec::new()))]);
    let outcome = send(&current, "s1", "send-1", "Work\nmore", 5_000);
    let next = &outcome.next;
    let run_id = next.run_id.clone().expect("a run");
    assert_eq!(next.status, SessionStatus::Running);
    assert!(next.session.busy);
    assert_eq!(next.session.title, "claude · Work");
    let block = user(next);
    assert_eq!(
        (block.id.as_str(), block.text.as_str()),
        ("send-1", "Work\nmore")
    );
    assert_eq!(block.started_at, Some(5_000));
    assert_eq!(
        block.turn_model,
        Some(TurnModel {
            harness: claude::ID,
            id: "claude:sonnet-5".to_owned(),
            name: "Claude Sonnet 5".to_owned(),
        })
    );
    assert_eq!(
        outcome.changed,
        ChangedBlocks {
            ids: vec!["send-1".to_owned()],
            fields: true
        }
    );
    assert!(outcome.checks_reservation);
    let [
        Effect::Publish,
        Effect::StartRun {
            run_id: started,
            requeue: Some(requeue),
            resumes_at_reset: false,
        },
        Effect::Submit(input),
        Effect::RequestNaming {
            message,
            title: true,
            branch: false,
        },
    ] = outcome.effects.as_slice()
    else {
        panic!("unexpected effects {:?}", outcome.effects);
    };
    assert_eq!((started, &input.run_id), (&run_id, &run_id));
    assert_eq!(
        (requeue.id.as_str(), requeue.text.as_str()),
        ("send-1", "Work\nmore")
    );
    assert_eq!(message, "Work\nmore");
    assert_eq!(input.text, "Work\nmore");
    assert_eq!(input.config.model.as_deref(), Some("claude-sonnet-5"));
    assert_eq!(input.config.runtime_mode, RuntimeMode::Supervised);
    assert_eq!(outcome.receipt.revision, 2);
}

#[test]
fn only_an_untitled_first_turn_takes_its_title_from_the_prompt() {
    let mut named = value("s1", Vec::new());
    named.session.title = "claude · My own title".to_owned();
    let outcome = send(
        &state(vec![SessionState::saved(named)]),
        "s1",
        "u1",
        "Fix",
        1,
    );
    assert_eq!(outcome.next.session.title, "claude · My own title");

    let earlier = Block::User(UserBlock {
        id: "u0".to_owned(),
        text: "Earlier".to_owned(),
        attachments: Vec::new(),
        started_at: None,
        duration_ms: None,
        turn_model: None,
        provider_turn_id: None,
        turn_metrics: None,
        ..UserBlock::default()
    });
    let later = value("s2", vec![earlier]);
    let later = state(vec![SessionState::saved(later)]);
    let outcome = send(&later, "s2", "u1", "Fix", 1);
    assert_eq!(outcome.next.session.title, "claude");
    let names = |outcome: &AdmitOutcome| -> Vec<String> {
        outcome
            .effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::RequestNaming {
                    message,
                    title: true,
                    ..
                } => Some(message.clone()),
                _ => None,
            })
            .collect()
    };
    assert_eq!(names(&outcome), Vec::<String>::new());
    let params = serde_json::json!({ "sessionId": "s2", "text": "Event: CI failed",
        "refreshTitle": true });
    let refreshed = admit_json(&later, SessionsSend::NAME, "u2", params, 1).unwrap();
    assert_eq!(refreshed.next.session.title, "claude");
    assert_eq!(names(&refreshed), ["Event: CI failed"]);
}

#[test]
fn refuses_a_second_turn_a_missing_harness_an_unknown_project_and_a_missing_upload() {
    let (current, _) = running("s1");
    let refused = error_of(admit_json(
        &state(vec![current]),
        SessionsSend::NAME,
        "u2",
        json!({ "sessionId": "s1", "text": "More" }),
        2,
    ));
    assert_eq!(
        (refused.code, refused.reason.as_deref()),
        (ErrorCode::Busy, Some("session_running"))
    );

    let create = |project: &str, harness: &str| {
        error_of(admit_json(
            &state(Vec::new()),
            SessionsCreate::NAME,
            "c1",
            json!({ "projectId": project, "harness": harness, "model": "m",
                "runtimeMode": "supervised", "initialMessage": { "text": "hi" } }),
            1,
        ))
    };
    let missing = create(PROJECT, "codex");
    assert_eq!(
        (missing.code, missing.reason.as_deref()),
        (ErrorCode::Unavailable, Some("harness_unavailable"))
    );
    assert_eq!(create("p9", "claude").code, ErrorCode::NotFound);

    let upload = error_of(admit_json(
        &state(vec![SessionState::saved(value("s2", Vec::new()))]),
        SessionsSend::NAME,
        "u3",
        json!({ "sessionId": "s2", "text": "see", "attachments": [{ "blobId": "b1",
            "name": "a.png", "mimeType": "image/png", "kind": "image", "size": 1 }] }),
        1,
    ));
    assert_eq!(upload.code, ErrorCode::NotFound);
}

#[test]
fn approvals_and_answers_resolve_once_for_their_running_turn() {
    let (current, run) = running("s1");
    let mut core = state(vec![current]);
    on_signal(&mut core, "s1", &run, &approval("7"), 2);
    let mut asked = core.sessions["s1"].clone();
    asked.pending = ChangedBlocks::default();
    let approve = |state: &CoreState, run: &str, id: &str| {
        admit_json(
            state,
            SessionsApprove::NAME,
            id,
            json!({ "sessionId": "s1", "runId": run, "requestId": "7", "decision": "allow" }),
            3,
        )
    };
    let stale = error_of(approve(&state(vec![asked.clone()]), "old-run", "a0"));
    assert_eq!(
        (stale.code, stale.reason.as_deref()),
        (ErrorCode::Conflict, Some("stale_run"))
    );
    let approved = approve(&state(vec![asked.clone()]), &run, "a1").unwrap();
    assert_eq!(
        approved.effects,
        vec![
            Effect::Publish,
            Effect::Respond {
                request: RequestId("7".to_owned()),
                reply: InteractionReply::Approval(PermissionDecision::Allow),
                record: None,
            }
        ]
    );
    let mut decided = asked.clone();
    decided.value = approved.next;
    let again = error_of(approve(&state(vec![decided]), &run, "a2"));
    assert_eq!(again.reason.as_deref(), Some("already_resolved"));

    let mut questioned = asked;
    questioned.value.session.pending_question = Some(PendingQuestion {
        request_id: RequestId("3".to_owned()),
        title: None,
        questions: vec![UserQuestion {
            id: "q1".to_owned(),
            header: None,
            prompt: "Choose".to_owned(),
            multi_select: false,
            allow_custom: false,
            options: vec![UserQuestionOption {
                id: "yes".to_owned(),
                label: "Yes".to_owned(),
                description: None,
            }],
        }],
        auto_resolve_at: None,
    });
    let answer = |state: &CoreState, id: &str| {
        admit_json(
            state,
            SessionsAnswer::NAME,
            id,
            json!({ "sessionId": "s1", "runId": run, "requestId": "3",
                "reply": { "kind": "answered", "answers": { "q1": ["yes"] } } }),
            4,
        )
    };
    let answered = answer(&state(vec![questioned.clone()]), "q-1").unwrap();
    assert_eq!(answered.next.session.pending_question, None);
    assert_eq!(
        answered.effects[1],
        Effect::Respond {
            request: RequestId("3".to_owned()),
            reply: InteractionReply::Answer(UserQuestionReply::Answered {
                answers: [("q1".to_owned(), vec!["yes".to_owned()])].into(),
                custom: BTreeMap::new(),
            }),
            record: Some(crate::effects::PendingQuestionAnswer {
                block_id: "qa-q-1".to_owned(),
                answer: QuestionAnswer {
                    title: None,
                    agent_id: None,
                    agent_name: None,
                    answered_at: 4,
                    items: vec![QuestionAnswerItem {
                        header: None,
                        prompt: "Choose".to_owned(),
                        selected: vec!["Yes".to_owned()],
                        custom: None,
                        files: Vec::new(),
                    }],
                },
            }),
        }
    );
    let mut resolved = questioned;
    resolved.value = answered.next;
    let again = error_of(answer(&state(vec![resolved]), "q-2"));
    assert_eq!(again.reason.as_deref(), Some("already_resolved"));

    let idle = state(vec![SessionState::saved(value("s1", Vec::new()))]);
    let cancel = json!({ "sessionId": "s1", "runId": run });
    let cancelled = error_of(admit_json(&idle, SessionsCancel::NAME, "c1", cancel, 5));
    assert_eq!(cancelled.reason.as_deref(), Some("stale_run"));
}

#[test]
fn answer_files_follow_the_written_answer_as_paths() {
    use minicode_harness::shared::attachments::FOLDER_MIME;
    use minicode_harness::shared::questions::CUSTOM_OPTION_ID;
    let (current, run) = running("s1");
    let mut asked = current;
    let question = |id: &str, allow_custom| UserQuestion {
        id: id.to_owned(),
        header: None,
        prompt: "Choose".to_owned(),
        multi_select: false,
        allow_custom,
        options: vec![UserQuestionOption {
            id: "yes".to_owned(),
            label: "Yes".to_owned(),
            description: None,
        }],
    };
    asked.value.session.pending_question = Some(PendingQuestion {
        request_id: RequestId("3".to_owned()),
        title: None,
        questions: vec![
            question("q1", true),
            question("q2", true),
            question("q3", false),
        ],
        auto_resolve_at: None,
    });
    let file = |path: &str, mime: &str| json!({ "path": path, "name": "f", "mimeType": mime, "kind": "file", "size": 1 });
    let answer = |reply: serde_json::Value| {
        admit_json(
            &state(vec![asked.clone()]),
            SessionsAnswer::NAME,
            "q-1",
            json!({ "sessionId": "s1", "runId": run, "requestId": "3", "reply": reply }),
            4,
        )
    };
    let answered = answer(json!({ "kind": "answered",
        "answers": { "q1": [CUSTOM_OPTION_ID], "q2": [CUSTOM_OPTION_ID] },
        "custom": { "q1": "Like this one \n" },
        "files": {
            "q1": [file("/work/shot.png", "image/png"), file("/work/dir", FOLDER_MIME)],
            "q2": [file("/work/a.pdf", "application/pdf")],
        } }))
    .unwrap();
    assert_eq!(
        answered.effects[1],
        Effect::Respond {
            request: RequestId("3".to_owned()),
            reply: InteractionReply::Answer(UserQuestionReply::Answered {
                answers: [
                    ("q1".to_owned(), vec![CUSTOM_OPTION_ID.to_owned()]),
                    ("q2".to_owned(), vec![CUSTOM_OPTION_ID.to_owned()]),
                ]
                .into(),
                custom: [
                    (
                        "q1".to_owned(),
                        "Like this one\n\nAttached file (read from disk): \"/work/shot.png\"\n\n\
                         Attached folder (list or read the files inside from this path): \"/work/dir\""
                            .to_owned()
                    ),
                    (
                        "q2".to_owned(),
                        "Attached file (read from disk): \"/work/a.pdf\"".to_owned()
                    ),
                ]
                .into(),
            }),
            record: Some(crate::effects::PendingQuestionAnswer {
                block_id: "qa-q-1".to_owned(),
                answer: QuestionAnswer {
                    title: None,
                    agent_id: None,
                    agent_name: None,
                    answered_at: 4,
                    items: vec![
                        QuestionAnswerItem {
                            header: None,
                            prompt: "Choose".to_owned(),
                            selected: Vec::new(),
                            custom: Some("Like this one \n".to_owned()),
                            files: vec!["f".to_owned(), "f".to_owned()],
                        },
                        QuestionAnswerItem {
                            header: None,
                            prompt: "Choose".to_owned(),
                            selected: Vec::new(),
                            custom: None,
                            files: vec!["f".to_owned()],
                        },
                    ],
                },
            }),
        }
    );

    let refused = error_of(answer(json!({ "kind": "answered", "answers": {},
        "files": { "q3": [file("/work/a.pdf", "application/pdf")] } })));
    assert_eq!(
        (refused.code, refused.reason.as_deref()),
        (ErrorCode::BadRequest, Some("invalid_params"))
    );
}
