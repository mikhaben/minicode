use super::*;
use minicode_protocol::accounts::LimitWindowKind;

#[tokio::test]
async fn plain_turn() {
    let run = run_turn("01-plain-turn", Action::Watch).await;
    let signals = run.recorded.signals;
    assert_eq!(
        signals[..signals.len() - 1],
        [
            HarnessSignal::Bound {
                resume: ResumeRef(THREAD.into()),
                model: Some(MODEL.into()),
                transcript: None,
            },
            status("Unknown key `foo` in config.toml"),
            HarnessSignal::InputCapability { supported: false },
            event(HarnessEvent::TurnStarted {
                provider_turn_id: "turn_1".into()
            }),
            event(HarnessEvent::ReasoningDelta {
                text: "Reading the question.".into()
            }),
            event(HarnessEvent::ReasoningCompleted),
            delta("Hello"),
            delta(", world."),
            event(HarnessEvent::MessageCompleted),
            event(HarnessEvent::Context {
                used: Some(17),
                window: Some(272_000),
            }),
            event(HarnessEvent::TurnMetrics(
                minicode_protocol::sessions::TurnMetrics {
                    input_tokens: Some(12),
                    output_tokens: Some(5),
                    cache_read_tokens: None,
                    cache_write_tokens: None,
                    cache_hit_percent: Some(0.0),
                }
            )),
            event(HarnessEvent::MessageCompleted),
            event(HarnessEvent::ReasoningCompleted),
            HarnessSignal::ExecutionState {
                running: Vec::new(),
                agents: Vec::new(),
                known: true,
            },
            completed_turn(),
        ],
        "{signals:#?}"
    );
    assert!(matches!(signals.last(), Some(HarnessSignal::Exited { .. })));
    let clock = answer(&run.log, json!("clock")).expect("the clock was answered");
    assert!(
        clock["result"]["currentTimeAt"]
            .as_i64()
            .is_some_and(|t| t > 1_700_000_000),
        "{clock}"
    );
    let [start] = &sent(&run.log, "thread/start")[..] else {
        panic!("one thread/start in {:?}", run.log);
    };
    assert_eq!(start["cwd"], run.cwd.to_string_lossy().as_ref());
    let guard = run.recorded.process.expect("a process identity");
    assert_eq!(guard.pgid, guard.pid);
    let [(cli, args)] = started(&run.log)[..] else {
        panic!("expected one CLI start in {:?}", run.log);
    };
    assert_ne!(cli, guard.pid);
    assert_eq!(args, ["app-server"]);
}

#[tokio::test]
async fn approved_command() {
    let run = run_turn(
        "02-approved-command",
        Action::Approve(PermissionDecision::Allow),
    )
    .await;
    let signals = &run.recorded.signals;
    let started = position_of(signals, |s| {
        matches!(s, HarnessSignal::Event(HarnessEvent::ToolStarted { call_id, title, kind, .. })
            if call_id == "cmd_1" && title == "git status --short" && kind.as_deref() == Some("execute"))
    });
    let asked = position_of(signals, |s| {
        matches!(s, HarnessSignal::Event(HarnessEvent::ApprovalRequested { request_id, title, kind, call_id, preview })
            if request_id.0 == "0" && title == "git status --short — Check the tree"
                && kind.as_deref() == Some("execute") && call_id.as_deref() == Some("cmd_1")
                && preview.as_ref().is_some_and(|p| p.kind == PreviewKind::Shell))
    });
    let resolved = position(
        signals,
        &event(HarnessEvent::ApprovalResolved {
            request_id: RequestId("0".into()),
            decision: ApprovalDecision::Allow,
        }),
    );
    let finished = position_of(signals, |s| {
        matches!(s, HarnessSignal::Event(HarnessEvent::ToolUpdated { call_id, status, detail, .. })
            if call_id == "cmd_1" && status.as_deref() == Some("completed")
                && detail.as_deref() == Some(" M src/lib.rs\n"))
    });
    let reply = position(signals, &delta("One file changed."));
    assert!(
        started < asked && asked < resolved && resolved < finished && finished < reply,
        "{signals:#?}"
    );
    assert_eq!(settled(signals), [&TurnOutcome::Completed]);
    assert_eq!(run.recorded.calls, ["respond: Ok(())"]);
}

