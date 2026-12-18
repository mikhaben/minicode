use super::*;

const QUESTION_BOUND: Duration = Duration::from_millis(200);

fn now_ms() -> i64 {
    let since = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("a clock after 1970");
    i64::try_from(since.as_millis()).expect("ms fit i64")
}

fn written(question: &str, text: &str) -> UserQuestionReply {
    UserQuestionReply::Answered {
        answers: BTreeMap::new(),
        custom: [(question.to_owned(), text.to_owned())].into(),
    }
}

#[tokio::test]
async fn a_timed_question_answers_itself() {
    let before = now_ms();
    let run = run(
        Setup::turn("10-question-timeout", Action::Watch).timings(CodexTimings {
            question_auto_resolve: QUESTION_BOUND,
            ..CODEX_TIMINGS
        }),
    )
    .await;
    let signals = &run.recorded.signals;
    let request = RequestId("91".into());
    let bound = i64::try_from(QUESTION_BOUND.as_millis()).expect("ms");
    let asked = position_of(signals, |s| {
        matches!(s, HarnessSignal::Event(HarnessEvent::QuestionAsked { request_id, title, questions, call_id, auto_resolve_at: Some(at) })
            if *request_id == request && title.as_deref() == Some("Source")
                && call_id.as_deref() == Some("q_item")
                && *questions == [UserQuestion {
                    id: "q".into(),
                    header: Some("Source".into()),
                    prompt: "Choose a source".into(),
                    multi_select: false,
                    allow_custom: true,
                    options: Vec::new(),
                }]
                && *at >= before + bound && *at <= now_ms() + bound)
    });
    let resolved = position(
        signals,
        &event(HarnessEvent::QuestionResolved {
            request_id: request.clone(),
            decision: QuestionDecision::Skipped,
        }),
    );
    assert!(asked < resolved, "{signals:#?}");
    assert_eq!(settled(signals), [&TurnOutcome::Completed]);
    assert_eq!(
        answer(&run.log, json!(91)).expect("answered")["result"],
        json!({"answers": {}})
    );
}

#[tokio::test]
async fn kept_open_questions_take_their_answer_and_secrets_are_never_asked() {
    let run = run_turn(
        "11-question-keep-open",
        Action::KeepOpenThenReply(written("q", "chosen source")),
    )
    .await;
    let signals = &run.recorded.signals;
    let request = RequestId("92".into());
    position(
        signals,
        &status("Codex requested secret input. Minicode cannot collect secret answers securely."),
    );
    let kept = position(
        signals,
        &event(HarnessEvent::QuestionUpdated {
            request_id: request.clone(),
            auto_resolve_at: None,
        }),
    );
    let answered = position(
        signals,
        &event(HarnessEvent::QuestionResolved {
            request_id: request.clone(),
            decision: QuestionDecision::Answered,
        }),
    );
    assert!(kept < answered, "{signals:#?}");
    let questions: Vec<&RequestId> = signals
        .iter()
        .filter_map(|s| match s {
            HarnessSignal::Event(HarnessEvent::QuestionAsked { request_id, .. }) => {
                Some(request_id)
            }
            _ => None,
        })
        .collect();
    assert_eq!(questions, [&request]);
    assert_eq!(
        answer(&run.log, json!(90)).expect("answered")["result"],
        json!({"answers": {}})
    );
    assert_eq!(
        run.recorded.calls,
        [
            "keep: Ok(QuestionKeptOpen { notice: None })",
            "respond: Ok(())"
        ]
    );
    assert_eq!(settled(signals), [&TurnOutcome::Completed]);
}

#[tokio::test]
async fn full_access_accepts_without_asking() {
    let run =
        run(Setup::turn("15-full-access", Action::Watch).config(config(RuntimeMode::FullAccess)))
            .await;
    assert!(
        asked(&run.recorded.signals).is_empty(),
        "{:#?}",
        run.recorded.signals
    );
    for method in ["thread/start", "turn/start"] {
        for params in sent(&run.log, method) {
            assert_eq!(params["approvalPolicy"], "on-request", "{method}: {params}");
        }
    }
    let lines: Vec<String> = stdin(&run.log).iter().map(Value::to_string).collect();
    assert!(
        !lines.iter().any(|line| line.contains("acceptForSession")),
        "{lines:?}"
    );
    for id in [91, 92] {
        assert_eq!(
            answer(&run.log, json!(id)).expect("answered")["result"],
            json!({"decision": "accept"})
        );
    }
}

