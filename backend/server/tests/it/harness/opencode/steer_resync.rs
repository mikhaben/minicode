use super::*;

#[tokio::test]
async fn a_steer_delivered_in_an_sse_gap_is_reconciled_before_idle() {
    let direct = Direct::new();
    let scenario = steer_resync_scenario(&direct, SteerGap::Consumed);
    let mut req = direct
        .lab
        .request("steer-resync", &scenario, model(), Start::Fresh);
    req.env
        .0
        .insert("MINICODE_TEST_PAUSE".into(), "opencode.steer-gap".into());
    let opened = open(req).await.expect("open");
    let mut seen = collect(opened.signals);
    let session = opened.session;
    assert_eq!(
        session.submit(prompt("contract steer")).await,
        Admission::Accepted
    );
    assert_eq!(
        session
            .steer(SteerInput {
                text: "contract steer more".into(),
                attachments: vec![]
            })
            .await
            .expect("steer"),
        Admission::Accepted
    );
    gap_release(&direct, "opencode.steer-gap");
    let result = tokio::time::timeout(TIMEOUT, wait_for(&mut seen, is_settled)).await;
    if result.is_err() {
        session.close().await;
    }
    let signals = result.expect("consumed steer must not hold idle forever");
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    assert_eq!(
        session.submit(prompt("after gap")).await,
        Admission::Accepted
    );
    let signals = tokio::time::timeout(
        TIMEOUT,
        seen.wait_for(|signals| settled(signals).len() == 2),
    )
    .await
    .expect("next turn completes")
    .expect("signals")
    .clone();
    assert_eq!(
        settled(&signals),
        [&TurnOutcome::Completed, &TurnOutcome::Completed]
    );
    session.close().await;
}

#[tokio::test]
async fn steer_resync_waits_for_an_in_flight_http_admission() {
    let direct = Direct::new();
    let scenario = steer_resync_scenario(&direct, SteerGap::Admission);
    let mut req = direct
        .lab
        .request("gap-admission", &scenario, model(), Start::Fresh);
    req.env.0.insert(
        "MINICODE_TEST_PAUSE".into(),
        "opencode.admission-gap".into(),
    );
    let opened = open(req).await.expect("open");
    let mut seen = collect(opened.signals);
    let session = opened.session;
    assert_eq!(
        session.submit(prompt("contract steer")).await,
        Admission::Accepted
    );
    let steering = Arc::clone(&session);
    let admission = tokio::spawn(async move {
        steering
            .steer(SteerInput {
                text: "contract steer more".into(),
                attachments: vec![],
            })
            .await
    });
    let signals = tokio::time::timeout(TIMEOUT, wait_for(&mut seen, |signal| matches!(signal, HarnessSignal::Event(HarnessEvent::MessageDelta {text}) if text == "Admission still pending"))).await.expect("reopened stream is live while HTTP remains pending");
    assert!(settled(&signals).is_empty());
    assert!(!admission.is_finished());
    gap_release(&direct, "opencode.admission-gap");
    assert_eq!(
        tokio::time::timeout(TIMEOUT, admission)
            .await
            .expect("HTTP admission answers")
            .expect("steer task")
            .expect("steer"),
        Admission::Accepted
    );
    let signals = tokio::time::timeout(TIMEOUT, wait_for(&mut seen, is_settled))
        .await
        .expect("deferred resync settles after admission");
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    session.close().await;
}

