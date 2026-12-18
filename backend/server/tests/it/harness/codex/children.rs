use super::*;

#[tokio::test]
async fn subagent_work_becomes_steps() {
    let run = run_turn("17-subagents", Action::Watch).await;
    let signals = &run.recorded.signals;
    let spawn = position_of(signals, |s| {
        matches!(s, HarnessSignal::Event(HarnessEvent::ToolStarted { call_id, title, kind, status, .. })
            if call_id == "collab_1" && title == "Correctness review"
                && kind.as_deref() == Some("agent") && status.as_deref() == Some("in_progress"))
    });
    let model = position_of(signals, |s| {
        matches!(s, HarnessSignal::Event(HarnessEvent::ToolUpdated { call_id, agent_model, .. })
            if call_id == "collab_1" && agent_model.as_deref() == Some("gpt-5.6-sol"))
    });
    let steps: Vec<(&str, AgentStepKind, &str)> = signals
        .iter()
        .filter_map(|s| match s {
            HarnessSignal::Event(HarnessEvent::AgentStep {
                call_id,
                kind,
                text,
                ..
            }) => Some((call_id.as_str(), *kind, text.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(
        steps,
        [
            ("collab_1", AgentStepKind::Tool, "npm test"),
            ("collab_1", AgentStepKind::Message, "No regressions found."),
        ]
    );
    let tasks = position(
        signals,
        &event(HarnessEvent::TasksUpdated {
            key: Some("turn_1".into()),
            explanation: None,
            merge: false,
            authoritative: false,
            provider_session_id: None,
            items: vec![
                TaskItem {
                    id: None,
                    text: "Spawn a reviewer".into(),
                    status: TaskStatus::Completed,
                },
                TaskItem {
                    id: None,
                    text: "Summarize".into(),
                    status: TaskStatus::InProgress,
                },
            ],
        }),
    );
    let done = position_of(signals, |s| {
        matches!(s, HarnessSignal::Event(HarnessEvent::ToolUpdated { call_id, kind, status, detail, .. })
            if call_id == "collab_1" && kind.as_deref() == Some("agent")
                && status.as_deref() == Some("completed") && detail.as_deref() == Some("ok"))
    });
    assert!(
        spawn < model && model < tasks && tasks < done,
        "{signals:#?}"
    );
    assert_eq!(message_text(signals), "The reviewer found nothing.");
    assert!(
        !signals
            .iter()
            .any(|s| matches!(s, HarnessSignal::Event(HarnessEvent::Error { .. }))),
        "{signals:#?}"
    );
    assert_eq!(settled(signals), [&TurnOutcome::Completed]);
}

#[tokio::test]
async fn interrupt_stops_running_child_turns() {
    let run = run_turn("17-subagent-interrupt", Action::InterruptOnFirstText).await;
    assert_eq!(
        sent(&run.log, "turn/interrupt"),
        [
            json!({"threadId": "child", "turnId": "child-turn"}),
            json!({"threadId": THREAD, "turnId": "turn_1"}),
        ]
    );
    assert_eq!(settled(&run.recorded.signals), [&TurnOutcome::Cancelled]);
}

fn native_seen<'a>(
    signals: &'a [HarnessSignal],
    key: &str,
) -> Option<&'a minicode_harness::api::NativeAgentObservation> {
    signals.iter().rev().find_map(|signal| match signal {
        HarnessSignal::NativeAgent(obs) if obs.key == key => Some(obs),
        _ => None,
    })
}

fn native_state(
    signals: &[HarnessSignal],
    key: &str,
) -> Option<minicode_protocol::sessions::NativeExecutionState> {
    native_seen(signals, key).and_then(|obs| obs.execution.as_ref().map(|run| run.state))
}

#[tokio::test]
async fn a_native_stop_and_approval_reach_one_child_after_the_root_turn() {
    use minicode_harness::api::{
        NativeAction, NativeAdmission, NativeAgentOperation, NativeRefusal,
    };
    use minicode_protocol::sessions::{
        NativeControlProfile, NativeExecutionState, NativeInteractionKind,
    };
    let lab = Lab::new();
    let fixture = lab.fixture("turn", &scenario_path("46-native-child-stop"), Start::Fresh);
    let log = fixture.fake_log.clone().unwrap();
    let mut direct = Direct::open(fixture.request).await;
    direct.turn(prompt("delegate")).await;
    let signals = direct
        .until(|signals| {
            native_seen(signals, "child").is_some_and(|obs| !obs.interactions.is_empty())
        })
        .await;
    let child = native_seen(&signals, "child").unwrap().clone();
    let other = native_seen(&signals, "other").unwrap();
    assert_eq!(child.call_id.as_deref(), Some("spawn"));
    assert_eq!(other.call_id.as_deref(), Some("spawn"));
    assert_eq!(child.profile, NativeControlProfile::StopOnly);
    assert_eq!(child.parent_key, None);
    let run = child.execution.clone().unwrap();
    assert_eq!(
        (run.key.as_str(), run.state),
        ("child-turn", NativeExecutionState::Running)
    );
    let asked = &child.interactions[0];
    assert_eq!(asked.kind, NativeInteractionKind::Approval);
    assert!(!signals.iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::ApprovalRequested { .. })
    )));
    direct
        .session
        .respond(
            asked.request_id.clone(),
            InteractionReply::Approval(PermissionDecision::Allow),
        )
        .await
        .unwrap();
    let control = direct
        .session
        .native_agents()
        .expect("Codex controls subagents");
    let op = |execution: &str, action| NativeAgentOperation {
        operation_id: "op-1".into(),
        agent_key: "child".into(),
        execution_key: execution.into(),
        action,
    };
    assert!(matches!(
        control
            .execute(op("child-turn", NativeAction::Steer { text: "hi".into() }))
            .await,
        NativeAdmission::Refused {
            reason: NativeRefusal::Unsupported,
            ..
        }
    ));
    assert!(matches!(
        control.execute(op("old-turn", NativeAction::Stop)).await,
        NativeAdmission::Refused {
            reason: NativeRefusal::Stale,
            ..
        }
    ));
    assert_eq!(
        control.execute(op("child-turn", NativeAction::Stop)).await,
        NativeAdmission::Accepted
    );
    let signals = direct
        .until(|signals| {
            native_state(signals, "child") == Some(NativeExecutionState::Stopped)
                && native_state(signals, "other") == Some(NativeExecutionState::Settled)
        })
        .await;
    assert!(
        native_seen(&signals, "child")
            .unwrap()
            .interactions
            .is_empty()
    );
    let read = scenario::read_log(&log).unwrap();
    assert_eq!(
        sent(&read, "turn/interrupt"),
        [json!({"threadId": "child", "turnId": "child-turn"})]
    );
    direct.close().await;
}

