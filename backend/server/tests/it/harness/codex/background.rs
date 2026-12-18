use super::*;

fn backgrounds(signals: &[HarnessSignal]) -> Vec<&Vec<String>> {
    signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::BackgroundUpdated { tasks, .. }) => Some(tasks),
            _ => None,
        })
        .collect()
}

fn news(signals: &[HarnessSignal]) -> Vec<&str> {
    signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::BackgroundFinished { summary } => Some(summary.as_str()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_command_that_finishes_after_its_turn_is_news_for_the_agent() {
    let lab = Lab::new();
    let fixture = lab.fixture(
        "turn",
        &scenario_path("42-terminal-finishes-after-settle"),
        Start::Fresh,
    );
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct
            .session
            .submit(prompt("run the tests in the background"))
            .await,
        Admission::Accepted
    );
    let signals = direct.until(|signals| !news(signals).is_empty()).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    assert_eq!(
        news(&signals),
        [
            "Background command failed (exit 1): npm test\n\nOutput tail:\n\
          PASS src/a.test.ts\nFAIL src/app.test.ts\nTests: 1 failed, 4 passed"
        ]
    );
    assert_eq!(
        backgrounds(&signals),
        [&vec!["npm test".to_owned()], &Vec::<String>::new()],
        "{signals:#?}"
    );
    let end = position_of(&signals, |signal| {
        matches!(signal, HarnessSignal::TurnSettled { .. })
    });
    let listed = position_of(
        &signals,
        |signal| matches!(signal, HarnessSignal::Event(HarnessEvent::BackgroundUpdated { tasks, .. }) if !tasks.is_empty()),
    );
    assert!(listed < end, "{signals:#?}");
    let wake = prompt("<minicode kind=\"background\">…</minicode>");
    assert_eq!(direct.session.submit(wake).await, Admission::Accepted);
    let signals = direct.until(|signals| settled(signals).len() == 2).await;
    assert!(signals.contains(&delta("One test failed: src/app.test.ts.")));
    assert_eq!(news(&signals).len(), 1);
    direct.close().await;
}

#[tokio::test]
async fn a_stop_ends_the_commands_of_earlier_turns_without_news() {
    let lab = Lab::new();
    let fixture = lab.fixture(
        "turn",
        &scenario_path("43-stop-ends-earlier-terminal"),
        Start::Fresh,
    );
    let log = lab.path("turn.log");
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct
            .session
            .submit(prompt("run the tests in the background"))
            .await,
        Admission::Accepted
    );
    direct.until(|signals| settled(signals).len() == 1).await;
    assert_eq!(
        direct.session.submit(prompt("look at them")).await,
        Admission::Accepted
    );
    direct
        .until(|signals| signals.contains(&delta("Looking at the tests.")))
        .await;
    assert_eq!(direct.session.interrupt().await, Ok(()));
    let signals = direct.until(|signals| settled(signals).len() == 2).await;
    assert_eq!(
        settled(&signals),
        [&TurnOutcome::Completed, &TurnOutcome::Cancelled]
    );
    assert!(news(&signals).is_empty(), "{signals:#?}");
    assert_eq!(
        sent(
            &scenario::read_log(&log).expect("log"),
            "thread/backgroundTerminals/terminate"
        ),
        [json!({"threadId": THREAD, "processId": "4242"})]
    );
    direct.close().await;
}

#[tokio::test]
async fn a_stop_between_turns_terminates_the_command_and_holds_back_its_news() {
    let lab = Lab::new();
    let fixture = lab.fixture(
        "turn",
        &scenario_path("44-stop-between-turns"),
        Start::Fresh,
    );
    let log = lab.path("turn.log");
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct
            .session
            .submit(prompt("run the tests in the background"))
            .await,
        Admission::Accepted
    );
    direct.until(|signals| settled(signals).len() == 1).await;
    assert_eq!(direct.session.interrupt().await, Ok(()));
    let signals = direct
        .until(|signals| {
            backgrounds(signals)
                .last()
                .is_some_and(|tasks| tasks.is_empty())
        })
        .await;
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    assert!(news(&signals).is_empty(), "{signals:#?}");
    assert_eq!(
        sent(
            &scenario::read_log(&log).expect("log"),
            "thread/backgroundTerminals/terminate"
        ),
        [json!({"threadId": THREAD, "processId": "4242"})]
    );
    direct.close().await;
}

