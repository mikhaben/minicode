use super::*;

#[tokio::test]
async fn a_get_state_timeout_keeps_its_cause_on_fresh_and_resumed_sessions() {
    const HELD: &str = "pi.start.get_state";
    let mut observed = Vec::new();
    for (resume, required) in [
        (None, false),
        (Some("pi-old"), false),
        (Some("pi-old"), true),
    ] {
        let lab = Lab::new();
        let dir = lab.scenarios(
            "silent-start",
            &[
                vec![
                    json!({"expect_stdin": {"type": "get_state"}}).to_string(),
                    json!({"pause": HELD}).to_string(),
                ],
                state_lines("pi-fresh", MODEL, "medium").to_vec(),
            ],
        );
        let mut request = lab.request("turn", &dir, config());
        request.resume = resume.map(|id| ResumeRef(id.into()));
        request.resume_required = required;
        request
            .env
            .0
            .insert("MINICODE_TEST_PAUSE".into(), HELD.into());
        let opening = tokio::spawn(async move { harness().open(request).await });
        let reached = lab.path(&format!("pause/{HELD}.reached"));
        tokio::task::spawn_blocking(move || crate::support::daemon::wait_for_file(&reached))
            .await
            .unwrap();
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(45)).await;
        tokio::time::resume();
        let result = tokio::time::timeout(TIMEOUT, opening)
            .await
            .unwrap()
            .unwrap();
        let error = match result {
            Ok(opened) => {
                opened.session.close().await;
                None
            }
            Err(error) => Some(error),
        };
        observed.push((error, lab.starts("turn").len()));
    }
    let timeout = HarnessError::StartTimedOut {
        message: "Pi did not answer get_state within pi_init_timeout=45 s".into(),
    };
    assert_eq!(observed, vec![(Some(timeout), 1); 3]);
}

#[tokio::test]
async fn a_stored_session_resumes_with_its_id() {
    let lab = Lab::new();
    let mut request = lab.request("turn", &scenario_path("resume"), config());
    request.resume = Some(ResumeRef("pi-old".into()));
    let mut run = Run::open(harness().as_ref(), request).await;
    assert_eq!(run.continuity, Continuity::Resumed);
    let signals = run.until("bound", |signals| !signals.is_empty()).await;
    assert!(matches!(
        signals.first(),
        Some(HarnessSignal::Bound { resume, .. }) if resume.0 == "pi-old"
    ));
    let receipt = run.session.park().await;
    assert!(!receipt.empty, "a resumed conversation was written");
}

#[tokio::test]
async fn a_lost_resume_says_so_unless_the_conversation_was_empty() {
    for (empty, notice) in [(false, true), (true, false)] {
        let lab = Lab::new();
        let mut request = lab.request("turn", &scenario_path("resume-lost"), config());
        request.resume = Some(ResumeRef("pi-gone".into()));
        request.resume_empty = empty;
        let mut run = Run::open(harness().as_ref(), request).await;
        assert_eq!(
            run.continuity,
            Continuity::Fresh {
                reason: FreshReason::ResumeFailed
            }
        );
        assert_eq!(run.submit(input("go", config())).await, Admission::Accepted);
        let signals = run.settled(1).await;
        assert!(matches!(
            signals.first(),
            Some(HarnessSignal::Bound { resume, .. }) if resume.0 == "pi-s1"
        ));
        let errors: Vec<&HarnessEvent> = events(&signals)
            .into_iter()
            .filter(|event| matches!(event, HarnessEvent::Error { .. }))
            .collect();
        assert_eq!(
            errors.len(),
            usize::from(notice),
            "empty {empty}: {errors:?}"
        );
        if let Some(HarnessEvent::Error {
            message, continues, ..
        }) = errors.first()
        {
            assert!(continues);
            assert!(
                message.starts_with("Pi could not resume session pi-gone (Pi exited (code 1)"),
                "{message}"
            );
            assert!(message.ends_with("so a new session started."), "{message}");
        }
        let starts = lab.starts("turn");
        assert_eq!(starts.len(), 2);
        assert!(!starts[1].0.contains(&"--session".to_owned()), "{starts:?}");
        run.close().await;
    }
}

