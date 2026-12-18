use super::*;

#[tokio::test]
async fn plain_turn() {
    let run = run_turn("01-plain-turn-objectives-hook", Start::Fresh, Action::Watch).await;
    let signals = &run.recorded.signals;
    assert_eq!(
        signals[..signals.len() - 1],
        [
            HarnessSignal::Bound {
                resume: ResumeRef(SESSION_ID.into()),
                model: Some(MODEL.into()),
                transcript: run_transcript(&run, SESSION_ID),
            },
            HarnessSignal::ExecutionState {
                running: Vec::new(),
                agents: Vec::new(),
                known: true,
            },
            HarnessSignal::InputCapability { supported: false },
            event(HarnessEvent::ReasoningDelta {
                text: "Reading the question.".into()
            }),
            delta("Hello"),
            delta(", world."),
            event(HarnessEvent::Context {
                used: Some(17),
                window: None,
            }),
            event(HarnessEvent::TurnMetrics(TurnMetrics {
                input_tokens: Some(12),
                output_tokens: Some(5),
                ..TurnMetrics::default()
            })),
            event(HarnessEvent::MessageCompleted),
            event(HarnessEvent::ReasoningCompleted),
            completed_turn(),
        ]
    );
    assert!(matches!(signals.last(), Some(HarnessSignal::Exited { .. })));
    let guard = run.recorded.process.expect("a process identity");
    assert_eq!(guard.pgid, guard.pid);
    let [(cli, _)] = started(&run.log)[..] else {
        panic!("expected one CLI start in {:?}", run.log);
    };
    assert_ne!(cli, guard.pid);
    let Some(FakeLogRecord::Started { env, .. }) = run.log.first() else {
        panic!("no start in {:?}", run.log);
    };
    let (name, value) = STATE_EVENTS;
    assert_eq!(env, &BTreeMap::from([(name.to_owned(), value.to_owned())]));
}

#[tokio::test]
async fn approved_permission() {
    let recorded = run_turn(
        "02-approved-permission",
        Start::Fresh,
        Action::Approve(PermissionDecision::Allow),
    )
    .await
    .recorded;
    let signals = &recorded.signals;
    let title = "ls";
    let started = position_of(signals, |signal| {
        matches!(
            signal,
            HarnessSignal::Event(HarnessEvent::ToolStarted { call_id, title: t, kind: Some(kind), status: Some(status), .. })
                if call_id == "toolu_01" && *t == title && kind == "execute" && status == "pending"
        )
    });
    let status_at = |wanted: &str, from: usize| {
        signals[from..]
            .iter()
            .position(|signal| {
                matches!(
                    signal,
                    HarnessSignal::Event(HarnessEvent::ToolUpdated { call_id, status: Some(status), .. })
                        if call_id == "toolu_01" && status == wanted
                )
            })
            .map(|at| from + at)
            .unwrap_or_else(|| panic!("no {wanted} update after {from}: {signals:#?}"))
    };
    let waiting = status_at("pending", started);
    let asked = position_of(signals, |signal| {
        matches!(
            signal,
            HarnessSignal::Event(HarnessEvent::ApprovalRequested { request_id, title: t, kind: Some(kind), call_id: Some(call), .. })
                if request_id.0 == "perm_1" && *t == title && kind == "execute" && call == "toolu_01"
        )
    });
    let resolved = position(
        signals,
        &event(HarnessEvent::ApprovalResolved {
            request_id: RequestId("perm_1".into()),
            decision: ApprovalDecision::Allow,
        }),
    );
    let finished = position_of(signals, |signal| {
        matches!(
            signal,
            HarnessSignal::Event(HarnessEvent::ToolUpdated { call_id, status: Some(status), detail: Some(detail), .. })
                if call_id == "toolu_01" && status == "completed" && detail == "README.md\nsrc"
        )
    });
    let reply = position(signals, &delta("Two entries."));
    let runs = status_at("in_progress", resolved);
    assert!(
        started < waiting
            && waiting < asked
            && asked < resolved
            && resolved < runs
            && runs < finished
            && finished < reply,
        "{signals:#?}"
    );
    assert_eq!(settled(signals), [&TurnOutcome::Completed]);
    assert!(
        recorded.calls.contains(&"respond: Ok(())".to_owned()),
        "{:?}",
        recorded.calls
    );
}

