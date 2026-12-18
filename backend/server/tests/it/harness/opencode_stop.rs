use minicode_harness::api::{Admission, HarnessSignal};
use minicode_protocol::sessions::NativeExecutionState;
use tokio::sync::mpsc;

use super::opencode::{Direct, Start, is_settled, model, native_seen, open, prompt, requests};

async fn until(
    signals: &mut mpsc::Receiver<HarnessSignal>,
    seen: &mut Vec<HarnessSignal>,
    what: impl Fn(&[HarnessSignal]) -> bool,
) {
    while !what(seen) {
        seen.push(signals.recv().await.expect("the stream"));
    }
}

fn interrupted(direct: &Direct, session: &str) -> bool {
    let path = format!("/api/session/{session}/interrupt");
    requests(&direct.log())
        .iter()
        .any(|request| request.path == path)
}

#[tokio::test]
async fn a_stop_between_turns_interrupts_the_background_subagent() {
    let direct = Direct::new();
    let request = direct.request("43-idle-stop-background", model(), Start::Fresh);
    let mut opened = open(request).await.expect("open");
    let mut seen = Vec::new();
    let session = opened.session;
    assert_eq!(
        session.submit(prompt("contract turn")).await,
        Admission::Accepted
    );
    until(&mut opened.signals, &mut seen, |seen| {
        seen.iter().any(is_settled)
    })
    .await;
    assert_eq!(session.interrupt().await, Ok(()));
    assert!(interrupted(&direct, "ses_child"));
    assert!(!interrupted(&direct, "ses_1"));
    until(&mut opened.signals, &mut seen, |seen| {
        native_seen(seen, "ses_child").is_some_and(|observation| {
            observation.execution.as_ref().map(|run| run.state)
                == Some(NativeExecutionState::Stopped)
        })
    })
    .await;
    session.close().await;
}

#[tokio::test]
async fn a_stop_between_turns_with_nothing_running_sends_nothing() {
    let direct = Direct::new();
    let request = direct.request("01-plain-turn", model(), Start::Fresh);
    let mut opened = open(request).await.expect("open");
    let mut seen = Vec::new();
    let session = opened.session;
    assert_eq!(
        session.submit(prompt("contract turn")).await,
        Admission::Accepted
    );
    until(&mut opened.signals, &mut seen, |seen| {
        seen.iter().any(is_settled)
    })
    .await;
    let before = requests(&direct.log()).len();
    assert_eq!(session.interrupt().await, Ok(()));
    assert_eq!(requests(&direct.log()).len(), before);
    session.close().await;
}