mod process_tree {
    use super::*;

    #[tokio::test]
    async fn stop_leaves_no_background_terminal() {
        let lab = Lab::new();
        let fixture = lab.fixture(
            "turn",
            &scenario_path("35-background-terminal"),
            Start::Fresh,
        );
        let log = lab.path("turn.log");
        let mut direct = Direct::open(fixture.request).await;
        assert_eq!(
            direct.session.submit(prompt("start the dev server")).await,
            Admission::Accepted
        );
        direct
            .until(|signals| signals.contains(&delta("Starting the dev server.")))
            .await;
        let records = scenario::read_log(&log).expect("log");
        let [dev_server] = records
            .iter()
            .filter_map(|record| match record {
                FakeLogRecord::Grandchild {
                    fake_grandchild, ..
                } => Some(*fake_grandchild),
                _ => None,
            })
            .collect::<Vec<_>>()[..]
        else {
            panic!("one background terminal in {records:?}");
        };
        assert!(process_alive(dev_server).await.expect("ps"));
        assert_eq!(direct.session.interrupt().await, Ok(()));
        let signals = direct.until(|signals| !settled(signals).is_empty()).await;
        assert_eq!(settled(&signals), [&TurnOutcome::Cancelled]);
        assert!(
            !process_alive(dev_server).await.expect("ps"),
            "the dev server {dev_server} outlived the Stop"
        );
        assert!(!has_error(&signals), "{signals:#?}");
        assert_eq!(
            sent(
                &scenario::read_log(&log).expect("log"),
                "thread/backgroundTerminals/terminate"
            ),
            [json!({"threadId": THREAD, "processId": "4242"})]
        );
        direct.close().await;
    }
}

const NO_COMPLETION: &str = "Codex Stop (no native completion)";