#[tokio::test]
async fn pi_naming_another_session_is_a_lost_resume() {
    let lab = Lab::new();
    let mut lines = vec![expect_args(&["--session", "pi-gone"])];
    lines.extend(state_lines("pi-new", MODEL, "medium"));
    let scenario = lab.scenario("renamed", &lines);
    let mut request = lab.request("turn", &scenario, config());
    request.resume = Some(ResumeRef("pi-gone".into()));
    let mut run = Run::open(harness().as_ref(), request).await;
    assert_eq!(
        run.continuity,
        Continuity::Fresh {
            reason: FreshReason::OtherConversation
        }
    );
    let signals = run.until("the notice", |signals| signals.len() >= 2).await;
    assert!(matches!(
        &signals[0],
        HarnessSignal::Bound { resume, .. } if resume.0 == "pi-new"
    ));
    assert!(matches!(
        &signals[1],
        HarnessSignal::Event(HarnessEvent::Error { message, continues: true, .. })
            if message == "Pi could not resume session pi-gone (it started pi-new), so a new session started."
    ));
    let receipt = run.session.park().await;
    assert!(receipt.empty);
}

#[tokio::test]
async fn a_required_resume_that_fails_starts_nothing_new() {
    let lab = Lab::new();
    let mut request = lab.request("turn", &scenario_path("resume-lost"), config());
    request.resume = Some(ResumeRef("pi-gone".into()));
    request.resume_required = true;
    request.resume_empty = true;
    let error = harness().open(request).await.err().expect("the open fails");
    assert!(
        matches!(&error, HarnessError::ConversationLost { message }
            if message.starts_with("Pi could not resume session pi-gone")),
        "{error}"
    );
    assert_eq!(lab.starts("turn").len(), 1);
    let left = std::fs::read_dir(lab.state_dir()).expect("state").count();
    assert_eq!(left, 0, "the failed spawn's extension stayed");
}

#[tokio::test]
async fn a_relaunch_inside_submit_never_starts_fresh() {
    let lab = Lab::new();
    let mut first = state_lines("pi-s1", MODEL, "medium").to_vec();
    first.extend(turn_lines("first"));
    let mut relaunched = vec![expect_args(&["--session", "pi-s1"])];
    relaunched.extend(state_lines("pi-other", MODEL, "medium"));
    let dir = lab.scenarios("relaunch-lost", &[first, relaunched]);
    let mut run = open(&lab, "turn", &dir, config()).await;
    assert_eq!(
        run.submit(input("first", config())).await,
        Admission::Accepted
    );
    run.settled(1).await;
    let admission = run.submit(input("second", full_access())).await;
    assert!(
        matches!(
            &admission,
            Admission::Rejected { cause: Some(HarnessError::ConversationLost { message }), .. }
                if message.starts_with("Pi could not resume session pi-s1")
        ),
        "{admission:?}"
    );
    assert_eq!(lab.starts("turn").len(), 2);
    let prompts: Vec<Value> = lab
        .stdin("turn")
        .into_iter()
        .filter(|line| line["type"] == "prompt")
        .collect();
    assert_eq!(prompts.len(), 1, "{prompts:?}");
    assert!(
        !run.signals()
            .iter()
            .any(|signal| matches!(signal, HarnessSignal::Exited { .. })),
        "{:?}",
        run.signals()
    );
    run.close().await;
}

#[tokio::test]
async fn the_fallback_spawn_gets_its_own_extension() {
    let lab = Lab::new();
    let mut request = lab.request("turn", &scenario_path("resume-lost"), config());
    request.resume = Some(ResumeRef("pi-gone".into()));
    let run = Run::open(harness().as_ref(), request).await;
    let starts = lab.starts("turn");
    let extension = |args: &[String]| {
        let at = args
            .iter()
            .position(|arg| arg == "--extension")
            .expect("--extension");
        args[at + 1].clone()
    };
    assert_ne!(extension(&starts[0].0), extension(&starts[1].0));
    assert!(!Path::new(&extension(&starts[0].0)).exists());
    assert!(Path::new(&extension(&starts[1].0)).exists());
    run.close().await;
}

