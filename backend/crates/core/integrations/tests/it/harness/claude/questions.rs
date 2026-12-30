use super::*;

fn database_question() -> UserQuestion {
    UserQuestion {
        id: "Which database?".into(),
        header: Some("Database".into()),
        prompt: "Which database?".into(),
        multi_select: false,
        allow_custom: true,
        options: vec![
            UserQuestionOption {
                id: "Postgres".into(),
                label: "Postgres".into(),
                description: Some("Relational".into()),
            },
            UserQuestionOption {
                id: "SQLite".into(),
                label: "SQLite".into(),
                description: Some("Embedded".into()),
            },
        ],
    }
}

#[tokio::test]
async fn a_question_is_asked_and_answered() {
    let answers = BTreeMap::from([("Which database?".to_owned(), vec!["SQLite".to_owned()])]);
    let reply = UserQuestionReply::Answered {
        answers,
        custom: BTreeMap::new(),
    };
    let recorded = run(Setup::turn("14-question", Action::Reply(vec![reply])))
        .await
        .recorded;
    let signals = &recorded.signals;
    let asked = position(
        signals,
        &event(HarnessEvent::QuestionAsked {
            request_id: RequestId("q_1".into()),
            title: Some("Database".into()),
            questions: vec![database_question()],
            call_id: Some("toolu_q".into()),
            auto_resolve_at: None,
        }),
    );
    let answered = position(
        signals,
        &event(HarnessEvent::QuestionResolved {
            request_id: RequestId("q_1".into()),
            decision: QuestionDecision::Answered,
        }),
    );
    assert!(asked < answered);
    assert_eq!(
        count(signals, |s| matches!(
            s,
            HarnessSignal::Event(HarnessEvent::ApprovalRequested { .. })
        )),
        0
    );
    assert_eq!(settled(signals), [&TurnOutcome::Completed], "{signals:#?}");
    position(signals, &delta("SQLite it is."));
    assert!(
        recorded.calls.contains(&"respond: Ok(())".to_owned()),
        "{:?}",
        recorded.calls
    );
}

#[tokio::test]
async fn full_access_still_asks_questions() {
    let run = run(Setup::slot("15-question-full-access", Slot::Question)).await;
    let signals = &run.recorded.signals;
    assert_eq!(
        count(signals, |s| matches!(
            s,
            HarnessSignal::Event(HarnessEvent::QuestionAsked { .. })
        )),
        1
    );
    assert_eq!(
        count(signals, |s| matches!(
            s,
            HarnessSignal::Event(HarnessEvent::ApprovalRequested { .. })
        )),
        0
    );
    assert_eq!(settled(signals), [&TurnOutcome::Completed], "{signals:#?}");
}

#[tokio::test]
async fn a_withdrawn_request_cant_be_answered() {
    let run = run(Setup::turn("16-withdrawn", Action::ApproveWithdrawn)).await;
    let signals = &run.recorded.signals;
    let asked = position_of(signals, |signal| {
        matches!(
            signal,
            HarnessSignal::Event(HarnessEvent::ApprovalRequested { request_id, call_id: Some(call), .. })
                if request_id.0 == "perm_1" && call == "toolu_01"
        )
    });
    let withdrawn = position(
        signals,
        &event(HarnessEvent::ApprovalResolved {
            request_id: RequestId("perm_1".into()),
            decision: ApprovalDecision::Cancelled,
        }),
    );
    assert!(asked < withdrawn);
    assert_eq!(settled(signals), [&TurnOutcome::Completed], "{signals:#?}");
    assert_eq!(
        run.recorded.calls,
        [
            format!(
                "respond: {:?}",
                Err::<(), _>(HarnessError::Protocol {
                    message: "Claude Code has no pending request perm_1".into()
                })
            ),
            "steer: Ok(Accepted)".to_owned(),
        ]
    );
    assert!(
        !stdin(&run.log)
            .iter()
            .any(|line| line["response"]["request_id"] == "perm_1"),
        "{:?}",
        run.log
    );
}

fn child_permission(lab: &Lab, behavior: &str) -> PathBuf {
    let mut lines = turn_opening();
    lines.push(
        r#"{"emit": {"type": "control_request", "request_id": "child_permission", "session_id": "sess_child", "parent_tool_use_id": "toolu_agent", "request": {"subtype": "can_use_tool", "tool_name": "Read", "tool_use_id": "child_read", "input": {"file_path": "/home/user/.gitconfig"}}}}"#.to_owned(),
    );
    lines.push(format!(
        r#"{{"expect_stdin": {{"type": "control_response", "response": {{"request_id": "child_permission", "response": {{"behavior": "{behavior}"}}}}}}}}"#
    ));
    lines.extend(turn_closing());
    lab.scenario(&format!("child-permission-{behavior}"), &lines)
}

