use super::*;

fn assert_passwords(logs: &[Vec<FakeLogRecord>]) {
    let mut passwords = Vec::new();
    for (args, env) in logs.iter().flat_map(|log| starts(log)) {
        assert!(args.contains(&"serve".to_owned()), "{args:?}");
        let values: Vec<&String> = PASSWORDS.iter().filter_map(|name| env.get(*name)).collect();
        assert_eq!(values.len(), 2, "{env:?}");
        assert_eq!(values[0], values[1]);
        assert_eq!(values[0].len(), 64);
        passwords.push(values[0].clone());
    }
    let count = passwords.len();
    passwords.sort();
    passwords.dedup();
    assert_eq!(passwords.len(), count, "a password was reused");
    assert!(count >= 10, "only {count} servers started");
}

fn bound(signals: &[HarnessSignal]) -> &str {
    match signals.first() {
        Some(HarnessSignal::Bound { resume, .. }) => &resume.0,
        other => panic!("the first signal is {other:?}"),
    }
}

#[tokio::test]
async fn a_missing_attachment_path_refuses_the_prompt_before_sending_it() {
    use minicode_harness::api::{AttachmentKind, TurnAttachment};
    let direct = Direct::new();
    let opened = open(direct.request("01-plain-turn", model(), Start::Fresh))
        .await
        .expect("open");
    let mut input = prompt("contract turn");
    input.attachments.push(TurnAttachment {
        kind: AttachmentKind::Image,
        mime_type: "image/png".into(),
        name: "lost.png".into(),
        path: PathBuf::new(),
    });
    let result = opened.session.submit(input).await;
    opened.session.close().await;
    assert!(
        matches!(&result, Admission::Rejected { reason, .. } if reason.contains("lost.png")),
        "{result:?}"
    );
}

#[tokio::test]
async fn plain_turn_runs_the_contract() {
    let run = run(Setup::turn("01-plain-turn").whole_suite()).await;
    let signals = &run.recorded.signals;
    let metrics = HarnessEvent::TurnMetrics(minicode_protocol::sessions::TurnMetrics {
        input_tokens: Some(10),
        output_tokens: Some(6),
        cache_read_tokens: Some(6),
        cache_write_tokens: Some(3),
        cache_hit_percent: Some(6.0 / 19.0 * 100.0),
    });
    let context = HarnessEvent::Context {
        used: Some(25),
        window: None,
    };
    let reasoning = HarnessEvent::ReasoningDelta {
        text: "Checking.".into(),
    };
    assert_eq!(
        events(signals),
        [
            &reasoning,
            &delta("Hel"),
            &delta("lo"),
            &metrics,
            &context,
            &HarnessEvent::MessageCompleted,
            &HarnessEvent::ReasoningCompleted,
        ],
        "{signals:#?}"
    );
    assert_eq!(settled(signals), [&TurnOutcome::Completed]);
    assert_eq!(bound(signals), "ses_1");
    let guard = run.recorded.process.expect("a process identity");
    assert_eq!(guard.pgid, guard.pid);
    assert_scoped(&run.logs, &run.cwd);
    assert_passwords(&run.logs);
    let started = starts(&run.log);
    assert_eq!(started.len(), 1);
    assert!(
        started[0]
            .0
            .windows(2)
            .any(|w| w[0] == "serve" && w[1] == "--hostname=127.0.0.1"),
        "{:?}",
        started[0].0
    );
    let unacknowledged = requests(&run.logs[3])
        .iter()
        .filter(|request| request.body.to_string().contains("contract unacknowledged"))
        .count();
    assert_eq!(unacknowledged, 1, "an unanswered prompt went out again");
}

#[tokio::test]
async fn steer_joins_the_running_turn() {
    let run = run(Setup::slot("04-steer", Slot::Steer)).await;
    assert_eq!(settled(&run.recorded.signals), [&TurnOutcome::Completed]);
}

#[tokio::test]
async fn compaction_is_one_turn() {
    let run = run(Setup::slot("05-compact", Slot::Compact)).await;
    assert_eq!(settled(&run.recorded.signals), [&TurnOutcome::Completed]);
}