#[tokio::test]
async fn denied_permission() {
    let recorded = run_turn(
        "03-denied-permission",
        Start::Fresh,
        Action::Approve(PermissionDecision::Deny {
            message: Some("Not this time.".into()),
        }),
    )
    .await
    .recorded;
    let signals = &recorded.signals;
    assert_eq!(settled(signals), [&TurnOutcome::Completed], "{signals:#?}");
    position(
        signals,
        &event(HarnessEvent::ApprovalResolved {
            request_id: RequestId("perm_1".into()),
            decision: ApprovalDecision::Deny,
        }),
    );
    assert_eq!(
        last_update(signals, "toolu_01"),
        (
            "failed",
            Some("The user doesn't want to proceed with this tool use. The tool use was rejected."),
            None
        )
    );
    position(signals, &delta("Understood, I won't list them."));
}

#[tokio::test]
async fn interrupt_mid_stream() {
    let run = run_turn("04-interrupt", Start::Fresh, Action::InterruptOnFirstText).await;
    let signals = &run.recorded.signals;
    let partial = position(signals, &delta("Counting: 1, 2,"));
    assert_eq!(settled(signals), [&TurnOutcome::Cancelled], "{signals:#?}");
    let end = position(
        signals,
        &HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        },
    );
    assert!(partial < end);
    assert_eq!(
        count(signals, |s| matches!(
            s,
            HarnessSignal::Event(HarnessEvent::TurnMetrics(_))
        )),
        0,
        "{signals:#?}"
    );
    assert!(
        run.recorded.calls.contains(&"interrupt: Ok(())".to_owned()),
        "{:?}",
        run.recorded.calls
    );
    assert_eq!(
        signals.last(),
        Some(&HarnessSignal::Exited {
            code: Some(0),
            signal: None
        }),
        "{signals:#?}"
    );
    let interrupt = stdin(&run.log)
        .into_iter()
        .find(|line| line["request"]["subtype"] == "interrupt")
        .expect("an interrupt");
    assert_eq!(
        interrupt["request"],
        json!({"subtype": "interrupt", "cancel_queued": true})
    );
}

#[tokio::test]
async fn a_plain_interrupt_without_the_capability() {
    let lab = Lab::new();
    let fixture = lab.fixture(
        "turn",
        &scenario_path("33-interrupt-plain"),
        &fake_harness(),
        Start::Fresh,
    );
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct.session.submit(prompt("count")).await,
        Admission::Accepted
    );
    direct
        .until(|signals| signals.contains(&delta("Counting")))
        .await;
    assert_eq!(direct.session.interrupt().await, Ok(()));
    let signals = direct.until(|signals| !settled(signals).is_empty()).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Cancelled]);
    direct.until_exited().await;
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).expect("log");
    let interrupt = stdin(&log)
        .into_iter()
        .find(|line| line["request"]["subtype"] == "interrupt")
        .expect("an interrupt");
    assert_eq!(interrupt["request"], json!({"subtype": "interrupt"}));
}

#[tokio::test]
async fn resume_continues_the_conversation() {
    let run = run_turn("05-resume", Start::Resume, Action::Watch).await;
    assert_eq!(run.recorded.continuity, Some(Continuity::Resumed));
    let signals = &run.recorded.signals;
    assert_eq!(
        signals.first(),
        Some(&HarnessSignal::Bound {
            resume: ResumeRef(RESUME_ID.into()),
            model: Some(MODEL.into()),
            transcript: run_transcript(&run, RESUME_ID),
        })
    );
    assert_eq!(settled(signals), [&TurnOutcome::Completed]);
    for (_, args) in started(&run.log) {
        assert!(!args.iter().any(|arg| arg == "--session-id"), "{args:?}");
    }
}