#[tokio::test]
async fn declined_command() {
    let run = run_turn(
        "03-declined-command",
        Action::Approve(PermissionDecision::Deny {
            message: Some("Not this time.".into()),
        }),
    )
    .await;
    let signals = &run.recorded.signals;
    assert_eq!(settled(signals), [&TurnOutcome::Completed], "{signals:#?}");
    position(
        signals,
        &event(HarnessEvent::ApprovalResolved {
            request_id: RequestId("0".into()),
            decision: ApprovalDecision::Deny,
        }),
    );
    position_of(signals, |s| {
        matches!(s, HarnessSignal::Event(HarnessEvent::ToolUpdated { call_id, status, .. })
            if call_id == "cmd_1" && status.as_deref() == Some("failed"))
    });
    assert_eq!(
        answer(&run.log, json!(0)).expect("answered")["result"],
        json!({"decision": "decline"})
    );
}

#[tokio::test]
async fn interrupt_mid_turn() {
    let run = run_turn("04-interrupt", Action::InterruptOnFirstText).await;
    let signals = &run.recorded.signals;
    let partial = position(signals, &delta("Counting: 1, 2,"));
    let done = position(
        signals,
        &HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        },
    );
    assert!(partial < done, "{signals:#?}");
    assert_eq!(
        signals[done - 3..done],
        [
            event(HarnessEvent::MessageCompleted),
            event(HarnessEvent::ReasoningCompleted),
            HarnessSignal::ExecutionState {
                running: Vec::new(),
                agents: Vec::new(),
                known: true,
            },
        ]
    );
    assert_eq!(settled(signals).len(), 1, "{signals:#?}");
    assert_eq!(count(signals, |s| *s == delta(" 3")), 0, "{signals:#?}");
    assert_eq!(
        count(signals, |s| matches!(
            s,
            HarnessSignal::Event(HarnessEvent::TurnMetrics(_))
        )),
        0
    );
    assert_eq!(
        count(signals, |s| *s
            == event(HarnessEvent::Context {
                used: Some(9),
                window: None,
            })),
        1,
        "{signals:#?}"
    );
    assert_eq!(run.recorded.calls, ["interrupt: Ok(())"]);
    assert_eq!(
        sent(&run.log, "turn/interrupt"),
        [json!({"threadId": THREAD, "turnId": "turn_1"})]
    );
}

#[tokio::test]
async fn a_stop_before_codex_names_the_turn_interrupts_it_once_named() {
    let lab = Lab::new();
    let point = "codex.turn_start_held";
    let mut fixture = lab.fixture(
        "turn",
        &scenario_path("04-interrupt-before-named"),
        Start::Fresh,
    );
    fixture.request.env.0.insert(PAUSE_ENV.into(), point.into());
    let mut direct = Direct::open(fixture.request).await;
    let session = direct.session.clone();
    let submitted = tokio::spawn(async move { session.submit(prompt("count")).await });
    appears(&lab.pause_file(point, "reached")).await;
    assert_eq!(direct.session.interrupt().await, Ok(()));
    let log = lab.path("turn.log");
    assert!(
        sent(&scenario::read_log(&log).expect("log"), "turn/interrupt").is_empty(),
        "nothing to interrupt before Codex names the turn"
    );
    std::fs::write(lab.pause_file(point, "release"), b"").expect("release the fake");
    assert_eq!(submitted.await.expect("submit"), Admission::Accepted);
    let signals = direct.until(|signals| !settled(signals).is_empty()).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Cancelled]);
    assert_eq!(
        count(&signals, |s| matches!(
            s,
            HarnessSignal::Event(HarnessEvent::TurnStarted { .. })
        )),
        0,
        "{signals:#?}"
    );
    direct.close().await;
    assert_eq!(
        sent(&scenario::read_log(&log).expect("log"), "turn/interrupt"),
        [json!({"threadId": THREAD, "turnId": "turn_1"})]
    );
}

#[tokio::test]
async fn resume_continues_the_thread() {
    let run = run(Setup::turn("05-resume", Action::Watch).start(Start::Resume)).await;
    assert_eq!(run.recorded.continuity, Some(Continuity::Resumed));
    let signals = &run.recorded.signals;
    assert_eq!(
        signals.first(),
        Some(&HarnessSignal::Bound {
            resume: ResumeRef(OLD_THREAD.into()),
            model: Some(MODEL.into()),
            transcript: None,
        })
    );
    assert!(
        !signals
            .iter()
            .any(|s| matches!(s, HarnessSignal::Event(HarnessEvent::Error { .. }))),
        "{signals:#?}"
    );
    assert_eq!(settled(signals), [&TurnOutcome::Completed]);
    let context = signals.iter().position(|s| {
        s == &event(HarnessEvent::Context {
            used: Some(21_100),
            window: Some(448_400),
        })
    });
    let settles = signals
        .iter()
        .position(|s| matches!(s, HarnessSignal::TurnSettled { .. }));
    assert!(context.is_some() && context < settles, "{signals:#?}");
    assert!(sent(&run.log, "thread/start").is_empty(), "{:?}", run.log);
    let [resume] = &sent(&run.log, "thread/resume")[..] else {
        panic!("one thread/resume in {:?}", run.log);
    };
    assert_eq!(resume["cwd"], run.cwd.to_string_lossy().as_ref());
    assert_eq!(resume["excludeTurns"], true);
}

