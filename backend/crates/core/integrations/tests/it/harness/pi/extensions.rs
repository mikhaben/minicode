use super::*;

#[tokio::test]
async fn extension_dialogs_become_approvals_questions_and_statuses() {
    let lab = Lab::new();
    let mut run = open(&lab, "turn", &scenario_path("ui"), config()).await;
    assert_eq!(run.submit(input("go", config())).await, Admission::Accepted);
    let asked = |id: &'static str| {
        move |signals: &[HarnessSignal]| {
            events(signals).iter().any(|event| match event {
                HarnessEvent::ApprovalRequested { request_id, .. }
                | HarnessEvent::QuestionAsked { request_id, .. } => request_id.0 == id,
                _ => false,
            })
        }
    };
    let signals = run.until("c1", asked("c1")).await;
    assert!(
        events(&signals).contains(&&HarnessEvent::ApprovalRequested {
            request_id: RequestId("c1".into()),
            title: "Allow bash? — rm -rf build".into(),
            kind: Some("other".into()),
            call_id: None,
            preview: None,
        })
    );
    run.session
        .respond(
            RequestId("c1".into()),
            InteractionReply::Approval(PermissionDecision::Allow),
        )
        .await
        .expect("answered");
    run.until("c2", asked("c2")).await;
    run.session
        .respond(
            RequestId("c2".into()),
            InteractionReply::Approval(PermissionDecision::Deny { message: None }),
        )
        .await
        .expect("answered");
    let signals = run.until("s1", asked("s1")).await;
    let labels: Vec<String> = events(&signals)
        .iter()
        .find_map(|event| match event {
            HarnessEvent::QuestionAsked { questions, .. } if questions[0].id == "s1" => Some(
                questions[0]
                    .options
                    .iter()
                    .map(|option| option.label.clone())
                    .collect(),
            ),
            _ => None,
        })
        .expect("the select");
    assert_eq!(labels, ["first", "second"]);
    let chosen = UserQuestionReply::Answered {
        answers: BTreeMap::from([("s1".to_owned(), vec!["1".to_owned()])]),
        custom: BTreeMap::from([("s1".to_owned(), "ignored".to_owned())]),
    };
    run.session
        .respond(RequestId("s1".into()), InteractionReply::Answer(chosen))
        .await
        .expect("answered");
    run.until("e1", asked("e1")).await;
    let written = UserQuestionReply::Answered {
        answers: BTreeMap::from([("e1".to_owned(), vec!["0".to_owned()])]),
        custom: BTreeMap::from([("e1".to_owned(), "Review\nsecurity".to_owned())]),
    };
    run.session
        .respond(RequestId("e1".into()), InteractionReply::Answer(written))
        .await
        .expect("answered");
    let signals = run.settled(1).await;
    assert_eq!(outcomes(&signals), [&completed()]);
    assert_eq!(statuses(&signals), ["Plugin ready"], "{signals:?}");
    for (id, decision) in [
        ("c1", ApprovalDecision::Allow),
        ("c2", ApprovalDecision::Deny),
    ] {
        assert!(events(&signals).contains(&&HarnessEvent::ApprovalResolved {
            request_id: RequestId(id.into()),
            decision,
        }));
    }
    for id in ["s1", "e1"] {
        assert!(events(&signals).contains(&&HarnessEvent::QuestionResolved {
            request_id: RequestId(id.into()),
            decision: QuestionDecision::Answered,
        }));
    }
    run.close().await;
}

#[tokio::test]
async fn tools_subagents_and_task_lists() {
    let lab = Lab::new();
    let mut run = open(&lab, "turn", &scenario_path("tools"), config()).await;
    assert_eq!(run.submit(input("go", config())).await, Admission::Accepted);
    let signals = run.settled(1).await;
    let shell: Vec<(Option<&str>, Option<&str>)> = events(&signals)
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::ToolStarted {
                call_id,
                status,
                title,
                ..
            } if call_id == "sh" => Some((status.as_deref(), Some(title.as_str()))),
            HarnessEvent::ToolUpdated {
                call_id,
                status,
                detail,
                ..
            } if call_id == "sh" => Some((status.as_deref(), detail.as_deref())),
            _ => None,
        })
        .collect();
    assert_eq!(
        shell,
        [
            (Some("pending"), Some("Shell")),
            (Some("pending"), Some("bash: make")),
            (Some("pending"), Some("bash: make")),
            (Some("running"), None),
            (Some("running"), Some("building")),
            (Some("completed"), Some("built")),
        ]
    );
    assert!(events(&signals).iter().any(|event| matches!(
        event,
        HarnessEvent::AgentStep { call_id, kind: AgentStepKind::Message, text, .. }
            if call_id == "spawn" && text == "Reading auth"
    )));
    let lists: Vec<Vec<(&str, TaskStatus)>> = events(&signals)
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::TasksUpdated { items, .. } => Some(
                items
                    .iter()
                    .map(|item| (item.text.as_str(), item.status))
                    .collect(),
            ),
            _ => None,
        })
        .collect();
    assert_eq!(
        lists,
        [vec![
            ("Write tests", TaskStatus::InProgress),
            ("Ship", TaskStatus::Pending)
        ]]
    );
    run.close().await;
}
