use super::*;

#[tokio::test]
async fn a_rewind_pages_past_steers_to_the_turns_prompt() {
    let direct = Direct::new();
    let opened = open(direct.request("40-rewind-past-steer", model(), Start::Fresh))
        .await
        .expect("open");
    let session = opened.session;
    let outcome = session
        .control(SessionControl::Rewind {
            provider_turn_id: None,
        })
        .await;
    assert!(
        matches!(outcome, Ok(ControlOutcome::Rewound { .. })),
        "{outcome:?}"
    );
    let log = direct.log();
    let pages: Vec<&str> = requests(&log)
        .iter()
        .filter(|request| request.path.ends_with("/message"))
        .map(|request| request.query.as_str())
        .collect();
    assert_eq!(pages.len(), 2, "{pages:?}");
    assert!(!pages[1].contains("order="), "{pages:?}");
    session.close().await;
}

#[tokio::test]
async fn a_silent_prompt_fails_at_the_stall_bound() {
    let direct = Direct::new();
    let opened = open(direct.request("27-stall", model(), Start::Fresh))
        .await
        .expect("open");
    let mut seen = collect(opened.signals);
    let session = opened.session;
    assert_eq!(
        session.submit(prompt("contract turn")).await,
        Admission::Accepted
    );
    tokio::time::pause();
    let signals = wait_for(&mut seen, is_settled).await;
    tokio::time::resume();
    let message = failure(&signals);
    assert!(
        message.ends_with("opencode_stall_ms=60000, asked for 60000"),
        "{message}"
    );
    session.close().await;
}

#[tokio::test]
async fn a_dropped_stream_is_reopened_and_the_turn_goes_on() {
    let direct = Direct::new();
    let opened = open(direct.request("28-reconnect", model(), Start::Fresh))
        .await
        .expect("open");
    let process = opened.process.clone();
    let mut seen = collect(opened.signals);
    let session = opened.session;
    assert_eq!(
        session.submit(prompt("contract turn")).await,
        Admission::Accepted
    );
    let signals = wait_for(&mut seen, is_settled).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    let text: String = events(&signals)
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::MessageDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "Before and after");
    let streams = requests(&direct.log())
        .iter()
        .filter(|request| request.path.ends_with("/event"))
        .count();
    assert_eq!(streams, 2, "the stream wasn't reopened once");
    assert_eq!(starts(&direct.log()).len(), 1, "the server was replaced");
    assert!(process.is_some());
    session.close().await;
}

#[tokio::test]
async fn a_quiet_reopened_stream_resyncs_a_turn_wholly_lost_in_the_gap() {
    let direct = Direct::new();
    let mut req = direct.request("35-resync-idle", model(), Start::Fresh);
    req.env
        .0
        .insert("MINICODE_TEST_PAUSE".into(), "opencode.resync".into());
    let opened = open(req).await.expect("open");
    let mut seen = collect(opened.signals);
    let session = opened.session;
    assert_eq!(
        session.submit(prompt("contract turn")).await,
        Admission::Accepted
    );
    let release = direct.lab.path("pause/opencode.resync.release");
    std::fs::create_dir_all(release.parent().expect("pause folder")).expect("pause folder");
    std::fs::write(release, b"").expect("release gap");
    let signals = tokio::time::timeout(TIMEOUT, wait_for(&mut seen, is_settled))
        .await
        .expect("idle from status settles the quiet stream");
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    session.close().await;
}

#[tokio::test]
async fn a_run_opencode_starts_itself_is_a_wake() {
    let direct = Direct::new();
    let mut req = direct.request("36-self-started", model(), Start::Fresh);
    req.env
        .0
        .insert("MINICODE_TEST_PAUSE".into(), "opencode.wake".into());
    let opened = open(req).await.expect("open");
    let mut seen = collect(opened.signals);
    let session = opened.session;
    assert_eq!(
        session.submit(prompt("contract turn")).await,
        Admission::Accepted
    );
    wait_for(&mut seen, is_settled).await;
    let release = direct.lab.path("pause/opencode.wake.release");
    std::fs::create_dir_all(release.parent().expect("pause folder")).expect("pause folder");
    std::fs::write(release, b"").expect("release the wake");
    let signals = seen
        .wait_for(|signals| settled(signals).len() == 2)
        .await
        .expect("the stream")
        .clone();
    assert_eq!(
        settled(&signals),
        [&TurnOutcome::Completed, &TurnOutcome::Completed]
    );
    let started = signals
        .iter()
        .position(|signal| {
            *signal
                == HarnessSignal::TurnStarted {
                    wake: Wake {
                        reason: WakeReason::Harness,
                        summary: None,
                    },
                }
        })
        .expect("a wake");
    let first = signals.iter().position(is_settled).expect("a settle");
    assert!(first < started, "{signals:#?}");
    assert!(
        signals[started..].contains(&HarnessSignal::Event(HarnessEvent::MessageDelta {
            text: "The subagent finished.".into()
        }))
    );
    session.close().await;
}

#[tokio::test]
async fn a_stream_that_keeps_ending_fails_at_the_reconnect_bound() {
    let direct = Direct::new();
    let mut req = direct.request("29-reconnect-limit", model(), Start::Fresh);
    req.reconnect_delay = Some(Duration::ZERO);
    let opened = open(req).await.expect("open");
    let mut seen = collect(opened.signals);
    let session = opened.session;
    assert_eq!(
        session.submit(prompt("contract turn")).await,
        Admission::Accepted
    );
    wait_for(&mut seen, |signal| {
        matches!(
            signal,
            HarnessSignal::Event(HarnessEvent::MessageDelta { .. })
        )
    })
    .await;
    let signals = wait_for(&mut seen, |signal| {
        matches!(signal, HarnessSignal::Exited { .. })
    })
    .await;
    let message = failure(&signals);
    assert_eq!(
        message,
        "OpenCode event stream ended unexpectedly. opencode_sse_reconnects=40, asked for 41"
    );
    let streams = requests(&direct.log())
        .iter()
        .filter(|request| request.path.ends_with("/event"))
        .count();
    assert_eq!(streams, 41, "the first stream and forty reopenings");
    session.close().await;
}
