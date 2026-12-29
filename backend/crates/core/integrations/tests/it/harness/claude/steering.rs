use super::*;

#[tokio::test]
async fn steer_joins_the_running_turn() {
    let run = run(Setup::slot("10-steer", Slot::Steer)).await;
    let signals = &run.recorded.signals;
    assert_eq!(settled(signals), [&TurnOutcome::Completed], "{signals:#?}");
    assert_eq!(
        count(signals, |s| matches!(
            s,
            HarnessSignal::Event(HarnessEvent::TurnMetrics(_))
        )),
        1,
        "{signals:#?}"
    );
    let first = position(signals, &delta("Working on it"));
    let closed = position(signals, &event(HarnessEvent::MessageCompleted));
    let second = position(signals, &delta("Steered."));
    assert!(first < closed && closed < second, "{signals:#?}");
    let steer = stdin(&run.log)
        .into_iter()
        .find(|line| line["priority"] == "now")
        .expect("a steer line");
    assert_eq!(
        steer["message"]["content"],
        json!([{"type": "text", "text": "contract steer more"}])
    );
}

#[tokio::test]
async fn a_steer_after_the_turn_is_refused() {
    let lab = Lab::new();
    let fixture = lab.fixture(
        "turn",
        &scenario_path("09-fresh-start"),
        &fake_harness(),
        Start::Fresh,
    );
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct.session.submit(prompt("go")).await,
        Admission::Accepted
    );
    direct.until(|signals| !settled(signals).is_empty()).await;
    let steer = direct
        .session
        .steer(SteerInput {
            text: "more".into(),
            attachments: Vec::new(),
        })
        .await;
    assert_eq!(steer, Ok(Admission::rejected("no running turn to steer")));
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).expect("log");
    assert!(
        !stdin(&log).iter().any(|line| line["priority"] == "now"),
        "{log:?}"
    );
}

#[tokio::test]
async fn a_steer_during_a_compaction_is_refused() {
    const HELD: &str = "claude.compact.running";
    let lab = Lab::new();
    let mut lines = turn_opening()[..2].to_vec();
    lines.push(json!({"expect_stdin":{"type":"user","message":{"content":[{"type":"text","text":"/compact"}]}}}).to_string());
    lines.push(json!({"emit":{"type":"system","subtype":"session_state_changed","state":"running","session_id":SESSION_ID}}).to_string());
    lines.push(json!({"pause":HELD}).to_string());
    lines.push(
        json!({"emit":{"type":"system","subtype":"compact_boundary","session_id":SESSION_ID}})
            .to_string(),
    );
    lines.extend(turn_closing());
    let path = lab.scenario("steer-during-compact", &lines);
    let mut fixture = lab.fixture("turn", &path, &fake_harness(), Start::Fresh);
    fixture
        .request
        .env
        .0
        .insert("MINICODE_TEST_PAUSE".into(), HELD.into());
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct
            .session
            .control(SessionControl::Compact {
                config: model_config(),
                instructions: None,
                objectives: None,
            })
            .await
            .unwrap(),
        ControlOutcome::Compaction(Admission::Accepted)
    );
    let reached = lab.path(&format!("pause/{HELD}.reached"));
    tokio::task::spawn_blocking(move || crate::support::daemon::wait_for_file(&reached))
        .await
        .unwrap();
    let steer = direct
        .session
        .steer(SteerInput {
            text: "more".into(),
            attachments: Vec::new(),
        })
        .await;
    assert!(matches!(steer, Ok(Admission::Rejected { .. })), "{steer:?}");
    std::fs::write(lab.path(&format!("pause/{HELD}.release")), b"").unwrap();
    let signals = direct.until(|signals| !settled(signals).is_empty()).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Completed], "{signals:#?}");
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).unwrap();
    let users: Vec<_> = stdin(&log)
        .into_iter()
        .filter(|line| line["type"] == "user")
        .collect();
    assert_eq!(users.len(), 1, "{users:?}");
}

#[tokio::test]
async fn a_replacement_process_keeps_the_interrupt_capability() {
    let lab = Lab::new();
    let mut first = turn_opening()[..3].to_vec();
    first.push(json!({"emit":{"type":"system","subtype":"init","session_id":SESSION_ID,"model":MODEL,"capabilities":["interrupt_cancel_queued_v1"]}}).to_string());
    first.push(json!({"emit":{"type":"system","subtype":"session_state_changed","state":"running","session_id":SESSION_ID}}).to_string());
    first.extend(turn_closing());
    let mut second = turn_opening()[..3].to_vec();
    second.push(
        json!({"expect_stdin":{"type":"control_request","request":{"subtype":"interrupt"}}})
            .to_string(),
    );
    second.push(json!({"exit":0}).to_string());
    let path = lab.scenarios("interrupt-capability", &[first, second]);
    let fixture = lab.fixture("turn", &path, &fake_harness(), Start::Fresh);
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct.session.submit(prompt("before")).await,
        Admission::Accepted
    );
    direct.until(|signals| settled(signals).len() == 1).await;
    let effort = TurnConfig {
        model_settings: [("effort".into(), "max".into())].into(),
        ..model_config()
    };
    assert_eq!(
        direct.session.submit(turn_with("after", effort)).await,
        Admission::Accepted
    );
    assert_eq!(direct.session.interrupt().await, Ok(()));
    direct.until_exited().await;
    let log = scenario::read_log(&lab.path("turn.log")).unwrap();
    assert_eq!(started(&log).len(), 2, "{log:?}");
    let interrupts: Vec<_> = live_lines(&lab)
        .into_iter()
        .filter(|line| line["request"]["subtype"] == "interrupt")
        .map(|line| line["request"].clone())
        .collect();
    assert_eq!(
        interrupts,
        [json!({"subtype": "interrupt", "cancel_queued": true})]
    );
}