#[tokio::test]
async fn requests_of_a_stopped_child_or_unknown_thread_are_refused_in_the_next_turn() {
    let lab = Lab::new();
    let fixture = lab.fixture(
        "turn",
        &scenario_path("45-stale-child-requests"),
        Start::Fresh,
    );
    let mut direct = Direct::open(fixture.request).await;
    let session = direct.session.clone();
    let first = tokio::spawn(async move { session.submit(prompt("delegate")).await });
    direct
        .until(|signals| {
            signals
                .iter()
                .any(|s| matches!(s, HarnessSignal::Event(HarnessEvent::MessageDelta { .. })))
        })
        .await;
    assert_eq!(first.await.expect("submit"), Admission::Accepted);
    direct.session.interrupt().await.expect("stop");
    direct.until(|signals| settled(signals).len() == 1).await;
    let session = direct.session.clone();
    let full = TurnInput {
        config: config(RuntimeMode::FullAccess),
        ..prompt("again")
    };
    let second = tokio::spawn(async move { session.submit(full).await });
    direct
        .until(|signals| {
            signals
                .iter()
                .any(|s| matches!(s, HarnessSignal::Event(HarnessEvent::QuestionAsked { .. })))
        })
        .await;
    assert_eq!(second.await.expect("submit"), Admission::Accepted);
    direct
        .session
        .respond(
            RequestId("66".into()),
            InteractionReply::Answer(UserQuestionReply::Skipped),
        )
        .await
        .expect("the new child's question");
    let signals = direct.until(|signals| settled(signals).len() == 2).await;
    direct.close().await;
    assert_eq!(
        settled(&signals),
        [&TurnOutcome::Cancelled, &TurnOutcome::Completed]
    );
    assert!(asked(&signals).is_empty(), "{signals:#?}");
    let questions: Vec<_> = signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::QuestionAsked { request_id, .. }) => {
                Some(request_id.0.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(questions, ["66"]);
    let log = scenario::read_log(&lab.path("turn.log")).expect("log");
    for id in [61, 62, 63, 64] {
        let reply = answer(&log, json!(id)).expect("answered");
        assert_eq!(reply["error"]["code"], json!(-32601), "{reply}");
    }
    assert_eq!(
        answer(&log, json!(65)).expect("answered")["result"],
        json!({"decision": "accept"})
    );
    assert_eq!(
        answer(&log, json!(66)).expect("answered")["result"],
        json!({"answers": {}})
    );
}

#[tokio::test]
async fn a_terminal_still_listed_after_stop_is_reported() {
    let lab = Lab::new();
    let fixture = lab.fixture(
        "turn",
        &scenario_path("36-background-terminal-listed"),
        Start::Fresh,
    );
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct.session.submit(prompt("start the dev server")).await,
        Admission::Accepted
    );
    direct
        .until(|signals| signals.contains(&delta("Starting the dev server.")))
        .await;
    assert_eq!(direct.session.interrupt().await, Ok(()));
    let signals = direct
        .until(|signals| {
            signals
                .iter()
                .any(|signal| matches!(signal, HarnessSignal::Exited { .. }))
        })
        .await;
    assert!(
        matches!(settled(&signals).as_slice(), [TurnOutcome::FailedBy { cause:HarnessError::Protocol { message }, .. }] if message.contains("Codex still lists it as running")),
        "{signals:#?}"
    );
    assert!(
        signals
            .iter()
            .any(|signal| matches!(signal, HarnessSignal::Exited { .. })),
        "unconfirmed containment must retire the child"
    );
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).expect("log");
    assert_eq!(
        sent(&log, "thread/backgroundTerminals/terminate"),
        [json!({"threadId": THREAD, "processId": "4242"})]
    );
    assert_eq!(
        sent(&log, "thread/backgroundTerminals/list"),
        [
            json!({"threadId": THREAD}),
            json!({"threadId": THREAD, "cursor": "c2"})
        ]
    );
}

