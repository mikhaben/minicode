use super::*;

#[tokio::test]
async fn compaction_is_one_confirmed_turn() {
    let run = run(Setup::slot("11-compact", Slot::Compact)).await;
    let signals = &run.recorded.signals;
    assert_eq!(settled(signals), [&TurnOutcome::Completed], "{signals:#?}");
    let compacted = position(
        signals,
        &event(HarnessEvent::Status {
            text: "Compacted context".into(),
        }),
    );
    assert!(compacted < position(signals, &completed_turn()));
    assert_eq!(
        count(signals, |s| matches!(
            s,
            HarnessSignal::Event(HarnessEvent::MessageDelta { .. } | HarnessEvent::Context { .. })
        )),
        0,
        "{signals:#?}"
    );
    let sent: Vec<Value> = stdin(&run.log)
        .into_iter()
        .filter(|line| line["type"] == "user")
        .collect();
    assert_eq!(
        sent[0]["message"]["content"],
        json!([{"type": "text", "text": "/compact"}])
    );
}

#[tokio::test]
async fn idle_compaction_uses_the_stream_json_native_operation() {
    let lab = Lab::new();
    let fixture = lab.fixture(
        "turn",
        &scenario_path("11-compact"),
        &fake_harness(),
        Start::Fresh,
    );
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct
            .session
            .control(SessionControl::IdleCompact {
                config: model_config(),
                instructions: None,
                objectives: None,
            })
            .await
            .unwrap(),
        ControlOutcome::Compaction(Admission::Accepted)
    );
    let signals = direct.until(|signals| !settled(signals).is_empty()).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    direct.close().await;
}

#[tokio::test]
async fn an_unconfirmed_compaction_fails() {
    let run = run(Setup::slot("12-compact-unconfirmed", Slot::Compact)).await;
    assert_eq!(
        settled(&run.recorded.signals),
        [&TurnOutcome::Failed {
            message: "Claude Code did not confirm context compaction".into(),
            auth_required: false,
            unavailable: None,
        }]
    );
}

#[tokio::test]
async fn a_real_compaction_completes_and_reports_the_rebuilt_context() {
    let lab = Lab::new();
    let fixture = lab.fixture(
        "turn",
        &scenario_path("45-compact-capture"),
        &fake_harness(),
        Start::Fresh,
    );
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
    let report = event(HarnessEvent::Context {
        used: Some(32_625),
        window: Some(500_000),
    });
    let signals = direct.until(|signals| signals.contains(&report)).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Completed], "{signals:#?}");
    let compacting = position(
        &signals,
        &event(HarnessEvent::Status {
            text: "Compacting context…".into(),
        }),
    );
    let compacted = position(
        &signals,
        &event(HarnessEvent::Status {
            text: "Compacted context".into(),
        }),
    );
    let end = position_of(&signals, |signal| {
        matches!(signal, HarnessSignal::TurnSettled { .. })
    });
    assert!(
        compacting < compacted && compacted < end && end < position(&signals, &report),
        "{signals:#?}"
    );
    assert_eq!(
        count(&signals, |s| matches!(
            s,
            HarnessSignal::Event(HarnessEvent::MessageDelta { .. })
        )),
        0,
        "{signals:#?}"
    );
    direct.close().await;
}
