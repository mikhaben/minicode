use super::*;

async fn repro_native_terminal(aborted: Option<bool>) -> Vec<HarnessSignal> {
    let lab = Lab::new();
    let mut lines = state_lines("pi-s1", MODEL, "medium").to_vec();
    lines.extend([
        json!({"expect_stdin":{"type":"prompt","message":"go"}}).to_string(),
        json!({"respond":{"type":"response","id":"$id","command":"prompt","success":true,"data":{"disposition":"started"}}}).to_string(),
        json!({"emit":{"type":"agent_start"}}).to_string(),
        json!({"emit":{"type":"message_end","message":{"role":"assistant","content":[],"stopReason":if aborted == Some(true) { "aborted" } else { "stop" }}}}).to_string(),
        json!({"emit":{"type":"agent_end","willRetry":false}}).to_string(),
        json!({"expect_stdin":{"type":"get_state"}}).to_string(),
        json!({"respond":{"type":"response","id":"$id","command":"get_state","success":true,"data":{"isStreaming":true,"isCompacting":false,"pendingMessageCount":0}}}).to_string(),
    ]);
    let mut settled = json!({"emit":{"type":"agent_settled"}});
    if let Some(aborted) = aborted {
        settled["emit"]["aborted"] = json!(aborted);
    }
    lines.extend([
        settled.to_string(),
        json!({"expect_stdin":{"type":"get_state"}}).to_string(),
        json!({"respond":{"type":"response","id":"$id","command":"get_state","success":true,"data":{"isStreaming":false,"isCompacting":false,"pendingMessageCount":0}}}).to_string(),
        json!({"expect_stdin":{"type":"get_session_stats"}}).to_string(),
        json!({"respond":{"type":"response","id":"$id","command":"get_session_stats","success":true,"data":{}}}).to_string(),
    ]);
    let scenario = lab.scenario("repro-native-terminal", &lines);
    let mut run = open(&lab, "turn", &scenario, config()).await;
    assert_eq!(run.submit(input("go", config())).await, Admission::Accepted);
    run.settled(1).await;
    let signals = run.close().await;
    assert!(
        !lab.stdin("turn").iter().any(|line| line["type"] == "abort"),
        "native cancellation must not depend on a host Stop"
    );
    signals
}

#[tokio::test]
async fn repro_f1_native_abort_is_cancelled() {
    let signals = repro_native_terminal(Some(true)).await;
    assert_eq!(outcomes(&signals), [&TurnOutcome::Cancelled]);
}

#[tokio::test]
async fn repro_f1_normal_terminal_flags_complete() {
    for aborted in [Some(false), None] {
        let signals = repro_native_terminal(aborted).await;
        assert_eq!(outcomes(&signals), [&TurnOutcome::Completed], "{aborted:?}");
    }
}