#[tokio::test]
async fn a_child_permission_decision_reaches_the_cli() {
    for (decision, behavior) in [
        (PermissionDecision::Allow, "allow"),
        (PermissionDecision::Deny { message: None }, "deny"),
    ] {
        let lab = Lab::new();
        let setup = Setup::at(child_permission(&lab, behavior), Action::Approve(decision));
        let run = run_in(&lab, setup).await;
        let signals = &run.recorded.signals;
        position_of(signals, |signal| {
            matches!(
                signal,
                HarnessSignal::Event(HarnessEvent::ApprovalRequested { call_id: Some(call), .. })
                    if call == "child_read"
            )
        });
        let bound: Vec<&HarnessSignal> = signals
            .iter()
            .filter(|s| matches!(s, HarnessSignal::Bound { .. }))
            .collect();
        assert_eq!(
            bound,
            [&HarnessSignal::Bound {
                resume: ResumeRef(SESSION_ID.into()),
                model: Some(MODEL.into()),
                transcript: run_transcript(&run, SESSION_ID),
            }],
            "{behavior}"
        );
        assert_eq!(settled(signals), [&TurnOutcome::Completed], "{behavior}");
    }
}

const ASKED_ALL: &str = "Waiting for answers";

fn child_questions(lab: &Lab, cancelled: Option<&str>, answers: &[(&str, Value)]) -> PathBuf {
    let mut lines = turn_opening();
    for id in ["child_a", "child_b"] {
        lines.push(format!(
            r#"{{"emit": {{"type": "control_request", "request_id": "{id}", "parent_tool_use_id": "agent_{id}", "request": {{"subtype": "can_use_tool", "tool_name": "AskUserQuestion", "input": {{"questions": [{{"question": "Question from {id}", "options": [{{"label": "Proceed"}}]}}]}}}}}}}}"#
        ));
    }
    if let Some(id) = cancelled {
        lines.push(format!(
            r#"{{"emit": {{"type": "control_cancel_request", "request_id": "{id}"}}}}"#
        ));
    }
    lines.push(format!(
        r#"{{"emit": {{"type": "system", "subtype": "status", "message": "{ASKED_ALL}", "session_id": "{SESSION_ID}"}}}}"#
    ));
    for (id, response) in answers {
        let expected = json!({"expect_stdin": {"type": "control_response", "response": {"request_id": id, "response": response}}});
        lines.push(expected.to_string());
    }
    lines.extend(turn_closing());
    lab.scenario(
        &format!("child-questions-{}", cancelled.unwrap_or("none")),
        &lines,
    )
}

fn question_events(signals: &[HarnessSignal]) -> Vec<(&'static str, &str)> {
    signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::QuestionAsked { request_id, .. }) => {
                Some(("asked", request_id.0.as_str()))
            }
            HarnessSignal::Event(HarnessEvent::QuestionResolved { request_id, .. }) => {
                Some(("resolved", request_id.0.as_str()))
            }
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn simultaneous_child_questions_are_asked_one_at_a_time() {
    let lab = Lab::new();
    let allow = json!({"behavior": "allow", "updatedInput": {
        "questions": [{"question": "Question from child_a", "options": [{"label": "Proceed"}]}],
        "answers": {"Question from child_a": "Proceed"},
    }});
    let skip = json!({"behavior": "deny", "message": "User cancelled tool execution."});
    let scenario = child_questions(&lab, None, &[("child_a", allow), ("child_b", skip)]);
    let replies = vec![
        UserQuestionReply::Answered {
            answers: BTreeMap::from([(
                "Question from child_a".to_owned(),
                vec!["Proceed".to_owned()],
            )]),
            custom: BTreeMap::new(),
        },
        UserQuestionReply::Skipped,
    ];
    let signals = run_in(&lab, Setup::at(scenario, Action::Reply(replies)))
        .await
        .recorded
        .signals;
    assert_eq!(
        question_events(&signals),
        [
            ("asked", "child_a"),
            ("resolved", "child_a"),
            ("asked", "child_b"),
            ("resolved", "child_b"),
        ],
        "{signals:#?}"
    );
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
}

#[tokio::test]
async fn a_withdrawn_child_question_leaves_the_other() {
    for (cancelled, remaining) in [("child_a", "child_b"), ("child_b", "child_a")] {
        let lab = Lab::new();
        let skip = json!({"behavior": "deny", "message": "User cancelled tool execution."});
        let scenario = child_questions(&lab, Some(cancelled), &[(remaining, skip)]);
        let action = Action::ReplyOnStatus {
            status: ASKED_ALL.into(),
            request: remaining.into(),
            reply: UserQuestionReply::Skipped,
        };
        let run = run_in(&lab, Setup::at(scenario, action)).await;
        let signals = &run.recorded.signals;
        let expected: &[(&str, &str)] = if cancelled == "child_a" {
            &[
                ("asked", "child_a"),
                ("resolved", "child_a"),
                ("asked", "child_b"),
                ("resolved", "child_b"),
            ]
        } else {
            &[("asked", "child_a"), ("resolved", "child_a")]
        };
        assert_eq!(
            question_events(signals),
            expected,
            "{cancelled}: {signals:#?}"
        );
        assert_eq!(settled(signals), [&TurnOutcome::Completed], "{cancelled}");
        assert!(
            !stdin(&run.log)
                .iter()
                .any(|line| line["response"]["request_id"] == cancelled),
            "{cancelled}: {:?}",
            run.log
        );
    }
}