#[tokio::test]
async fn auto_accept_edits_answers_only_edits_inside_the_folder() {
    let run = run(Setup::turn(
        "16-auto-accept-edits",
        Action::Approve(PermissionDecision::Deny { message: None }),
    )
    .config(config(RuntimeMode::AutoAcceptEdits)))
    .await;
    assert_eq!(
        asked(&run.recorded.signals),
        ["92", "93", "94"],
        "{:#?}",
        run.recorded.signals
    );
    assert_eq!(
        answer(&run.log, json!(91)).expect("answered")["result"],
        json!({"decision": "accept"})
    );
    assert_eq!(
        answer(&run.log, json!(94)).expect("answered")["result"],
        json!({"permissions": {}})
    );
}

#[tokio::test]
async fn an_unknown_request_is_refused_with_a_status_line() {
    let run = run_turn("22-unknown-request", Action::Watch).await;
    position(
        &run.recorded.signals,
        &status("Unsupported Codex request: future/requestApproval"),
    );
    let refused = answer(&run.log, json!(92)).expect("answered");
    assert_eq!(refused["error"]["code"], -32601);
}

#[tokio::test]
async fn mcp_confirmations_under_full_access() {
    let run =
        run(Setup::turn("24-elicitation", Action::Watch).config(config(RuntimeMode::FullAccess)))
            .await;
    let signals = &run.recorded.signals;
    assert!(asked(signals).is_empty(), "{signals:#?}");
    position(
        signals,
        &status(
            "This MCP server requested a form or browser sign-in that Minicode does not support yet. Complete it in the server's own interface.",
        ),
    );
}

#[tokio::test]
async fn server_resolved_requests_are_withdrawn() {
    let run = run_turn("26-request-resolved", Action::RespondWithdrawn).await;
    let signals = &run.recorded.signals;
    let asked = position_of(signals, |s| {
        matches!(s, HarnessSignal::Event(HarnessEvent::ApprovalRequested { request_id, title, call_id, .. })
            if request_id.0 == "91" && title == "git status" && call_id.as_deref() == Some("cmd_1"))
    });
    let withdrawn = position(
        signals,
        &event(HarnessEvent::ApprovalResolved {
            request_id: RequestId("91".into()),
            decision: ApprovalDecision::Cancelled,
        }),
    );
    assert!(asked < withdrawn);
    position(
        signals,
        &event(HarnessEvent::QuestionResolved {
            request_id: RequestId("92".into()),
            decision: QuestionDecision::Cancelled,
        }),
    );
    assert!(answer(&run.log, json!(91)).is_none(), "{:?}", run.log);
    assert!(answer(&run.log, json!(92)).is_none(), "{:?}", run.log);
    assert_eq!(run.recorded.calls.len(), 4, "{:?}", run.recorded.calls);
    for pair in run.recorded.calls.chunks(2) {
        assert!(pair[0].starts_with("respond: Err(Protocol"), "{pair:?}");
        assert_eq!(pair[1], "steer: Ok(Accepted)");
    }
}

#[tokio::test]
async fn requests_reach_the_user_and_their_answers_reach_codex() {
    let lab = Lab::new();
    let fixture = lab.fixture(
        "turn",
        &scenario_path("41-requests-reach-the-user"),
        Start::Fresh,
    );
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct.session.submit(prompt("Inspect the project")).await,
        Admission::Accepted
    );
    let signals = direct
        .until(|signals| {
            signals
                .iter()
                .any(|s| matches!(s, HarnessSignal::Event(HarnessEvent::QuestionAsked { .. })))
        })
        .await;
    let (question, title, prompt_text) = signals
        .iter()
        .find_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::QuestionAsked {
                request_id,
                title,
                questions,
                ..
            }) => Some((
                request_id.clone(),
                title.clone(),
                questions[0].prompt.clone(),
            )),
            _ => None,
        })
        .expect("a question");
    assert_eq!(
        (title.as_deref(), prompt_text.as_str()),
        (Some("Source"), "Read the external source?")
    );
    let decline = InteractionReply::Answer(answered(&[("access", "Decline")]));
    assert_eq!(direct.session.respond(question, decline).await, Ok(()));
    for (request, decision, shown) in [
        ("92", PermissionDecision::Allow, "git status --short"),
        ("93", PermissionDecision::Allow, "Read this source?"),
        (
            "94",
            PermissionDecision::Deny { message: None },
            "Read this source?",
        ),
    ] {
        let signals = direct
            .until(|signals| asked(signals).contains(&request))
            .await;
        let title = signals
            .iter()
            .find_map(|signal| match signal {
                HarnessSignal::Event(HarnessEvent::ApprovalRequested {
                    request_id, title, ..
                }) if request_id.0 == request => Some(title.clone()),
                _ => None,
            })
            .expect("the request");
        assert!(title.contains(shown), "{title}");
        let reply = InteractionReply::Approval(decision);
        assert_eq!(
            direct
                .session
                .respond(RequestId(request.into()), reply)
                .await,
            Ok(())
        );
    }
    let signals = direct.until(|signals| !settled(signals).is_empty()).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    direct.close().await;
}