#[tokio::test]
async fn crash_mid_turn_fails_the_turn() {
    let lab = Lab::new();
    let crash = scenario_path("06-crash");
    let fake = fake_harness();
    let harness = Driven::new(&lab.path("crash.log"), Action::Watch);
    let slot_fixture =
        |slot: Slot| lab.slot_fixture(slot, &scenario_path(slot.default()), &fake, Start::Fresh);
    let fixtures = ContractFixtures {
        turn: slot_fixture(Slot::Turn),
        crash: lab.fixture("crash", &crash, &fake, Start::Fresh),
        flood: lab.flood(),
        unacknowledged: None,
        steer: Some(slot_fixture(Slot::Steer)),
        compact: Some(slot_fixture(Slot::Compact)),
        question: Some(slot_fixture(Slot::Question)),
        rewind: None,
        text_run: Some(lab.text_run(&scenario_path("27-isolated-text"))),
        park: Some(slot_fixture(Slot::Park)),
        resume: None,
        lost_resume: None,
        config: None,
        environment: None,
        timeout: TIMEOUT,
    };
    let report = contract::run(&harness, fixtures)
        .await
        .unwrap_or_else(|error| panic!("{error}"));
    assert_full_report(&report);
    let signals = std::mem::take(&mut harness.recorded.lock().signals);
    let tail = &signals[signals.len() - 3..];
    assert_eq!(
        tail,
        [
            delta("Working on it"),
            HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Failed {
                    message: "Claude Code exited (code 3)".into(),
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
}

#[tokio::test]
async fn rate_limit_429_fails_the_turn() {
    let recorded = run_turn("07-rate-limit-429", Start::Fresh, Action::Watch)
        .await
        .recorded;
    assert_eq!(
        settled(&recorded.signals),
        [&TurnOutcome::Failed {
            message: "API Error: 429 rate_limit_error".into(),
            auth_required: false,
            unavailable: Some(FallbackReason::RateLimited),
        }]
    );
    assert_eq!(
        count(&recorded.signals, |s| matches!(
            s,
            HarnessSignal::Event(HarnessEvent::UsageLimited { .. })
        )),
        0
    );
}

#[tokio::test]
async fn idle_settles_the_turn_not_the_result() {
    let recorded = run_turn("30-idle-not-result", Start::Fresh, Action::Watch)
        .await
        .recorded;
    let signals = &recorded.signals;
    let status = position(
        signals,
        &event(HarnessEvent::Status {
            text: "Wrapping up the session".into(),
        }),
    );
    assert!(
        status < position(signals, &completed_turn()),
        "{signals:#?}"
    );
}

#[tokio::test]
async fn idle_without_a_result_settles_the_turn() {
    let recorded = run_turn("31-idle-without-result", Start::Fresh, Action::Watch)
        .await
        .recorded;
    assert_eq!(settled(&recorded.signals), [&TurnOutcome::Completed]);
}

#[tokio::test]
async fn an_idle_left_from_a_stopped_turn_is_ignored() {
    let lab = Lab::new();
    let fixture = lab.fixture(
        "turn",
        &scenario_path("32-stale-idle"),
        &fake_harness(),
        Start::Fresh,
    );
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct.session.submit(prompt("first")).await,
        Admission::Accepted
    );
    direct
        .until(|signals| signals.contains(&delta("Starting")))
        .await;
    assert_eq!(direct.session.interrupt().await, Ok(()));
    direct.until(|signals| settled(signals).len() == 1).await;
    assert_eq!(
        direct.session.submit(prompt("next")).await,
        Admission::Accepted
    );
    let signals = direct.until(|signals| settled(signals).len() == 2).await;
    assert_eq!(
        settled(&signals),
        [&TurnOutcome::Cancelled, &TurnOutcome::Completed]
    );
    let status = position(
        &signals,
        &event(HarnessEvent::Status {
            text: "Still on the next prompt".into(),
        }),
    );
    let second = signals
        .iter()
        .rposition(|signal| matches!(signal, HarnessSignal::TurnSettled { .. }))
        .expect("a second settle");
    assert!(status < second, "{signals:#?}");
    direct.close().await;
}

#[tokio::test]
async fn fresh_start_assigns_the_session_id() {
    let run = run_turn("09-fresh-start", Start::Fresh, Action::Watch).await;
    assert_eq!(
        run.recorded.signals.first(),
        Some(&HarnessSignal::Bound {
            resume: ResumeRef(SESSION_ID.into()),
            model: Some(MODEL.into()),
            transcript: run_transcript(&run, SESSION_ID),
        })
    );
    for (_, args) in started(&run.log) {
        assert!(!args.iter().any(|arg| arg == "--resume"), "{args:?}");
    }
}

#[tokio::test]
async fn resume_without_a_transcript_starts_fresh_with_a_notice() {
    let mut setup = Setup::turn("29-resume-lost-notice", Action::Watch).start(Start::Resume);
    setup.binary = Some(missing_transcript_cli);
    let run = run(setup).await;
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
                resume: ResumeRef(RESUME_ID.into()),
                model: Some(MODEL.into()),
                transcript: run_transcript(&run, RESUME_ID),
            },
            event(HarnessEvent::Error {
                message: format!(
                    "Claude Code found no conversation {RESUME_ID} in {}, so a new conversation started.",
                    run.home.join(".claude").display()
                ),
                continues: true,
                auth_required: false,
                unavailable: None,
            }),
        ]
    );
    assert_eq!(settled(signals), [&TurnOutcome::Completed]);
    assert_eq!(started(&run.log).len(), 2, "{:?}", run.log);
}

