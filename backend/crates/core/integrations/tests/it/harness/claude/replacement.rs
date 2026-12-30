use super::*;
use crate::support::pause::wait_for;
use minicode_harness::api::ExitReceipt;

const HELD: &str = "claude-replacement";

fn turns(count: usize) -> Vec<String> {
    let mut lines = turn_opening()[..2].to_vec();
    for _ in 0..count {
        lines.extend(turn_opening()[2..].iter().cloned());
        lines.extend(turn_closing());
    }
    lines
}

fn one_turn() -> Vec<String> {
    let mut lines = turn_opening();
    lines.extend(turn_closing());
    lines
}

fn effort() -> TurnConfig {
    TurnConfig {
        model_settings: [("effort".into(), "max".into())].into(),
        ..model_config()
    }
}

fn exits(signals: &[HarnessSignal]) -> usize {
    count(signals, |signal| {
        matches!(signal, HarnessSignal::Exited { .. })
    })
}

fn conversations(lab: &Lab) -> Vec<(&'static str, String)> {
    let log = scenario::read_log(&lab.path("turn.log")).expect("log");
    started(&log)
        .into_iter()
        .map(|(_, args)| {
            let flag = ["--session-id", "--resume"]
                .into_iter()
                .find(|flag| args.iter().any(|arg| arg == flag))
                .expect("a conversation flag");
            let at = args.iter().position(|arg| arg == flag).expect("flag");
            (flag, args[at + 1].clone())
        })
        .collect()
}

async fn two_turns(lab: &Lab, path: &Path, second: TurnConfig) -> Vec<HarnessSignal> {
    let fixture = lab.fixture("turn", path, &fake_harness(), Start::Fresh);
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct.session.submit(prompt("first")).await,
        Admission::Accepted
    );
    direct.until(|signals| settled(signals).len() == 1).await;
    assert_eq!(
        direct.session.submit(turn_with("second", second)).await,
        Admission::Accepted
    );
    let signals = direct.until(|signals| settled(signals).len() == 2).await;
    direct.close().await;
    signals
}

fn assert_one_conversation(signals: &[HarnessSignal]) {
    assert_eq!(
        settled(signals),
        [&TurnOutcome::Completed, &TurnOutcome::Completed]
    );
    assert_eq!(exits(signals), 0, "{signals:#?}");
    for signal in signals {
        if let HarnessSignal::Bound { resume, .. } = signal {
            assert_eq!(resume, &ResumeRef(SESSION_ID.into()));
        }
    }
}

#[tokio::test]
async fn the_same_config_keeps_one_process_for_both_turns() {
    let lab = Lab::new();
    let path = lab.scenario("same", &turns(2));
    let signals = two_turns(&lab, &path, model_config()).await;
    assert_one_conversation(&signals);
    assert_eq!(
        conversations(&lab),
        [("--session-id", SESSION_ID.to_owned())]
    );
}

#[tokio::test]
async fn a_changed_config_replaces_the_process_on_the_same_conversation() {
    let lab = Lab::new();
    let path = lab.scenarios("changed", &[one_turn(), one_turn()]);
    let signals = two_turns(&lab, &path, effort()).await;
    assert_one_conversation(&signals);
    assert_eq!(
        conversations(&lab),
        [
            ("--session-id", SESSION_ID.to_owned()),
            ("--resume", SESSION_ID.to_owned())
        ]
    );
}

fn stopped_turn() -> Vec<String> {
    let mut lines = turn_opening();
    lines.extend([
        json!({"expect_stdin": {"type": "control_request", "request": {"subtype": "interrupt"}}})
            .to_string(),
        json!({"emit": {"type": "result", "subtype": "error_during_execution", "is_error": true, "terminal_reason": "aborted_streaming", "session_id": SESSION_ID}}).to_string(),
        json!({"emit": {"type": "system", "subtype": "session_state_changed", "state": "idle", "session_id": SESSION_ID}}).to_string(),
        json!({"exit": 0}).to_string(),
    ]);
    lines
}

#[tokio::test]
async fn a_stop_during_replacement_stops_the_turn_on_the_incoming_process() {
    let lab = Lab::new();
    let mut second = vec![json!({ "pause": HELD }).to_string()];
    second.extend(stopped_turn());
    let path = lab.scenarios("stopped", &[one_turn(), second]);
    let mut fixture = lab.fixture("turn", &path, &fake_harness(), Start::Fresh);
    fixture
        .request
        .env
        .0
        .insert("MINICODE_TEST_PAUSE".into(), HELD.into());
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct.session.submit(prompt("first")).await,
        Admission::Accepted
    );
    direct.until(|signals| settled(signals).len() == 1).await;
    let session = Arc::clone(&direct.session);
    let submitted =
        tokio::spawn(async move { session.submit(turn_with("second", effort())).await });
    wait_for(&lab.path("pause").join(format!("{HELD}.reached")), true).await;
    let stopper = Arc::clone(&direct.session);
    let interrupted = tokio::spawn(async move { stopper.interrupt().await });
    tokio::task::yield_now().await;
    std::fs::write(lab.path("pause").join(format!("{HELD}.release")), b"").expect("release");
    let admission = tokio::time::timeout(TIMEOUT, submitted)
        .await
        .expect("submit returned")
        .expect("submit task");
    assert_eq!(admission, Admission::Accepted);
    let interrupt = tokio::time::timeout(TIMEOUT, interrupted)
        .await
        .expect("interrupt returned")
        .expect("interrupt task");
    assert_eq!(interrupt, Ok(()));
    direct.until_exited().await;
    let signals = direct.until(|_| true).await;
    let receipt = tokio::time::timeout(TIMEOUT, direct.session.close())
        .await
        .expect("close in time");
    assert_eq!(
        receipt,
        ExitReceipt {
            code: Some(0),
            signal: None
        }
    );
    assert_eq!(
        settled(&signals),
        [&TurnOutcome::Completed, &TurnOutcome::Cancelled]
    );
    let after_stop = signals
        .iter()
        .skip_while(|signal| {
            !matches!(
                signal,
                HarnessSignal::TurnSettled {
                    outcome: TurnOutcome::Cancelled
                }
            )
        })
        .skip(1)
        .filter(|signal| {
            matches!(
                signal,
                HarnessSignal::TurnSettled { .. } | HarnessSignal::Bound { .. }
            )
        })
        .count();
    assert_eq!(after_stop, 0, "{signals:#?}");
    assert_eq!(
        conversations(&lab),
        [
            ("--session-id", SESSION_ID.to_owned()),
            ("--resume", SESSION_ID.to_owned())
        ]
    );
    let interrupts = live_lines(&lab)
        .iter()
        .filter(|line| line["request"]["subtype"] == "interrupt")
        .count();
    assert_eq!(interrupts, 1);
}
