use super::*;

#[tokio::test]
async fn a_permission_request_reaches_the_user() {
    let action = Action::Approve(PermissionDecision::Allow);
    let run = run(Setup::turn("09-permission-allowed-child").action(action)).await;
    let asked: Vec<(&str, Option<&str>, &str)> = events(&run.recorded.signals)
        .into_iter()
        .filter_map(|event| match event {
            HarnessEvent::ApprovalRequested {
                request_id,
                call_id,
                title,
                ..
            } => Some((request_id.0.as_str(), call_id.as_deref(), title.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(
        asked,
        [("per_allow", Some("ses_child:call_shell"), "echo FIRST")]
    );
    assert_eq!(run.recorded.calls, ["respond: Ok(())"]);
}

#[tokio::test]
async fn a_shell_permission_uses_source_input_or_all_patterns_without_metadata() {
    for input_first in [true, false] {
        let direct = Direct::new();
        let source = direct.lab.scenario("09-permission-allowed-child");
        let mut steps: Vec<Value> = std::fs::read_to_string(&source)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let at = steps
            .iter()
            .position(|step| {
                step.pointer("/sse_emit/type").and_then(Value::as_str) == Some("permission.asked")
            })
            .unwrap();
        let command = "  find /work -name '*.md' -delete\necho finished\n";
        steps[at]["sse_emit"]["data"]["resources"] =
            json!(["find /work -name '*.md' -delete", "echo fallback"]);
        assert!(steps[at]["sse_emit"]["data"].get("metadata").is_none());
        if input_first {
            steps.insert(at, json!({"sse_emit":{"type":"session.tool.called","data":{
                "sessionID":"ses_child","id":"call_shell","name":"shell","input":{"command":command}
            }}}));
        }
        std::fs::write(
            &source,
            steps
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
        let opened = open(direct.lab.request("direct", &source, model(), Start::Fresh))
            .await
            .unwrap();
        let mut seen = collect(opened.signals);
        let session = opened.session;
        assert_eq!(
            session.submit(prompt("contract turn")).await,
            Admission::Accepted
        );
        let (request, _, _) = approval(&mut seen).await;
        let signals = seen.borrow().clone();
        let expected = if input_first {
            command
        } else {
            "find /work -name '*.md' -delete\necho fallback"
        };
        let preview = events(&signals)
            .into_iter()
            .find_map(|event| match event {
                HarnessEvent::ApprovalRequested { preview, .. } => preview.as_ref(),
                _ => None,
            })
            .unwrap();
        assert_eq!(preview.command.as_deref(), Some(expected));
        assert!(events(&signals).into_iter().all(|event| {
            match event {
                HarnessEvent::ToolStarted { preview, .. }
                | HarnessEvent::ToolUpdated { preview, .. } => preview
                    .as_ref()
                    .is_none_or(|preview| preview.command.is_none()),
                _ => true,
            }
        }));
        session
            .respond(
                request,
                InteractionReply::Approval(PermissionDecision::Allow),
            )
            .await
            .unwrap();
        assert_eq!(
            settled(&wait_for(&mut seen, is_settled).await),
            [&TurnOutcome::Completed]
        );
        session.close().await;
    }
}

#[tokio::test]
async fn a_denial_reaches_opencode() {
    let deny = PermissionDecision::Deny { message: None };
    let run = run(Setup::turn("10-permission-denied").action(Action::Approve(deny))).await;
    assert_eq!(run.recorded.calls, ["respond: Ok(())"]);
    assert_eq!(settled(&run.recorded.signals), [&TurnOutcome::Completed]);
}

#[tokio::test]
async fn full_access_answers_once_without_asking() {
    let config = TurnConfig {
        runtime_mode: RuntimeMode::FullAccess,
        ..model()
    };
    let run = run(Setup::turn("11-full-access-denies").config(config)).await;
    assert!(
        !events(&run.recorded.signals)
            .iter()
            .any(|event| matches!(event, HarnessEvent::ApprovalRequested { .. })),
        "{:#?}",
        run.recorded.signals
    );
}

#[tokio::test]
async fn questions_are_answered_with_the_forms_values() {
    let action = Action::Reply(UserQuestionReply::Answered {
        answers: BTreeMap::from([
            ("color".to_owned(), vec!["red".to_owned()]),
            ("checks".to_owned(), vec!["security".to_owned()]),
        ]),
        custom: BTreeMap::from([("notes".to_owned(), "Review\nsecurity".to_owned())]),
    });
    let run = run(Setup::turn("13-question-answered").action(action)).await;
    assert_eq!(run.recorded.calls, ["respond: Ok(())"]);
    let shown = events(&run.recorded.signals);
    let asked = shown
        .iter()
        .filter(|event| matches!(event, HarnessEvent::QuestionAsked { .. }))
        .count();
    assert_eq!(asked, 1);
    assert!(
        shown.contains(&&HarnessEvent::Error {
            message:
                "OpenCode asked for an unsupported external form field. The question was declined."
                    .into(),
            continues: true,
            auth_required: false,
            unavailable: None,
        }),
        "{shown:#?}"
    );
}

async fn approval(
    seen: &mut watch::Receiver<Vec<HarnessSignal>>,
) -> (RequestId, Option<String>, String) {
    let signals = wait_for(seen, |signal| {
        matches!(
            signal,
            HarnessSignal::Event(HarnessEvent::ApprovalRequested { .. })
        )
    })
    .await;
    events(&signals)
        .into_iter()
        .find_map(|event| match event {
            HarnessEvent::ApprovalRequested {
                request_id,
                call_id,
                title,
                ..
            } => Some((request_id.clone(), call_id.clone(), title.clone())),
            _ => None,
        })
        .expect("an approval")
}

#[tokio::test]
async fn a_failed_reply_ends_the_turn_visibly() {
    let direct = Direct::new();
    let opened = open(direct.request("30-reply-fails", model(), Start::Fresh))
        .await
        .expect("open");
    let mut seen = collect(opened.signals);
    let session = opened.session;
    assert_eq!(
        session.submit(prompt("contract turn")).await,
        Admission::Accepted
    );
    let (request, call, _) = approval(&mut seen).await;
    assert_eq!(call.as_deref(), Some("session_child:call_permission_child"));
    let replied = session
        .respond(
            request,
            InteractionReply::Approval(PermissionDecision::Allow),
        )
        .await;
    assert!(
        matches!(replied, Err(HarnessError::Protocol { .. })),
        "{replied:?}"
    );
    let signals = wait_for(&mut seen, is_settled).await;
    assert_eq!(
        failure(&signals),
        "Could not route OpenCode event: Permission reply failed"
    );
    session.close().await;
}

#[tokio::test]
async fn a_childs_unseen_ancestry_is_looked_up() {
    let direct = Direct::new();
    let opened = open(direct.request("31-ancestry-lookup", model(), Start::Fresh))
        .await
        .expect("open");
    let mut seen = collect(opened.signals);
    let session = opened.session;
    assert_eq!(
        session.submit(prompt("contract turn")).await,
        Admission::Accepted
    );
    let (_, call, title) = approval(&mut seen).await;
    assert_eq!(
        call.as_deref(),
        Some("session_grandchild:call_permission_child")
    );
    assert!(title.contains("/home/user"), "{title}");
    assert_eq!(session.interrupt().await, Ok(()));
    let signals = wait_for(&mut seen, is_settled).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Cancelled]);
    let log = loop {
        let log = direct.log();
        if requests(&log)
            .iter()
            .any(|request| request.path == ABORT_PATH)
        {
            break log;
        }
        tokio::task::yield_now().await;
    };
    assert!(requests(&log).iter().any(|request| request.path
        == "/api/session/session_grandchild/permission/permission_child/reply"));
    session.close().await;
}

#[tokio::test]
async fn a_failed_lookup_ends_the_turn_visibly() {
    let direct = Direct::new();
    let opened = open(direct.request("32-ancestry-fails", model(), Start::Fresh))
        .await
        .expect("open");
    let mut seen = collect(opened.signals);
    let session = opened.session;
    assert_eq!(
        session.submit(prompt("contract turn")).await,
        Admission::Accepted
    );
    let signals = wait_for(&mut seen, is_settled).await;
    assert_eq!(
        failure(&signals),
        "Could not route OpenCode event: Session lookup failed"
    );
    assert!(
        !events(&signals)
            .iter()
            .any(|event| matches!(event, HarnessEvent::ApprovalRequested { .. }))
    );
    session.close().await;
}
