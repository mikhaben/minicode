use super::*;
use crate::support::pause::wait_for;

const HELD: &str = "pi-replacement";

fn first_process(turns: &[&str]) -> Vec<String> {
    let mut lines = state_lines("pi-s1", MODEL, "medium").to_vec();
    for text in turns {
        lines.extend(turn_lines(text));
    }
    lines
}

fn resumed_process(held: bool, turns: &[&str]) -> Vec<String> {
    let mut lines = vec![expect_args(&["--session", "pi-s1"])];
    if held {
        lines.push(json!({ "pause": HELD }).to_string());
    }
    lines.extend(state_lines("pi-s1", MODEL, "medium"));
    for text in turns {
        lines.extend(turn_lines(text));
    }
    lines
}

fn aborted_process() -> Vec<String> {
    let mut lines = resumed_process(true, &[]);
    lines.extend([
        json!({"expect_stdin": {"type": "prompt", "message": "second"}}).to_string(),
        json!({"respond": {"type": "response", "id": "$id", "command": "prompt", "success": true, "data": {"disposition": "started"}}}).to_string(),
        json!({"expect_stdin": {"type": "abort"}}).to_string(),
        json!({"respond": {"type": "response", "id": "$id", "command": "abort", "success": true}}).to_string(),
        json!({"emit": {"type": "agent_end", "willRetry": false}}).to_string(),
        json!({"expect_stdin": {"type": "get_state"}}).to_string(),
        json!({"respond": {"type": "response", "id": "$id", "command": "get_state", "success": true, "data": {"isStreaming": false, "isCompacting": false, "pendingMessageCount": 0}}}).to_string(),
        json!({"expect_stdin": {"type": "get_session_stats"}}).to_string(),
        json!({"respond": {"type": "response", "id": "$id", "command": "get_session_stats", "success": true, "data": {}}}).to_string(),
    ]);
    lines
}

fn exits(signals: &[HarnessSignal]) -> usize {
    signals
        .iter()
        .filter(|signal| matches!(signal, HarnessSignal::Exited { .. }))
        .count()
}

fn session_args(lab: &Lab) -> Vec<Option<String>> {
    lab.starts("turn")
        .into_iter()
        .map(|(args, _)| {
            let at = args.iter().position(|arg| arg == "--session")?;
            args.get(at + 1).cloned()
        })
        .collect()
}

#[tokio::test]
async fn the_same_config_keeps_one_process_for_both_turns() {
    let lab = Lab::new();
    let dir = lab.scenarios("same", &[first_process(&["first", "second"])]);
    let mut run = open(&lab, "turn", &dir, full_access()).await;
    for (count, text) in ["first", "second"].into_iter().enumerate() {
        assert_eq!(
            run.submit(input(text, full_access())).await,
            Admission::Accepted
        );
        run.settled(count + 1).await;
    }
    assert_eq!(exits(&run.signals()), 0);
    let signals = run.close().await;
    assert_eq!(outcomes(&signals), [&completed(), &completed()]);
    assert_eq!(session_args(&lab), [None]);
}

#[tokio::test]
async fn a_changed_config_replaces_the_process_on_the_same_conversation() {
    let lab = Lab::new();
    let dir = lab.scenarios(
        "changed",
        &[
            first_process(&["first"]),
            resumed_process(false, &["second"]),
        ],
    );
    let mut run = open(&lab, "turn", &dir, full_access()).await;
    assert_eq!(
        run.submit(input("first", full_access())).await,
        Admission::Accepted
    );
    run.settled(1).await;
    assert_eq!(
        run.submit(input("second", config())).await,
        Admission::Accepted
    );
    run.settled(2).await;
    assert_eq!(exits(&run.signals()), 0);
    let signals = run.close().await;
    assert_eq!(outcomes(&signals), [&completed(), &completed()]);
    assert_eq!(session_args(&lab), [None, Some("pi-s1".to_owned())]);
}

#[tokio::test]
async fn a_stop_during_replacement_settles_the_turn_without_reopening_the_conversation() {
    let lab = Lab::new();
    let dir = lab.scenarios("stopped", &[first_process(&["first"]), aborted_process()]);
    let mut request = lab.request("turn", &dir, full_access());
    request
        .env
        .0
        .insert("MINICODE_TEST_PAUSE".into(), HELD.into());
    let mut run = Run::open(harness().as_ref(), request).await;
    assert_eq!(
        run.submit(input("first", full_access())).await,
        Admission::Accepted
    );
    run.settled(1).await;
    let session = Arc::clone(&run.session);
    let submitted = tokio::spawn(async move { session.submit(input("second", config())).await });
    wait_for(&lab.path("pause").join(format!("{HELD}.reached")), true).await;
    let stopper = Arc::clone(&run.session);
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
    assert!(interrupt.is_ok(), "{interrupt:?}");
    let before_close = run
        .until("the stopped process exits", |s| exits(s) == 1)
        .await;
    assert_eq!(
        before_close[before_close.len() - 2..],
        [
            HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Cancelled
            },
            HarnessSignal::Exited {
                code: None,
                signal: Some(15)
            },
        ]
    );
    let signals = run.close().await;
    assert_eq!(outcomes(&signals), [&completed(), &TurnOutcome::Cancelled]);
    assert_eq!(session_args(&lab), [None, Some("pi-s1".to_owned())]);
    let second: Vec<Value> = lab
        .stdin("turn")
        .into_iter()
        .skip(4)
        .map(|line| line["type"].clone())
        .collect();
    assert_eq!(second, ["get_state", "prompt", "abort"]);
}