#[tokio::test]
async fn repro_f3_uncorrelated_parallel_confirms_preserve_text_and_reply_identity() {
    let lab = Lab::new();
    let mut lines = state_lines("pi-s1", MODEL, "medium").to_vec();
    lines.extend([
        json!({"expect_stdin":{"type":"prompt","message":"go"}}).to_string(),
        json!({"respond":{"type":"response","id":"$id","command":"prompt","success":true,"data":{"disposition":"started"}}}).to_string(),
        json!({"emit":{"type":"tool_execution_start","toolCallId":"call-a","toolName":"remove_artifact","args":{"path":"synthetic-output"}}}).to_string(),
        json!({"emit":{"type":"tool_execution_start","toolCallId":"call-b","toolName":"inspect_cache","args":{"path":"synthetic-cache"}}}).to_string(),
        json!({"emit":{"type":"extension_ui_request","id":"confirm-a","method":"confirm","title":"Allow removal?","message":"remove synthetic output"}}).to_string(),
        json!({"emit":{"type":"extension_ui_request","id":"confirm-b","method":"confirm","title":"Allow inspection?","message":"inspect synthetic cache"}}).to_string(),
        json!({"expect_stdin":{"type":"extension_ui_response","id":"confirm-b","confirmed":false}}).to_string(),
        json!({"expect_stdin":{"type":"extension_ui_response","id":"confirm-a","confirmed":true}}).to_string(),
        json!({"emit":{"type":"tool_execution_end","toolCallId":"call-a","toolName":"remove_artifact","result":{"content":[]},"isError":false}}).to_string(),
        json!({"emit":{"type":"tool_execution_end","toolCallId":"call-b","toolName":"inspect_cache","result":{"content":[]},"isError":false}}).to_string(),
        json!({"emit":{"type":"agent_settled","aborted":false}}).to_string(),
        json!({"expect_stdin":{"type":"get_state"}}).to_string(),
        json!({"respond":{"type":"response","id":"$id","command":"get_state","success":true,"data":{"isStreaming":false,"isCompacting":false,"pendingMessageCount":0}}}).to_string(),
        json!({"expect_stdin":{"type":"get_session_stats"}}).to_string(),
        json!({"respond":{"type":"response","id":"$id","command":"get_session_stats","success":true,"data":{}}}).to_string(),
    ]);
    let scenario = lab.scenario("repro-parallel-confirms", &lines);
    let mut run = open(&lab, "turn", &scenario, full_access()).await;
    assert_eq!(
        run.submit(input("go", full_access())).await,
        Admission::Accepted
    );
    run.until("both independent dialogs", |signals| {
        events(signals)
            .iter()
            .filter(|event| matches!(event, HarnessEvent::ApprovalRequested { .. }))
            .count()
            == 2
    })
    .await;
    for (id, decision) in [
        ("confirm-b", PermissionDecision::Deny { message: None }),
        ("confirm-a", PermissionDecision::Allow),
    ] {
        run.session
            .respond(RequestId(id.into()), InteractionReply::Approval(decision))
            .await
            .expect("independent response");
    }
    run.settled(1).await;
    let signals = run.close().await;
    let replies: Vec<_> = lab
        .stdin("turn")
        .into_iter()
        .filter(|line| line["type"] == "extension_ui_response")
        .collect();
    assert_eq!(
        replies,
        [
            json!({"type":"extension_ui_response","id":"confirm-b","confirmed":false}),
            json!({"type":"extension_ui_response","id":"confirm-a","confirmed":true}),
        ]
    );
    assert_eq!(outcomes(&signals), [&TurnOutcome::Completed]);
    let approvals: Vec<_> = events(&signals)
        .into_iter()
        .filter_map(|event| match event {
            HarnessEvent::ApprovalRequested {
                request_id,
                title,
                call_id,
                ..
            } => Some((request_id.0.clone(), title.clone(), call_id.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        approvals,
        [
            (
                "confirm-a".into(),
                "Allow removal? — remove synthetic output".into(),
                None
            ),
            (
                "confirm-b".into(),
                "Allow inspection? — inspect synthetic cache".into(),
                None
            ),
        ]
    );
}

#[tokio::test]
async fn pi_stop_disposes_a_process_that_can_retain_native_steering() {
    let lab = Lab::new();
    let mut lines = state_lines("pi-s1", MODEL, "medium").to_vec();
    lines.extend([
        json!({"expect_stdin":{"type":"prompt"}}).to_string(),
        json!({"respond":{"type":"response","id":"$id","command":"prompt","success":true,"data":{"disposition":"started"}}}).to_string(),
        json!({"expect_stdin":{"type":"prompt","streamingBehavior":"steer","message":"S"}}).to_string(),
        json!({"respond":{"type":"response","id":"$id","command":"prompt","success":true,"data":{"disposition":"queued"}}}).to_string(),
        json!({"expect_stdin":{"type":"abort"}}).to_string(),
        json!({"respond":{"type":"response","id":"$id","command":"abort","success":true}}).to_string(),
    ]);
    let scenario = lab.scenario("stop-custody", &lines);
    let run = open(&lab, "turn", &scenario, config()).await;
    assert_eq!(run.submit(input("A", config())).await, Admission::Accepted);
    assert_eq!(
        run.session
            .steer(SteerInput {
                text: "S".into(),
                attachments: vec![]
            })
            .await
            .unwrap(),
        Admission::Accepted
    );
    run.session.interrupt().await.unwrap();
    assert!(
        !process_alive(run.process.pid).await.unwrap(),
        "Stop left Pi's native queue alive for the next prompt"
    );
    run.close().await;
}

#[tokio::test]
async fn a_wedged_idle_confirmation_ends_the_process_and_fails_the_turn() {
    let lab = Lab::new();
    let mut lines = state_lines("pi-s1", MODEL, "medium").to_vec();
    lines.extend([
        json!({"expect_stdin":{"type":"prompt"}}).to_string(),
        json!({"respond":{"type":"response","id":"$id","command":"prompt","success":true,"data":{"disposition":"started"}}}).to_string(),
        json!({"emit":{"type":"agent_end","willRetry":false}}).to_string(),
    ]);
    for _ in 0..3 {
        lines.extend([
            json!({"expect_stdin":{"type":"get_state"}}).to_string(),
            json!({"respond":{"type":"response","id":"$id","command":"get_state","success":false,"error":"wedged"}}).to_string(),
        ]);
    }
    lines.push(json!({"expect_stdin":{"type":"never"}}).to_string());
    let scenario = lab.scenario("wedged", &lines);
    let mut run = open(&lab, "turn", &scenario, config()).await;
    assert_eq!(run.submit(input("A", config())).await, Admission::Accepted);
    let signals = run.settled(1).await;
    assert!(
        matches!(outcomes(&signals)[0], TurnOutcome::FailedBy { message, .. }
            if message.contains("get_state")),
        "{signals:?}"
    );
    run.until("the process ended", |signals| {
        signals
            .iter()
            .any(|signal| matches!(signal, HarnessSignal::Exited { .. }))
    })
    .await;
    assert!(!process_alive(run.process.pid).await.unwrap());
    run.close().await;
}

#[tokio::test]
async fn pi_stop_contains_refused_or_unacknowledged_abort_and_input() {
    for (acknowledge_input, acknowledge_abort) in [(true, false), (false, true)] {
        let lab = Lab::new();
        let mut lines = state_lines("pi-s1", MODEL, "medium").to_vec();
        lines.extend([
            json!({"expect_stdin":{"type":"prompt"}}).to_string(),
            json!({"respond":{"type":"response","id":"$id","command":"prompt","success":true,"data":{"disposition":"started"}}}).to_string(),
            json!({"expect_stdin":{"type":"prompt","streamingBehavior":"steer"}}).to_string(),
        ]);
        if acknowledge_input {
            lines.push(json!({"respond":{"type":"response","id":"$id","command":"prompt","success":true,"data":{"disposition":"queued"}}}).to_string());
        }
        lines.push(json!({"expect_stdin":{"type":"abort"}}).to_string());
        if acknowledge_abort {
            lines.push(json!({"respond":{"type":"response","id":"$id","command":"abort","success":false,"error":"abort refused"}}).to_string());
        }
        let scenario = lab.scenario("uncertain-stop", &lines);
        let run = open(&lab, "turn", &scenario, config()).await;
        assert_eq!(run.submit(input("A", config())).await, Admission::Accepted);
        let written = run
            .session
            .safe_input(
                "host-id".into(),
                SteerInput {
                    text: "S".into(),
                    attachments: vec![],
                },
            )
            .await;
        assert_eq!(
            matches!(written, minicode_harness::api::InputWrite::Written),
            acknowledge_input
        );
        if !acknowledge_input {
            assert!(matches!(
                written,
                minicode_harness::api::InputWrite::Unknown { .. }
            ));
        }
        run.session.interrupt().await.unwrap();
        assert!(!process_alive(run.process.pid).await.unwrap());
        assert!(matches!(
            run.session
                .steer(SteerInput {
                    text: "N".into(),
                    attachments: vec![]
                })
                .await,
            Ok(Admission::Rejected { .. })
        ));
        run.close().await;
    }
}

#[tokio::test]
async fn pi_safe_input_distinguishes_explicit_native_refusal_from_uncertainty() {
    let lab = Lab::new();
    let mut lines = state_lines("pi-s1", MODEL, "medium").to_vec();
    lines.extend([
        json!({"expect_stdin":{"type":"prompt"}}).to_string(),
        json!({"respond":{"type":"response","id":"$id","command":"prompt","success":true,"data":{"disposition":"started"}}}).to_string(),
        json!({"expect_stdin":{"type":"prompt","streamingBehavior":"steer"}}).to_string(),
        json!({"respond":{"type":"response","id":"$id","command":"prompt","success":false,"error":"input refused"}}).to_string(),
        json!({"expect_stdin":{"type":"abort"}}).to_string(),
        json!({"respond":{"type":"response","id":"$id","command":"abort","success":true}}).to_string(),
    ]);
    let scenario = lab.scenario("refused-input", &lines);
    let run = open(&lab, "turn", &scenario, config()).await;
    assert_eq!(run.submit(input("A", config())).await, Admission::Accepted);
    assert_eq!(
        run.session
            .safe_input(
                "host-id".into(),
                SteerInput {
                    text: "S".into(),
                    attachments: vec![]
                }
            )
            .await,
        minicode_harness::api::InputWrite::Refused {
            reason: "input refused".into()
        }
    );
    run.session.interrupt().await.unwrap();
    let signals = run.close().await;
    assert!(
        !signals
            .iter()
            .any(|s| matches!(s, HarnessSignal::InputLifecycle { .. }))
    );
}

#[tokio::test]
async fn pi_stop_serializes_in_flight_admission_and_rejects_later_steers() {
    let lab = Lab::new();
    let mut lines = state_lines("pi-s1", MODEL, "medium").to_vec();
    lines.extend([
        json!({"expect_stdin":{"type":"prompt"}}).to_string(),
        json!({"respond":{"type":"response","id":"$id","command":"prompt","success":true,"data":{"disposition":"started"}}}).to_string(),
        json!({"expect_stdin":{"type":"prompt","streamingBehavior":"steer"}}).to_string(),
        json!({"pause":"pi.admission"}).to_string(),
        json!({"respond":{"type":"response","id":"$id","command":"prompt","success":true,"data":{"disposition":"queued"}}}).to_string(),
        json!({"expect_stdin":{"type":"abort"}}).to_string(),
        json!({"respond":{"type":"response","id":"$id","command":"abort","success":true}}).to_string(),
    ]);
    let scenario = lab.scenario("admission-stop", &lines);
    let mut request = lab.request("turn", &scenario, config());
    request
        .env
        .0
        .insert("MINICODE_TEST_PAUSE".into(), "pi.admission".into());
    let run = Run::open(&*harness(), request).await;
    assert_eq!(run.submit(input("A", config())).await, Admission::Accepted);
    let session = run.session.clone();
    let admission = tokio::spawn(async move {
        session
            .safe_input(
                "host-id".into(),
                SteerInput {
                    text: "S".into(),
                    attachments: vec![],
                },
            )
            .await
    });
    let reached = lab.path("pause/pi.admission.reached");
    tokio::task::spawn_blocking(move || crate::support::daemon::wait_for_file(&reached))
        .await
        .unwrap();
    let release = async {
        std::fs::write(lab.path("pause/pi.admission.release"), b"").unwrap();
    };
    let (stopped, later, ()) = tokio::join!(
        run.session.interrupt(),
        run.session.steer(SteerInput {
            text: "later".into(),
            attachments: vec![]
        }),
        release,
    );
    stopped.unwrap();
    assert!(matches!(
        admission.await.unwrap(),
        minicode_harness::api::InputWrite::Written
    ));
    assert!(matches!(later, Ok(Admission::Rejected { .. })));
    assert!(!process_alive(run.process.pid).await.unwrap());
    assert_eq!(
        lab.stdin("turn")
            .iter()
            .filter(|l| l["streamingBehavior"] == "steer")
            .count(),
        1
    );
    let signals = run.close().await;
    assert!(signals.iter().any(|signal|matches!(signal,HarnessSignal::InputLifecycle {id,state} if id=="host-id" && state=="admitted")));
}

#[tokio::test]
async fn a_native_stop_ends_one_background_run() {
    use minicode_harness::api::{
        NativeAction, NativeAdmission, NativeAgentOperation, NativeRefusal,
    };
    use minicode_protocol::sessions::{NativeControlProfile, NativeExecutionState};
    let native = |signals: &[HarnessSignal]| {
        signals.iter().rev().find_map(|signal| match signal {
            HarnessSignal::NativeAgent(observation) => Some(observation.clone()),
            _ => None,
        })
    };
    let lab = Lab::new();
    let mut run = open(&lab, "turn", &scenario_path("native-stop"), config()).await;
    assert_eq!(
        run.submit(input("Fix it in the background", config()))
            .await,
        Admission::Accepted
    );
    let signals = run.settled(1).await;
    let launched = native(&signals).expect("the run's record");
    assert_eq!(launched.key, "run-1");
    assert_eq!(launched.call_id.as_deref(), Some("spawn"));
    assert_eq!(launched.profile, NativeControlProfile::StopOnly);
    assert_eq!(
        launched.execution.map(|execution| execution.state),
        Some(NativeExecutionState::Running)
    );
    let control = run
        .session
        .native_agents()
        .expect("Pi controls background runs");
    let op = |execution: &str, action| NativeAgentOperation {
        operation_id: "op-1".into(),
        agent_key: "run-1".into(),
        execution_key: execution.into(),
        action,
    };
    assert!(matches!(
        control
            .execute(op("run-1", NativeAction::Steer { text: "hi".into() }))
            .await,
        NativeAdmission::Refused {
            reason: NativeRefusal::Unsupported,
            ..
        }
    ));
    assert!(matches!(
        control.execute(op("run-0", NativeAction::Stop)).await,
        NativeAdmission::Refused {
            reason: NativeRefusal::Stale,
            ..
        }
    ));
    assert_eq!(
        control.execute(op("run-1", NativeAction::Stop)).await,
        NativeAdmission::Accepted
    );
    let signals = run
        .until("the run stopped", |signals| {
            native(signals).and_then(|observation| observation.execution.map(|run| run.state))
                == Some(NativeExecutionState::Stopped)
        })
        .await;
    assert!(
        !signals
            .iter()
            .any(|signal| matches!(signal, HarnessSignal::Exited { .. })),
        "{signals:?}"
    );
    run.close().await;
}

#[tokio::test]
async fn a_stop_that_leaves_compaction_running_ends_the_process() {
    let lab = Lab::new();
    let mut run = open(&lab, "turn", &scenario_path("compaction-stuck"), config()).await;
    assert_eq!(run.submit(input("go", config())).await, Admission::Accepted);
    run.until("the compaction", |signals| {
        statuses(signals).contains(&"Compacting context…")
    })
    .await;
    run.session.interrupt().await.expect("interrupted");
    let signals = run
        .until("the process ended", |signals| {
            signals
                .iter()
                .any(|signal| matches!(signal, HarnessSignal::Exited { .. }))
        })
        .await;
    assert_eq!(outcomes(&signals), [&TurnOutcome::Cancelled]);
    assert!(
        !process_alive(run.process.pid).await.expect("ps"),
        "the guard outlived the stop"
    );
}

#[tokio::test]
async fn a_stop_whose_abort_ends_compaction_also_disposes_native_queues() {
    let lab = Lab::new();
    let mut run = open(&lab, "turn", &scenario_path("compaction-aborted"), config()).await;
    assert_eq!(run.submit(input("go", config())).await, Admission::Accepted);
    run.until("the compaction", |signals| {
        statuses(signals).contains(&"Compacting context…")
    })
    .await;
    run.session.interrupt().await.expect("interrupted");
    let signals = run.settled(1).await;
    assert_eq!(outcomes(&signals), [&TurnOutcome::Cancelled]);
    assert!(!process_alive(run.process.pid).await.expect("ps"));
    let signals = run.close().await;
    assert!(matches!(signals.last(), Some(HarnessSignal::Exited { .. })));
}

#[tokio::test]
async fn a_stop_aborts_an_asked_compaction_and_disposes_native_queues() {
    let lab = Lab::new();
    let mut run = open(&lab, "turn", &scenario_path("compact-aborted"), config()).await;
    let compact = SessionControl::Compact {
        config: config(),
        instructions: None,
        objectives: None,
    };
    assert_eq!(
        run.session.control(compact).await,
        Ok(ControlOutcome::Compaction(Admission::Accepted))
    );
    run.session.interrupt().await.expect("interrupted");
    let signals = run.settled(1).await;
    assert_eq!(outcomes(&signals), [&TurnOutcome::Cancelled]);
    assert!(!process_alive(run.process.pid).await.expect("ps"));
    run.close().await;
}

#[tokio::test]
async fn a_stop_refuses_waiting_dialogs_then_aborts() {
    let lab = Lab::new();
    let mut run = open(&lab, "turn", &scenario_path("interrupt-pending"), config()).await;
    assert_eq!(run.submit(input("go", config())).await, Admission::Accepted);
    run.until("both dialogs", |signals| {
        events(signals)
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    HarnessEvent::QuestionAsked { .. } | HarnessEvent::ApprovalRequested { .. }
                )
            })
            .count()
            == 2
    })
    .await;
    run.session.interrupt().await.expect("interrupted");
    let signals = run.settled(1).await;
    assert_eq!(outcomes(&signals), [&TurnOutcome::Cancelled]);
    assert!(!text(&signals).contains("after the stop"));
    assert!(events(&signals).contains(&&HarnessEvent::ApprovalResolved {
        request_id: RequestId("c1".into()),
        decision: ApprovalDecision::Cancelled,
    }));
    assert!(events(&signals).contains(&&HarnessEvent::QuestionResolved {
        request_id: RequestId("q1".into()),
        decision: QuestionDecision::Skipped,
    }));
    run.close().await;
    let answers: Vec<Value> = lab
        .stdin("turn")
        .into_iter()
        .filter(|line| line["type"] == "extension_ui_response")
        .collect();
    assert!(
        answers.contains(&json!({"type": "extension_ui_response", "id": "q1", "cancelled": true}))
    );
    assert!(
        answers.contains(&json!({"type": "extension_ui_response", "id": "c1", "confirmed": false}))
    );
}

#[tokio::test]
async fn a_steer_without_a_running_turn_is_refused() {
    let lab = Lab::new();
    let run = open(&lab, "turn", &scenario_path("open"), config()).await;
    let steer = SteerInput {
        text: "more".into(),
        attachments: Vec::new(),
    };
    assert_eq!(
        run.session.steer(steer).await,
        Ok(Admission::rejected("no running turn to steer"))
    );
    run.close().await;
    assert!(
        !lab.stdin("turn")
            .iter()
            .any(|line| line["type"] == "prompt"),
        "the steer went out"
    );
}
