use std::path::PathBuf;

use minicode_harness::api::{PermissionDecision, TurnConfig, UserQuestionReply};
use minicode_kernel::{EnvMap, GuardConfig, SessionId};

use super::*;

fn request() -> OpenRequest {
    OpenRequest {
        cwd: PathBuf::from("/nonexistent"),
        binary: PathBuf::from("scripted"),
        env: EnvMap::default(),
        config: TurnConfig::default(),
        instructions: None,
        objectives_delivered: None,
        account: None,
        grant: None,
        resume: None,
        fork_from: None,
        resume_empty: false,
        new_session_id: Some("native-1".into()),
        resume_required: false,
        restore: None,
        media: None,
        edits: None,
        user_hooks: true,
        disable_builtin_subagents: false,
        session_id: SessionId("session-1".into()),
        terminate: CancellationToken::new(),
        guard: GuardConfig {
            guard_exe: PathBuf::from("/nonexistent/guard"),
            admission: None,
        },
        state_dir: PathBuf::from("/nonexistent/state"),
        reconnect_delay: None,
    }
}

fn prompt(text: &str) -> TurnInput {
    TurnInput {
        run_id: "run-1".into(),
        text: text.into(),
        attachments: Vec::new(),
        config: TurnConfig::default(),
        instructions: None,
        objectives: None,
    }
}

fn event(event: HarnessEvent) -> HarnessSignal {
    HarnessSignal::Event(event)
}

fn status(text: &str) -> HarnessSignal {
    event(HarnessEvent::Status { text: text.into() })
}

const DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

async fn next(signals: &mut mpsc::Receiver<HarnessSignal>) -> Option<HarnessSignal> {
    tokio::time::timeout(DEADLINE, signals.recv())
        .await
        .expect("a signal within the deadline")
}

#[tokio::test]
async fn gated_submit_lets_the_script_run_on() {
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Emit(status("working")),
    ]);
    let gate = harness.gate_submits();
    let mut opened = harness.open(request()).await.expect("opens");
    assert!(matches!(
        next(&mut opened.signals).await,
        Some(HarnessSignal::Bound { resume, .. }) if resume.0 == "native-1"
    ));
    let session = Arc::clone(&opened.session);
    let submit = tokio::spawn(async move { session.submit(prompt("hi")).await });
    assert_eq!(next(&mut opened.signals).await, Some(status("working")));
    assert!(
        !submit.is_finished(),
        "submit returned through a closed gate"
    );
    gate.release();
    let admission = tokio::time::timeout(DEADLINE, submit)
        .await
        .expect("submit returns after release")
        .expect("submit task");
    assert_eq!(admission, Admission::Accepted);
}

#[tokio::test]
async fn records_calls_and_settles_an_open_turn_on_terminate() {
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Submit(Admission::Unknown {
            reason: "no ack".into(),
        }),
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Respond,
        ScriptStep::Interrupt,
    ]);
    let req = request();
    let terminate = req.terminate.clone();
    let mut opened = harness.open(req).await.expect("opens");
    let session = opened.session;
    let first = session.submit(prompt("a")).await;
    assert!(matches!(first, Admission::Unknown { .. }));
    let second = session.submit(prompt("b")).await;
    assert_eq!(second, Admission::Accepted);
    let deny = InteractionReply::Approval(PermissionDecision::Deny { message: None });
    session
        .respond(RequestId("r1".into()), deny)
        .await
        .expect("respond");
    session.interrupt().await.expect("interrupt");
    terminate.cancel();

    let mut tail = Vec::new();
    while let Some(signal) = next(&mut opened.signals).await {
        tail.push(signal);
    }
    assert!(matches!(
        tail.as_slice(),
        [
            HarnessSignal::Bound { .. },
            HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Failed { .. }
            },
            HarnessSignal::Exited {
                code: None,
                signal: Some(SIGKILL)
            },
        ]
    ));
    let calls = harness.calls();
    assert!(matches!(
        calls.as_slice(),
        [
            Call::Open(_),
            Call::Submit { session: 0, .. },
            Call::Submit { session: 0, .. },
            Call::Respond {
                session: 0,
                reply: InteractionReply::Approval(PermissionDecision::Deny { .. }),
                ..
            },
            Call::Interrupt { session: 0 },
        ]
    ));
    assert!(
        session.interrupt().await.is_err(),
        "an exited session took a call"
    );
}