fn last_native<'a>(
    signals: &'a [HarnessSignal],
    key: &str,
) -> Option<&'a minicode_harness::api::NativeAgentObservation> {
    signals.iter().rev().find_map(|signal| match signal {
        HarnessSignal::NativeAgent(observation) if observation.key == key => Some(observation),
        _ => None,
    })
}

fn native_requests(signals: &[HarnessSignal], key: &str) -> Vec<String> {
    last_native(signals, key).map_or_else(Vec::new, |observation| {
        observation
            .interactions
            .iter()
            .map(|interaction| interaction.request_id.0.clone())
            .collect()
    })
}

#[tokio::test]
async fn a_live_childs_requests_outlive_the_root_turn_on_its_record() {
    let lab = Lab::new();
    let fixture = lab.fixture(
        "turn",
        &scenario_path("47-child-requests-outlive-the-root"),
        Start::Fresh,
    );
    let log = fixture.fake_log.clone().unwrap();
    let mut direct = Direct::open(fixture.request).await;
    let signals = direct.turn(prompt("delegate")).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    assert_eq!(native_requests(&signals, "child"), ["7", "8"]);
    assert_eq!(native_requests(&signals, "other"), ["9", "10"]);
    let resolved = |id: &str| {
        event(HarnessEvent::ApprovalResolved {
            request_id: RequestId(id.into()),
            decision: ApprovalDecision::Cancelled,
        })
    };
    for id in ["7", "9", "10", "11"] {
        assert!(signals.contains(&resolved(id)), "{id}: {signals:#?}");
    }
    assert!(
        signals.contains(&event(HarnessEvent::QuestionResolved {
            request_id: RequestId("8".into()),
            decision: QuestionDecision::Cancelled,
        })),
        "{signals:#?}"
    );
    assert!(
        direct
            .session
            .respond(
                RequestId("11".into()),
                InteractionReply::Approval(PermissionDecision::Allow),
            )
            .await
            .is_err(),
        "a root request ends with its turn"
    );
    direct
        .session
        .respond(
            RequestId("7".into()),
            InteractionReply::Approval(PermissionDecision::Allow),
        )
        .await
        .expect("the child's approval");
    direct
        .session
        .respond(
            RequestId("8".into()),
            InteractionReply::Answer(UserQuestionReply::Skipped),
        )
        .await
        .expect("the child's question");
    let signals = direct
        .until(|signals| native_requests(signals, "other") == ["10"])
        .await;
    assert!(native_requests(&signals, "child").is_empty());
    direct.close().await;
    let read = scenario::read_log(&log).expect("log");
    assert_eq!(
        answer(&read, json!(7)),
        Some(json!({"id": 7, "result": {"decision": "accept"}}))
    );
    assert!(answer(&read, json!(8)).is_some(), "{read:?}");
    assert!(answer(&read, json!(11)).is_none(), "{read:?}");
}