#[tokio::test]
async fn steer_resync_preserves_pending_running_and_permission_work() {
    for case in [
        SteerGap::Pending,
        SteerGap::Running,
        SteerGap::Permission,
        SteerGap::LiveDelivery,
    ] {
        let direct = Direct::new();
        let scenario = steer_resync_scenario(&direct, case);
        let mut req = direct
            .lab
            .request("gap-controls", &scenario, model(), Start::Fresh);
        req.env.0.insert(
            "MINICODE_TEST_PAUSE".into(),
            "opencode.steer-gap,opencode.resync-tail,opencode.lookup-race,opencode.snapshot-applied".into(),
        );
        let opened = open(req).await.expect("open");
        let mut seen = collect(opened.signals);
        let session = opened.session;
        assert_eq!(
            session.submit(prompt("contract steer")).await,
            Admission::Accepted
        );
        assert_eq!(
            session
                .steer(SteerInput {
                    text: "contract steer more".into(),
                    attachments: vec![]
                })
                .await
                .expect("steer"),
            Admission::Accepted
        );
        gap_release(&direct, "opencode.steer-gap");
        if matches!(case, SteerGap::LiveDelivery) {
            tokio::time::timeout(TIMEOUT, wait_for(&mut seen, |signal| matches!(signal, HarnessSignal::Event(HarnessEvent::MessageDelta {text}) if text == "Live delivery"))).await.expect("live delivery raced lookup");
            gap_release(&direct, "opencode.lookup-race");
        }
        let signals = tokio::time::timeout(TIMEOUT, wait_for(&mut seen, |signal| matches!(signal, HarnessSignal::Event(HarnessEvent::RetryUpdated {text:Some(text)}) if text.contains("Snapshot retained")))).await.unwrap_or_else(|_| panic!("{case:?}: snapshot did not apply; signals={:?}; log={}", *seen.borrow(), std::fs::read_to_string(direct.lab.path("gap-controls.log")).expect("log")));
        assert!(settled(&signals).is_empty(), "{case:?}: {signals:?}");
        if matches!(case, SteerGap::Pending) {
            gap_release(&direct, "opencode.snapshot-applied");
            let signals = tokio::time::timeout(TIMEOUT, wait_for(&mut seen, |signal| matches!(signal, HarnessSignal::Event(HarnessEvent::MessageDelta {text}) if text == "Still pending"))).await.expect("old completion handled");
            assert!(
                settled(&signals).is_empty(),
                "native-pending input still holds completion"
            );
        }
        if matches!(case, SteerGap::Permission) {
            session
                .respond(
                    RequestId("per_gap".into()),
                    InteractionReply::Approval(PermissionDecision::Allow),
                )
                .await
                .expect("pending permission remains answerable");
        } else {
            gap_release(&direct, "opencode.resync-tail");
        }
        let signals = tokio::time::timeout(TIMEOUT, wait_for(&mut seen, is_settled))
            .await
            .expect("new terminal completes");
        assert_eq!(settled(&signals), [&TurnOutcome::Completed], "{case:?}");
        session.close().await;
    }
}

#[tokio::test]
async fn steer_resync_missing_malformed_or_failed_lookup_is_not_delivery() {
    for case in [
        SteerGap::Missing,
        SteerGap::MalformedInbox,
        SteerGap::WrongMessage,
        SteerGap::FailedLookup,
    ] {
        let direct = Direct::new();
        let scenario = steer_resync_scenario(&direct, case);
        let mut req = direct
            .lab
            .request("gap-errors", &scenario, model(), Start::Fresh);
        req.env
            .0
            .insert("MINICODE_TEST_PAUSE".into(), "opencode.steer-gap".into());
        let opened = open(req).await.expect("open");
        let mut seen = collect(opened.signals);
        let session = opened.session;
        assert_eq!(
            session.submit(prompt("contract steer")).await,
            Admission::Accepted
        );
        assert_eq!(
            session
                .steer(SteerInput {
                    text: "contract steer more".into(),
                    attachments: vec![]
                })
                .await
                .expect("steer"),
            Admission::Accepted
        );
        gap_release(&direct, "opencode.steer-gap");
        let signals = tokio::time::timeout(TIMEOUT, wait_for(&mut seen, is_settled))
            .await
            .expect("lookup failure is explicit");
        assert!(
            matches!(settled(&signals).as_slice(), [TurnOutcome::Failed {message,..}] if message.starts_with("Could not reconcile OpenCode input:")),
            "{case:?}: {signals:?}"
        );
        session.close().await;
    }
}