#[tokio::test]
async fn interrupt_skips_a_pending_question() {
    let lab = Lab::new();
    let fixture = lab.fixture(
        "turn",
        &scenario_path("question-interrupted"),
        &fake_harness(),
        Start::Fresh,
    );
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct.session.submit(prompt("ask me")).await,
        Admission::Accepted
    );
    direct
        .until(|signals| {
            signals
                .iter()
                .any(|s| matches!(s, HarnessSignal::Event(HarnessEvent::QuestionAsked { .. })))
        })
        .await;
    assert_eq!(direct.session.interrupt().await, Ok(()));
    let signals = direct.until(|signals| !settled(signals).is_empty()).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Cancelled]);
    let skipped = position(
        &signals,
        &event(HarnessEvent::QuestionResolved {
            request_id: RequestId("q_1".into()),
            decision: QuestionDecision::Skipped,
        }),
    );
    assert!(skipped < signals.len() - 1, "{signals:#?}");
    direct.until_exited().await;
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).expect("log");
    let lines = stdin(&log);
    let skip = lines
        .iter()
        .position(|line| line["response"]["request_id"] == "q_1")
        .expect("the question answered");
    assert_eq!(
        lines[skip]["response"]["response"],
        json!({"behavior": "deny", "message": "User cancelled tool execution."})
    );
    let interrupt = lines
        .iter()
        .position(|line| line["request"]["subtype"] == "interrupt")
        .expect("an interrupt");
    assert!(skip < interrupt, "{lines:#?}");
}

#[tokio::test]
async fn a_safe_input_after_the_turn_returns_boundary_closed_without_writing_stdin() {
    use minicode_harness::api::InputWrite;
    let lab = Lab::new();
    let fixture = lab.fixture(
        "turn",
        &scenario_path("09-fresh-start"),
        &fake_harness(),
        Start::Fresh,
    );
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct.session.submit(prompt("go")).await,
        Admission::Accepted
    );
    direct.until(|signals| !settled(signals).is_empty()).await;
    let late = direct
        .session
        .safe_input(
            "late-id".into(),
            SteerInput {
                text: "more".into(),
                attachments: Vec::new(),
            },
        )
        .await;
    assert_eq!(late, InputWrite::BoundaryClosed);
    let empty = direct
        .session
        .safe_input(
            "empty-id".into(),
            SteerInput {
                text: "   ".into(),
                attachments: Vec::new(),
            },
        )
        .await;
    assert!(matches!(empty, InputWrite::Refused { .. }), "{empty:?}");
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).expect("log");
    assert!(
        !stdin(&log).iter().any(|line| line["priority"] == "next"),
        "{log:?}"
    );
}

#[tokio::test]
async fn a_safe_input_during_compaction_returns_boundary_closed_without_writing_stdin() {
    use minicode_harness::api::InputWrite;
    const HELD: &str = "claude.compact.safe_input";
    let lab = Lab::new();
    let mut lines = turn_opening()[..2].to_vec();
    lines.push(json!({"expect_stdin":{"type":"user","message":{"content":[{"type":"text","text":"/compact"}]}}}).to_string());
    lines.push(json!({"emit":{"type":"system","subtype":"session_state_changed","state":"running","session_id":SESSION_ID}}).to_string());
    lines.push(json!({"pause":HELD}).to_string());
    lines.push(
        json!({"emit":{"type":"system","subtype":"compact_boundary","session_id":SESSION_ID}})
            .to_string(),
    );
    lines.extend(turn_closing());
    let path = lab.scenario("safe-input-during-compact", &lines);
    let mut fixture = lab.fixture("turn", &path, &fake_harness(), Start::Fresh);
    fixture
        .request
        .env
        .0
        .insert("MINICODE_TEST_PAUSE".into(), HELD.into());
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct
            .session
            .control(SessionControl::Compact {
                config: model_config(),
                instructions: None,
                objectives: None,
            })
            .await
            .unwrap(),
        ControlOutcome::Compaction(Admission::Accepted)
    );
    let reached = lab.path(&format!("pause/{HELD}.reached"));
    tokio::task::spawn_blocking(move || crate::support::daemon::wait_for_file(&reached))
        .await
        .unwrap();
    let during = direct
        .session
        .safe_input(
            "compact-id".into(),
            SteerInput {
                text: "more".into(),
                attachments: Vec::new(),
            },
        )
        .await;
    assert_eq!(during, InputWrite::BoundaryClosed);
    std::fs::write(lab.path(&format!("pause/{HELD}.release")), b"").unwrap();
    let signals = direct.until(|signals| !settled(signals).is_empty()).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Completed], "{signals:#?}");
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).unwrap();
    let users: Vec<_> = stdin(&log)
        .into_iter()
        .filter(|line| line["type"] == "user")
        .collect();
    assert_eq!(users.len(), 1, "{users:?}");
}
