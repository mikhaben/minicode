use super::*;

#[tokio::test]
async fn steer_joins_the_running_turn() {
    let run = run(Setup::slot("12-steer", Slot::Steer)).await;
    let signals = &run.recorded.signals;
    assert_eq!(settled(signals), [&TurnOutcome::Completed]);
    assert_eq!(message_text(signals), "Working, with the steer.");
    assert_eq!(
        count(signals, |s| matches!(
            s,
            HarnessSignal::Event(HarnessEvent::TurnStarted { .. })
        )),
        1
    );
}

#[tokio::test]
async fn a_steer_codex_refuses_is_certainly_refused() {
    let lab = Lab::new();
    let fixture = lab.fixture("turn", &scenario_path("32-steer-refused"), Start::Fresh);
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct.session.submit(prompt("finish")).await,
        Admission::Accepted
    );
    direct
        .until(|signals| signals.contains(&delta("Almost done")))
        .await;
    let steer = SteerInput {
        text: "one more thing".into(),
        attachments: Vec::new(),
    };
    assert_eq!(
        direct.session.steer(steer.clone()).await,
        Ok(Admission::rejected_by(HarnessError::Failed {
            message: "expected active turn id `turn_1` but found none".into()
        }))
    );
    direct.until(|signals| !settled(signals).is_empty()).await;
    assert_eq!(
        direct.session.steer(steer).await,
        Ok(Admission::rejected("no running turn to steer"))
    );
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).expect("log");
    assert_eq!(sent(&log, "turn/start").len(), 1, "{log:?}");
    assert_eq!(sent(&log, "turn/steer").len(), 1, "{log:?}");
}

#[tokio::test]
async fn compaction_settles_on_turn_completed() {
    let run = run(Setup::slot("13-compact", Slot::Compact)).await;
    let signals = &run.recorded.signals;
    assert_eq!(settled(signals), [&TurnOutcome::Completed]);
    assert_eq!(
        count(signals, |s| matches!(
            s,
            HarnessSignal::Event(HarnessEvent::TurnStarted { .. })
        )),
        0
    );
    assert_eq!(
        sent(&run.log, "thread/compact/start"),
        [json!({"threadId": THREAD})]
    );
    assert!(
        signals.contains(&event(HarnessEvent::Context {
            used: Some(16_311),
            window: Some(448_400),
        })),
        "{signals:#?}"
    );
}

#[tokio::test]
async fn idle_compaction_uses_the_existing_thread() {
    let lab = Lab::new();
    let fixture = lab.fixture("turn", &scenario_path("13-compact"), Start::Fresh);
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
    let log = scenario::read_log(&lab.path("turn.log")).unwrap();
    assert_eq!(
        sent(&log, "thread/compact/start"),
        [json!({"threadId":THREAD})]
    );
    assert!(sent(&log, "turn/start").is_empty());
}