#[tokio::test]
async fn a_missing_thread_starts_fresh_with_a_notice() {
    let run = run(Setup::turn("07-resume-not-found", Action::Watch).start(Start::Resume)).await;
    assert_eq!(
        run.recorded.continuity,
        Some(Continuity::Fresh {
            reason: FreshReason::ConversationMissing
        })
    );
    let signals = &run.recorded.signals;
    assert_eq!(
        signals[..2],
        [
            HarnessSignal::Bound {
                resume: ResumeRef(THREAD.into()),
                model: Some(MODEL.into()),
                transcript: None,
            },
            event(HarnessEvent::Error {
                message: "Codex could not resume thread thr_old (thread not found: thr_old), so a new conversation started."
                    .into(),
                continues: true,
                auth_required: false,
                unavailable: None,
            }),
        ]
    );
    assert_eq!(settled(signals), [&TurnOutcome::Completed]);

    let lab = Lab::new();
    let mut empty = lab.fixture(
        "empty",
        &scenario_path("07-resume-not-found"),
        Start::Resume,
    );
    empty.request.resume_empty = true;
    let mut direct = Direct::open(empty.request).await;
    let signals = direct.turn(prompt("go on")).await;
    assert!(
        !signals
            .iter()
            .any(|s| matches!(s, HarnessSignal::Event(HarnessEvent::Error { .. }))),
        "{signals:#?}"
    );
    direct.close().await;
}

#[tokio::test]
async fn resume_required_never_starts_fresh() {
    let lab = Lab::new();
    let mut fixture = lab.fixture("turn", &scenario_path("08-resume-required"), Start::Resume);
    fixture.request.resume_required = true;
    let opened = tokio::time::timeout(TIMEOUT, codex::harness().open(fixture.request))
        .await
        .expect("open in time");
    assert!(
        matches!(&opened, Err(HarnessError::Spawn { message })
            if message == "Codex has no thread thr_old to resume: thread not found: thr_old"),
        "{:?}",
        opened.as_ref().err()
    );
    let log = scenario::read_log(&lab.path("turn.log")).expect("log");
    assert_eq!(started(&log).len(), 1, "{log:?}");
    assert!(sent(&log, "thread/start").is_empty(), "{log:?}");
}

#[tokio::test]
async fn crash_mid_turn_fails_the_turn() {
    let lab = Lab::new();
    let fixture = lab.fixture("crash", &scenario_path("09-crash"), Start::Fresh);
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct.session.submit(prompt("work")).await,
        Admission::Accepted
    );
    let signals = direct
        .until(|signals| {
            signals
                .iter()
                .any(|s| matches!(s, HarnessSignal::Exited { .. }))
        })
        .await;
    assert_eq!(
        signals[signals.len() - 4..],
        [
            delta("Working on it"),
            HarnessSignal::ExecutionState {
                running: Vec::new(),
                agents: Vec::new(),
                known: true,
            },
            HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Failed {
                    message: "Codex app-server exited (code 3)".into(),
                    auth_required: false,
                    unavailable: None,
                }
            },
            HarnessSignal::Exited {
                code: Some(3),
                signal: None
            },
        ],
        "{signals:#?}"
    );
    direct.close().await;
}

#[tokio::test]
async fn a_spent_usage_limit_and_retries() {
    let run = run_turn("18-usage-limit", Action::Watch).await;
    let signals = &run.recorded.signals;
    let retry = position(
        signals,
        &event(HarnessEvent::RetryUpdated {
            text: Some("Reconnecting... 1/2 · Connection failed".into()),
        }),
    );
    let cleared = position(signals, &event(HarnessEvent::RetryUpdated { text: None }));
    let limited = position(
        signals,
        &event(HarnessEvent::UsageLimited {
            resets_at: Some(1_800_000_000_000),
            window: Some(LimitWindowKind::Session),
        }),
    );
    assert!(retry < cleared && cleared < limited, "{signals:#?}");
    assert_eq!(
        settled(signals),
        [&TurnOutcome::Failed {
            message: "You've hit your usage limit.".into(),
            auth_required: false,
            unavailable: Some(FallbackReason::UsageLimit),
        }]
    );
}