#[tokio::test]
async fn idle_compaction_uses_the_native_session() {
    let direct = Direct::new();
    let opened = open(direct.request("05-compact", model(), Start::Fresh))
        .await
        .unwrap();
    let mut seen = collect(opened.signals);
    assert_eq!(
        opened
            .session
            .control(SessionControl::IdleCompact {
                config: model(),
                instructions: None,
                objectives: None,
            })
            .await
            .unwrap(),
        ControlOutcome::Compaction(Admission::Accepted)
    );
    let signals = wait_for(&mut seen, is_settled).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    opened.session.close().await;
}

#[tokio::test]
async fn rewind_reverts_the_newest_user_message() {
    run(Setup::slot("07-rewind", Slot::Rewind)).await;
}

#[tokio::test]
async fn subagents_show_as_steps_of_their_tool() {
    let run = run(Setup::turn("14-subagent")).await;
    let shown = events(&run.recorded.signals);
    let call = "ses_1:call_agent";
    let mut steps: Vec<(String, AgentStepKind, String, Option<String>)> = Vec::new();
    for event in &shown {
        if let HarnessEvent::AgentStep {
            call_id,
            step_id,
            kind,
            text,
            status,
            ..
        } = event
        {
            assert_eq!(call_id, call);
            let step = (step_id.clone(), *kind, text.clone(), status.clone());
            match steps.iter_mut().find(|known| known.0 == *step_id) {
                Some(known) => *known = step,
                None => steps.push(step),
            }
        }
    }
    let steps: Vec<(AgentStepKind, &str, Option<&str>)> = steps
        .iter()
        .map(|(_, kind, text, status)| (*kind, text.as_str(), status.as_deref()))
        .collect();
    assert_eq!(steps, [(AgentStepKind::Message, "Found it", None)]);
    assert!(
        !shown
            .iter()
            .any(|event| matches!(event, HarnessEvent::MessageDelta { .. })),
        "{shown:#?}"
    );
    let outcome = TurnOutcome::Failed {
        message: "Provider failed".into(),
        auth_required: false,
        unavailable: None,
    };
    assert_eq!(settled(&run.recorded.signals), [&outcome]);
}

#[tokio::test]
async fn a_stop_aborts_the_session() {
    let run = run(Setup::turn("15-interrupt").action(Action::InterruptOnFirstText)).await;
    let signals = &run.recorded.signals;
    assert_eq!(settled(signals), [&TurnOutcome::Cancelled]);
    assert_eq!(run.recorded.calls, ["interrupt: Ok(())"]);
    assert!(
        requests(&run.log)
            .iter()
            .any(|request| request.path == ABORT_PATH),
        "{:?}",
        run.log
    );
    let at = signals
        .iter()
        .position(|signal| matches!(signal, HarnessSignal::TurnSettled { .. }))
        .expect("settled");
    assert!(
        matches!(signals[at + 1], HarnessSignal::Exited { .. }),
        "the server outlived its interrupt: {signals:#?}"
    );
}

#[tokio::test]
async fn a_stop_refuses_a_waiting_permission_without_a_steer() {
    let run =
        run(Setup::turn("41-stop-pending-permission").action(Action::InterruptOnApproval)).await;
    let signals = &run.recorded.signals;
    assert_eq!(settled(signals), [&TurnOutcome::Cancelled]);
    let paths: Vec<&str> = requests(&run.log)
        .iter()
        .map(|request| request.path.as_str())
        .collect();
    assert!(
        !paths.iter().any(|path| path.ends_with("/synthetic")),
        "{paths:?}"
    );
    assert!(
        paths
            .iter()
            .any(|path| path.ends_with("/permission/per_deny/reply")),
        "{paths:?}"
    );
    assert!(signals.iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::ApprovalResolved {
            decision: ApprovalDecision::Cancelled,
            ..
        })
    )));
}

#[tokio::test]
async fn resume_adopts_the_session_in_its_folder() {
    let setup = Setup::turn("16-resume-adopt").start(Start::Resume("ses_old"));
    let run = run(setup).await;
    let signals = &run.recorded.signals;
    assert_eq!(bound(signals), "ses_old");
    assert!(
        !events(signals)
            .iter()
            .any(|event| matches!(event, HarnessEvent::Error { .. })),
        "{signals:#?}"
    );
}