#[tokio::test]
async fn a_park_says_whether_pi_wrote_the_conversation() {
    let lab = Lab::new();
    let run = open(&lab, "open", &scenario_path("open"), config()).await;
    assert!(run.session.park().await.empty);

    let mut run = open(&lab, "turn", &scenario_path("turn"), config()).await;
    assert_eq!(
        run.submit(input("hello", config())).await,
        Admission::Accepted
    );
    run.settled(1).await;
    assert!(!run.session.park().await.empty);
}

#[tokio::test]
async fn a_rewind_to_the_first_message_leaves_nothing_written() {
    let lab = Lab::new();
    let unwritten = lab.path("sessions/forked.jsonl");
    let written = lab.path("sessions/kept.jsonl");
    std::fs::create_dir_all(lab.path("sessions")).expect("sessions folder");
    std::fs::write(&written, "{}\n").expect("session file");
    for (file, empty) in [(&unwritten, true), (&written, false)] {
        let mut lines = state_lines("pi-s1", MODEL, "medium").to_vec();
        lines.extend(turn_lines("hello"));
        lines.extend([
            r#"{"expect_stdin": {"type": "get_fork_messages"}}"#.to_owned(),
            r#"{"respond": {"type": "response", "id": "$id", "command": "get_fork_messages", "success": true, "data": {"messages": [{"entryId": "u1", "text": "hello"}]}}}"#.to_owned(),
            r#"{"expect_stdin": {"type": "fork", "entryId": "u1"}}"#.to_owned(),
            r#"{"respond": {"type": "response", "id": "$id", "command": "fork", "success": true, "data": {"text": "hello", "cancelled": false}}}"#.to_owned(),
            r#"{"expect_stdin": {"type": "get_state"}}"#.to_owned(),
            json!({"respond": {"type": "response", "id": "$id", "command": "get_state",
                "success": true, "data": {"sessionId": "pi-forked", "sessionFile": file}}})
            .to_string(),
        ]);
        let scenario = lab.scenario("fork-first", &lines);
        let mut run = open(&lab, "turn", &scenario, config()).await;
        assert_eq!(
            run.submit(input("hello", config())).await,
            Admission::Accepted
        );
        run.settled(1).await;
        assert_eq!(
            run.session
                .control(SessionControl::Rewind {
                    provider_turn_id: None,
                })
                .await,
            Ok(ControlOutcome::Rewound {
                resume: Some(ResumeRef("pi-forked".into()))
            })
        );
        assert_eq!(run.session.park().await.empty, empty, "{}", file.display());
    }
}

#[tokio::test]
async fn a_rewind_fails_before_the_fork_and_rebinds_after_it() {
    let lab = Lab::new();
    let run = open(&lab, "turn", &scenario_path("rewind-refused"), config()).await;
    let rewind = || SessionControl::Rewind {
        provider_turn_id: None,
    };
    assert!(matches!(
        run.session.control(rewind()).await,
        Err(HarnessError::Protocol { message }) if message == "No session to fork"
    ));
    assert_eq!(
        run.session.control(rewind()).await,
        Ok(ControlOutcome::Rewound {
            resume: Some(ResumeRef("pi-forked".into()))
        })
    );
    run.close().await;
}

#[tokio::test]
async fn a_fork_whose_session_never_comes_is_uncertain() {
    let lab = Lab::new();
    let run = open(&lab, "turn", &scenario_path("rewind-uncertain"), config()).await;
    let outcome = run
        .session
        .control(SessionControl::Rewind {
            provider_turn_id: None,
        })
        .await;
    assert!(
        matches!(outcome, Ok(ControlOutcome::RewindUncertain { .. })),
        "{outcome:?}"
    );
    run.close().await;
}