#[tokio::test]
async fn a_failed_turn_reports_its_error_once() {
    let run = run_turn("27-failed-turn", Action::Watch).await;
    let signals = &run.recorded.signals;
    let message = "Selected model is at capacity. Please try a different model.";
    assert_eq!(
        settled(signals),
        [&TurnOutcome::Failed {
            message: message.into(),
            auth_required: false,
            unavailable: Some(FallbackReason::Overloaded),
        }]
    );
    let errors: Vec<&HarnessSignal> = signals
        .iter()
        .filter(|s| matches!(s, HarnessSignal::Event(HarnessEvent::Error { .. })))
        .collect();
    assert_eq!(
        errors,
        [&event(HarnessEvent::Error {
            message: message.into(),
            continues: false,
            auth_required: false,
            unavailable: Some(FallbackReason::Overloaded),
        })]
    );
}

#[tokio::test]
async fn warnings_are_shown_except_the_transport_fallback() {
    let run = run_turn("28-warnings", Action::Watch).await;
    let statuses: Vec<&HarnessSignal> = run
        .recorded
        .signals
        .iter()
        .filter(|s| matches!(s, HarnessSignal::Event(HarnessEvent::Status { .. })))
        .collect();
    assert_eq!(statuses, [&status("Model metadata for `gpt-x` not found.")]);
}

#[tokio::test]
async fn escalations_follow_the_mode() {
    let full = run(Setup::turn("29-full-access-escalation", Action::Watch)
        .config(config(RuntimeMode::FullAccess)))
    .await;
    assert!(asked(&full.recorded.signals).is_empty());
    assert_eq!(
        answer(&full.log, json!(95)).expect("answered")["result"],
        json!({"scope": "turn", "permissions": {"network": {"enabled": true}}})
    );
    let supervised = run_turn(
        "29-supervised-escalation",
        Action::Approve(PermissionDecision::Allow),
    )
    .await;
    position(
        &supervised.recorded.signals,
        &event(HarnessEvent::ApprovalRequested {
            request_id: RequestId("95".into()),
            title: "Reach the package registry".into(),
            kind: Some("other".into()),
            call_id: Some("p_1".into()),
            preview: None,
        }),
    );
}

#[tokio::test]
async fn a_runtime_mode_change_applies_from_its_own_turn() {
    let lab = Lab::new();
    let fixture = lab.fixture("turn", &scenario_path("30-access-change"), Start::Fresh);
    let mut direct = Direct::open(fixture.request).await;
    let session = direct.session.clone();
    let first = tokio::spawn(async move { session.submit(prompt("first")).await });
    let signals = direct
        .until(|signals| {
            signals.iter().any(|s| {
                matches!(
                    s,
                    HarnessSignal::Event(HarnessEvent::ApprovalRequested { .. })
                )
            })
        })
        .await;
    assert_eq!(asked(&signals), ["91"]);
    assert_eq!(first.await.expect("submit"), Admission::Accepted);
    direct
        .session
        .respond(
            RequestId("91".into()),
            InteractionReply::Approval(PermissionDecision::Deny { message: None }),
        )
        .await
        .expect("respond");
    direct.until(|signals| settled(signals).len() == 1).await;
    let full = TurnInput {
        config: config(RuntimeMode::FullAccess),
        ..prompt("second")
    };
    let signals = direct.turn(full).await;
    assert_eq!(asked(&signals), ["91"], "{signals:#?}");
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).expect("log");
    assert_eq!(
        started(&log).len(),
        1,
        "one process for both turns: {log:?}"
    );
    assert_eq!(
        answer(&log, json!(92)).expect("answered")["result"],
        json!({"decision": "accept"})
    );
}

#[tokio::test]
async fn an_archived_thread_is_unarchived_and_resumed() {
    let lab = Lab::new();
    let fixture = lab.fixture("turn", &scenario_path("37-archived-thread"), Start::Resume);
    let mut direct = Direct::open(fixture.request).await;
    let signals = direct.turn(prompt("go on")).await;
    assert_eq!(
        signals.first(),
        Some(&HarnessSignal::Bound {
            resume: ResumeRef(OLD_THREAD.into()),
            model: Some(MODEL.into()),
            transcript: None,
        })
    );
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    assert_eq!(message_text(&signals), "Back again.");
    assert!(!has_error(&signals), "{signals:#?}");
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).expect("log");
    assert_eq!(
        sent(&log, "thread/unarchive"),
        [json!({"threadId": OLD_THREAD})]
    );
    assert_eq!(sent(&log, "thread/resume").len(), 2);
    assert!(sent(&log, "thread/start").is_empty(), "{log:?}");
}