#[tokio::test]
async fn resume_moves_a_session_into_this_folder() {
    let setup = Setup::turn("17-resume-move").start(Start::Resume("ses_old"));
    let run = run(setup).await;
    assert_eq!(bound(&run.recorded.signals), "ses_fork");
    assert_eq!(run.recorded.continuity, Some(Continuity::Resumed));
}

#[tokio::test]
async fn a_lost_session_starts_over_with_a_notice() {
    let setup = Setup::turn("18-resume-gone").start(Start::Resume("ses_old"));
    let run = run(setup).await;
    let signals = &run.recorded.signals;
    assert_eq!(bound(signals), "ses_1");
    assert_eq!(
        run.recorded.continuity,
        Some(Continuity::Fresh {
            reason: FreshReason::ConversationMissing
        })
    );
    assert_eq!(
        signals[1],
        HarnessSignal::Event(HarnessEvent::Error {
            message: "OpenCode could not resume session ses_old (Session not found), so a new conversation started.".into(),
            continues: true,
            auth_required: false,
            unavailable: None,
        })
    );
}

#[tokio::test]
async fn v2_a_failed_commit_is_an_uncertain_rewind() {
    let direct = Direct::new();
    let opened = open(direct.request("23-rewind-uncertain", model(), Start::Fresh))
        .await
        .expect("open");
    let mut seen = collect(opened.signals);
    let session = opened.session;
    assert_eq!(
        session.submit(prompt("contract turn")).await,
        Admission::Accepted
    );
    wait_for(&mut seen, is_settled).await;
    let outcome = session
        .control(SessionControl::Rewind {
            provider_turn_id: None,
        })
        .await;
    assert!(
        matches!(&outcome, Ok(ControlOutcome::RewindUncertain { reason }) if reason.contains("Commit failed")),
        "{outcome:?}"
    );
    session.close().await;
}

#[tokio::test]
async fn opencode_bounds_its_own_retries() {
    let direct = Direct::new();
    let opened = open(direct.request("26-retry-exhausted", model(), Start::Fresh))
        .await
        .expect("open");
    let mut seen = collect(opened.signals);
    let session = opened.session;
    assert_eq!(
        session.submit(prompt("contract turn")).await,
        Admission::Accepted
    );
    let signals = wait_for(&mut seen, is_settled).await;
    assert_eq!(failure(&signals), "Rate limited");
    let retries: Vec<&str> = events(&signals)
        .into_iter()
        .filter_map(|event| match event {
            HarnessEvent::RetryUpdated { text: Some(text) } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(retries.len(), 10);
    assert_eq!(retries.last(), Some(&"Rate limited (attempt 11)"));
    assert!(
        !events(&signals)
            .iter()
            .any(|event| matches!(event, HarnessEvent::Status { .. })),
        "{signals:#?}"
    );
    assert!(
        !requests(&direct.log())
            .iter()
            .any(|request| request.path == ABORT_PATH),
        "Minicode aborted a run OpenCode bounds itself"
    );
    session.close().await;
}

#[tokio::test]
async fn a_refused_provider_credential_asks_for_sign_in() {
    let direct = Direct::new();
    let opened = open(direct.request("39-provider-auth", model(), Start::Fresh))
        .await
        .expect("open");
    let mut seen = collect(opened.signals);
    let session = opened.session;
    assert_eq!(
        session.submit(prompt("contract turn")).await,
        Admission::Accepted
    );
    let signals = wait_for(&mut seen, is_settled).await;
    assert_eq!(
        settled(&signals),
        [&TurnOutcome::Failed {
            message: "Missing auth credential: Google Application Default Credentials".into(),
            auth_required: true,
            unavailable: None,
        }]
    );
    session.close().await;
}

#[tokio::test]
async fn a_stop_withdraws_a_steer_opencode_still_holds() {
    let direct = Direct::new();
    let opened = open(direct.request("37-steer-stop", model(), Start::Fresh))
        .await
        .expect("open");
    let mut seen = collect(opened.signals);
    let session = opened.session;
    assert_eq!(
        session.submit(prompt("contract turn")).await,
        Admission::Accepted
    );
    wait_for(&mut seen, |signal| {
        *signal == HarnessSignal::Event(delta("Working"))
    })
    .await;
    assert!(matches!(
        session
            .safe_input(
                "unqualified".into(),
                SteerInput {
                    text: "must use the explicit fallback".into(),
                    attachments: vec![]
                }
            )
            .await,
        InputWrite::Refused { .. }
    ));
    let steer = SteerInput {
        text: "steer more".into(),
        attachments: Vec::new(),
    };
    assert_eq!(session.steer(steer).await, Ok(Admission::Accepted));
    assert_eq!(session.interrupt().await, Ok(()));
    let signals = wait_for(&mut seen, is_settled).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Cancelled]);
    let log = direct.log();
    let paths: Vec<(&str, &str)> = requests(&log)
        .iter()
        .map(|request| (request.method.as_str(), request.path.as_str()))
        .collect();
    let steer = requests(&log)
        .iter()
        .find_map(|request| request.body.get("delivery").and(request.body.get("id")))
        .and_then(Value::as_str)
        .expect("the steer's id")
        .to_owned();
    let withdrawn = format!("/api/session/ses_1/inbox/{steer}");
    let at = |wanted: (&str, &str)| paths.iter().position(|path| *path == wanted);
    let withdrawal = at(("DELETE", withdrawn.as_str())).expect("the steer was withdrawn");
    let interrupt = at(("POST", ABORT_PATH)).expect("the turn was interrupted");
    assert!(withdrawal < interrupt, "{paths:?}");
    session.close().await;
}