#[tokio::test]
async fn an_acknowledged_stop_without_completion_retires_the_process() {
    let lab = Lab::new();
    let fixture = lab.fixture(
        "turn",
        &scenario_path("48-stop-without-completion"),
        Start::Fresh,
    );
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct.session.submit(prompt("count")).await,
        Admission::Accepted
    );
    direct
        .until(|signals| signals.contains(&delta("Counting.")))
        .await;
    let session = direct.session.clone();
    let stopping = tokio::spawn(async move { session.interrupt().await });
    direct
        .until(|signals| {
            signals
                .iter()
                .any(|signal| matches!(signal, HarnessSignal::Event(HarnessEvent::Context { .. })))
        })
        .await;
    tokio::time::pause();
    let signals = direct
        .seen
        .wait_for(|seen| !settled(&seen.signals).is_empty())
        .await
        .expect("the signal stream")
        .signals
        .clone();
    tokio::time::resume();
    assert!(
        matches!(
            settled(&signals).as_slice(),
            [TurnOutcome::FailedBy {
                cause: HarnessError::TimedOut { what: NO_COMPLETION, after },
                ..
            }] if *after == Duration::from_secs(10)
        ),
        "{signals:#?}"
    );
    assert!(
        signals
            .iter()
            .any(|signal| matches!(signal, HarnessSignal::Exited { .. })),
        "the process retires: {signals:#?}"
    );
    assert_eq!(stopping.await.expect("the stop"), Ok(()));
    assert!(matches!(
        direct.session.submit(prompt("again")).await,
        Admission::Rejected { .. }
    ));
    direct.close().await;

    let mut reopened = lab.fixture(
        "reopen",
        &scenario_path("50-resume-after-retired-stop"),
        Start::Resume,
    );
    reopened.request.resume = Some(ResumeRef(THREAD.into()));
    let mut direct = Direct::open(reopened.request).await;
    let signals = direct.turn(prompt("again")).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    assert_eq!(message_text(&signals), "Back on track.");
    direct.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_takes_a_new_prompt_after_a_stop_without_completion() {
    let flow = Flow::with_fake(
        Fake::new(
            "codex",
            &[
                "codex/48-stop-without-completion.jsonl",
                "codex/50-resume-after-retired-stop.jsonl",
            ],
        ),
        &[],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let params = json!({ "projectId": project.id, "harness": "codex",
        "model": "codex:gpt-5.6", "runtimeMode": "supervised" });
    let session = command::<SessionsCreate>(&client, "create", params)
        .await
        .unwrap()
        .session_id;
    let mut follower = Follower::new(&client, &session).await;
    let text = |value: &minicode_protocol::sessions::HostSession, wanted: &str| {
        serde_json::to_string(value).unwrap().contains(wanted)
    };
    command::<SessionsSend>(
        &client,
        "send",
        json!({ "sessionId": session, "text": "Count" }),
    )
    .await
    .unwrap();
    follower
        .until("the turn's text", |value| text(value, "Counting."))
        .await;
    command::<minicode_protocol::sessions::SessionsCancel>(
        &client,
        "stop",
        json!({ "sessionId": session }),
    )
    .await
    .unwrap();
    follower
        .until_past_quiet("the visible failure", 2, |value| {
            idle(value) && text(value, NO_COMPLETION)
        })
        .await;
    command::<SessionsSend>(
        &client,
        "again",
        json!({ "sessionId": session, "text": "Again" }),
    )
    .await
    .unwrap();
    follower
        .until("the next turn", |value| {
            idle(value) && text(value, "Back on track.")
        })
        .await;
}

#[tokio::test]
async fn several_terminals_within_their_budgets_stop_past_one_budget_in_total() {
    let lab = Lab::new();
    let points = [
        "codex.terminal_1_held",
        "codex.terminal_2_held",
        "codex.terminal_3_held",
    ];
    let mut fixture = lab.fixture(
        "turn",
        &scenario_path("49-stop-several-terminals"),
        Start::Fresh,
    );
    fixture
        .request
        .env
        .0
        .insert(PAUSE_ENV.into(), points.join(",").into());
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct.session.submit(prompt("serve")).await,
        Admission::Accepted
    );
    direct
        .until(|signals| signals.contains(&delta("Three servers.")))
        .await;
    let (release_clock, held) = std::sync::mpsc::channel::<()>();
    let (entered, waiting) = tokio::sync::oneshot::channel();
    let clock_hold = tokio::task::spawn_blocking(move || {
        entered.send(()).unwrap();
        let _ = held.recv();
    });
    waiting.await.unwrap();
    tokio::time::pause();
    let session = direct.session.clone();
    let stopping = tokio::spawn(async move { session.interrupt().await });
    for point in points {
        let reached = lab.pause_file(point, "reached");
        tokio::task::spawn_blocking(move || crate::support::daemon::wait_for_file(&reached))
            .await
            .expect("the fake reaches the terminal");
        tokio::time::advance(Duration::from_secs(9)).await;
        std::fs::write(lab.pause_file(point, "release"), b"").expect("release the fake");
    }
    assert_eq!(stopping.await.expect("the stop"), Ok(()));
    let signals = direct
        .seen
        .wait_for(|seen| !settled(&seen.signals).is_empty())
        .await
        .expect("the signal stream")
        .signals
        .clone();
    release_clock.send(()).unwrap();
    clock_hold.await.unwrap();
    tokio::time::resume();
    assert_eq!(settled(&signals), [&TurnOutcome::Cancelled], "{signals:#?}");
    direct.close().await;
}