#[tokio::test]
async fn attachments_become_content_blocks() {
    let lab = Lab::new();
    let image = lab.path("shot.png");
    let bytes = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', 1, 2, 3];
    std::fs::write(&image, bytes).expect("write png");
    let note = lab.path("notes.txt");
    std::fs::write(&note, "hello").expect("write note");
    let folder = lab.path("src");
    std::fs::create_dir(&folder).expect("folder");
    let fixture = lab.fixture(
        "turn",
        &scenario_path("21-attachments"),
        &fake_harness(),
        Start::Fresh,
    );
    let mut direct = Direct::open(fixture.request).await;
    let attach = |name: &str, mime: &str, kind, path: &Path| TurnAttachment {
        name: name.into(),
        mime_type: mime.into(),
        kind,
        path: path.to_owned(),
    };
    let unreadable = TurnInput {
        attachments: vec![attach(
            "gone.png",
            "image/png",
            AttachmentKind::Image,
            &lab.path("gone.png"),
        )],
        ..prompt("describe these")
    };
    let refused = direct.session.submit(unreadable).await;
    assert!(
        matches!(&refused, Admission::Rejected { reason, .. } if reason.starts_with("attachment gone.png is unreadable: ")),
        "{refused:?}"
    );
    let input = TurnInput {
        attachments: vec![
            attach("shot.png", "image/png", AttachmentKind::Image, &image),
            attach("notes.txt", "text/plain", AttachmentKind::File, &note),
            attach("src", "inode/directory", AttachmentKind::Folder, &folder),
        ],
        ..prompt("  describe these  ")
    };
    assert_eq!(direct.session.submit(input).await, Admission::Accepted);
    let signals = direct.until(|signals| !settled(signals).is_empty()).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Completed], "{signals:#?}");
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).expect("log");
    let users: Vec<Value> = stdin(&log)
        .into_iter()
        .filter(|line| line["type"] == "user")
        .collect();
    use base64::Engine;
    let quoted = |path: &Path| Value::String(path.display().to_string()).to_string();
    assert_eq!(
        users,
        [json!({
            "type": "user",
            "session_id": "",
            "parent_tool_use_id": null,
            "message": {"role": "user", "content": [
                {"type": "text", "text": "describe these"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/png",
                    "data": base64::engine::general_purpose::STANDARD.encode(bytes)}},
                {"type": "text", "text": format!("Attached file (read from disk): {}", quoted(&note))},
                {"type": "text", "text": format!("Attached folder (list or read the files inside from this path): {}", quoted(&folder))},
            ]},
        })]
    );
}