#[tokio::test]
async fn the_context_window_is_the_answering_models_limit() {
    let direct = Direct::new();
    let harness = minicode_integrations::opencode::harness();
    let listing = std::fs::read_to_string(direct.lab.scenario("24-catalog"))
        .unwrap()
        .replace(
            r#"{"providerID": "openai", "id": "disabled", "enabled": false}"#,
            r#"{"providerID": "anthropic", "id": "claude-sonnet-5", "name": "Claude Sonnet 5", "enabled": true, "limit": {"context": 200000}}"#,
        );
    let catalog = direct.lab.path("catalog.jsonl");
    std::fs::write(&catalog, listing).unwrap();
    let ctx = CatalogContext {
        binary: fake_harness(),
        env: direct.lab.env(&catalog, &direct.lab.path("catalog.log")),
        cwd: direct.lab.cwd(),
        guard: guard(),
        state_dir: direct.lab.path("state"),
    };
    assert_eq!(harness.catalog(ctx).await.expect("catalog").len(), 2);

    let base = std::fs::read_to_string(direct.lab.scenario("01-plain-turn")).unwrap();
    let mut lines: Vec<String> = base.lines().map(String::from).collect();
    let ended = lines
        .iter()
        .position(|line| line.contains("session.step.ended"))
        .unwrap();
    let step = |kind: &str, message: &str, data: Value| {
        let mut data = data;
        data["sessionID"] = json!("ses_1");
        data["assistantMessageID"] = json!(message);
        json!({"sse_emit":{"id":"evt","type":kind,"data":data}}).to_string()
    };
    lines.insert(
        ended + 1,
        step(
            "session.step.ended",
            "msg_2",
            json!({"tokens": {"input": 50, "output": 0, "reasoning": 0, "cache": {"read": 0, "write": 0}}}),
        ),
    );
    lines.insert(
        ended + 1,
        step(
            "session.step.started",
            "msg_2",
            json!({"model": {"providerID": "anthropic", "id": "claude-sonnet-5"}}),
        ),
    );
    lines.insert(
        ended,
        step(
            "session.step.started",
            "msg_1",
            json!({"model": {"providerID": "openai", "id": "gpt-5"}}),
        ),
    );
    let path = direct.lab.path("switch.jsonl");
    std::fs::write(&path, lines.join("\n")).unwrap();
    let opened = tokio::time::timeout(
        TIMEOUT,
        harness.open(direct.lab.request("direct", &path, model(), Start::Fresh)),
    )
    .await
    .expect("open in time")
    .unwrap();
    let mut seen = collect(opened.signals);
    assert_eq!(
        opened.session.submit(prompt("contract turn")).await,
        Admission::Accepted
    );
    let signals = wait_for(&mut seen, is_settled).await;
    let contexts: Vec<_> = signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::Context { used, window }) => Some((*used, *window)),
            _ => None,
        })
        .collect();
    assert_eq!(
        contexts,
        [(Some(25), Some(128_000)), (Some(50), Some(200_000))]
    );
}