#[tokio::test]
async fn queued_scripts_go_to_successive_opens_then_the_default() {
    let says = |text: &str| vec![ScriptStep::Emit(status(text))];
    let harness = ScriptedHarness::new(says("default"))
        .then(says("first"))
        .then(says("second"));
    for expected in ["first", "second", "default", "default"] {
        let mut opened = harness.open(request()).await.expect("opens");
        assert!(matches!(
            next(&mut opened.signals).await,
            Some(HarnessSignal::Bound { .. })
        ));
        assert_eq!(next(&mut opened.signals).await, Some(status(expected)));
    }
}

#[tokio::test]
async fn leading_emits_go_out_before_open_returns() {
    let settled = HarnessSignal::TurnSettled {
        outcome: TurnOutcome::Completed,
    };
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Emit(settled.clone()),
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Emit(status("later")),
    ]);
    let mut opened = harness.open(request()).await.expect("opens");
    assert!(matches!(
        opened.signals.try_recv(),
        Ok(HarnessSignal::Bound { .. })
    ));
    assert_eq!(opened.signals.try_recv(), Ok(settled));
    assert!(
        opened.signals.try_recv().is_err(),
        "the rest waits for a submit"
    );
}

#[tokio::test]
async fn steers_controls_and_park_follow_the_script() {
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Steer(Admission::Accepted),
        ScriptStep::Control(Ok(ControlOutcome::Compaction(Admission::Accepted))),
        ScriptStep::Control(Ok(ControlOutcome::QuestionKeptOpen { notice: None })),
    ]);
    let mut opened = harness.open(request()).await.expect("opens");
    let steer = SteerInput {
        text: "more".into(),
        attachments: Vec::new(),
    };
    assert_eq!(
        opened.session.steer(steer.clone()).await,
        Ok(Admission::Accepted)
    );
    let compact = SessionControl::Compact {
        config: TurnConfig::default(),
        instructions: None,
        objectives: None,
    };
    assert_eq!(
        opened.session.control(compact).await,
        Ok(ControlOutcome::Compaction(Admission::Accepted))
    );
    let keep = SessionControl::KeepQuestionOpen {
        request_id: RequestId("q1".into()),
    };
    assert_eq!(
        opened.session.control(keep.clone()).await,
        Ok(ControlOutcome::QuestionKeptOpen { notice: None })
    );
    let past_the_script = opened.session.control(keep).await;
    assert!(
        matches!(past_the_script, Err(HarnessError::Protocol { .. })),
        "{past_the_script:?}"
    );
    let answer = InteractionReply::Answer(UserQuestionReply::Skipped);
    assert_eq!(
        opened.session.respond(RequestId("q1".into()), answer).await,
        Ok(())
    );
    let parked = opened.session.park().await;
    assert_eq!(parked.exit.code, Some(0));
    let mut signals = Vec::new();
    while let Some(signal) = next(&mut opened.signals).await {
        signals.push(signal);
    }
    assert!(
        matches!(
            signals.as_slice(),
            [
                HarnessSignal::Bound { .. },
                HarnessSignal::TurnSettled {
                    outcome: TurnOutcome::Failed { .. }
                },
                HarnessSignal::Exited { .. },
            ]
        ),
        "{signals:?}"
    );
    assert!(matches!(
        harness.calls().as_slice(),
        [
            Call::Open(_),
            Call::Steer { session: 0, input },
            Call::Control { session: 0, .. },
            Call::Control { session: 0, .. },
            Call::Control { session: 0, .. },
            Call::Respond { session: 0, .. },
            Call::Park { session: 0 },
        ] if *input == steer
    ));
}

#[tokio::test]
async fn park_reports_the_scripted_ref() {
    let plain = ScriptedHarness::new(Vec::new());
    let receipt = plain
        .open(request())
        .await
        .expect("opens")
        .session
        .park()
        .await;
    assert_eq!((receipt.resume, receipt.empty), (None, false));
    let pi = ScriptedHarness::new(Vec::new()).with_park_ref(ResumeRef("pi-1".into()), true);
    let receipt = pi
        .open(request())
        .await
        .expect("opens")
        .session
        .park()
        .await;
    assert_eq!(
        (receipt.resume, receipt.empty),
        (Some(ResumeRef("pi-1".into())), true)
    );
}