#[tokio::test]
async fn resume_required_never_starts_fresh() {
    let lab = Lab::new();
    let mut fixture = lab.fixture(
        "turn",
        &scenario_path("26-resume-required"),
        &fake_harness(),
        Start::Resume,
    );
    fixture.request.resume_required = true;
    let opened = tokio::time::timeout(
        TIMEOUT,
        minicode_integrations::claude::harness().open(fixture.request),
    )
    .await
    .expect("open in time");
    assert!(
        matches!(
            &opened,
            Err(HarnessError::ConversationLost { message }) if *message == format!("Claude Code has no conversation {RESUME_ID} to resume")
        ),
        "{:?}",
        opened.as_ref().err()
    );
    let log = scenario::read_log(&lab.path("turn.log")).expect("log");
    assert_eq!(started(&log).len(), 1, "{log:?}");
}

#[tokio::test]
async fn a_cli_that_never_answers_initialize_fails_the_open() {
    const HELD: &str = "claude.init.silent";
    let lab = Lab::new();
    let lines = [
        json!({"expect_stdin":{"type":"control_request","request":{"subtype":"initialize"}}})
            .to_string(),
        json!({"pause":HELD}).to_string(),
    ];
    let path = lab.scenario("silent-initialize", &lines);
    let mut fixture = lab.fixture("turn", &path, &fake_harness(), Start::Fresh);
    fixture
        .request
        .env
        .0
        .insert("MINICODE_TEST_PAUSE".into(), HELD.into());
    let request = fixture.request;
    let opening =
        tokio::spawn(async move { minicode_integrations::claude::harness().open(request).await });
    let reached = lab.path(&format!("pause/{HELD}.reached"));
    tokio::task::spawn_blocking(move || crate::support::daemon::wait_for_file(&reached))
        .await
        .unwrap();
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(60)).await;
    tokio::time::resume();
    let opened = tokio::time::timeout(TIMEOUT, opening)
        .await
        .expect("open in time")
        .unwrap();
    let error = opened.err();
    assert_eq!(
        error,
        Some(HarnessError::StartTimedOut {
            message: "Claude Code did not answer initialize within 60 s (claude_init_ms=60000)"
                .into()
        })
    );
    assert_eq!(
        error.unwrap().to_string(),
        "could not start the harness: Claude Code did not answer initialize within 60 s \
         (claude_init_ms=60000)"
    );
    all_gone(&lab.path("turn.log"), TIMEOUT).await;
    let log = scenario::read_log(&lab.path("turn.log")).expect("log");
    assert_eq!(started(&log).len(), 1, "{log:?}");
}

#[tokio::test]
async fn claude_cannot_rewind() {
    let lab = Lab::new();
    let fixture = lab.fixture(
        "turn",
        &scenario_path("09-fresh-start"),
        &fake_harness(),
        Start::Fresh,
    );
    let direct = Direct::open(fixture.request).await;
    let rewind = SessionControl::Rewind {
        provider_turn_id: None,
    };
    assert_eq!(
        direct.session.control(rewind).await,
        Err::<ControlOutcome, _>(HarnessError::Unsupported {
            operation: "rewind"
        })
    );
    direct.close().await;
}
