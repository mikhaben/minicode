use super::*;

#[tokio::test]
async fn a_text_run_is_isolated() {
    let run = run(Setup::turn("01-plain-turn-objectives-hook", Action::Watch).whole_suite()).await;
    assert_eq!(
        run.recorded.text_outcome,
        Some(Ok("fix-login-redirect".to_owned()))
    );
    assert!(
        run.recorded
            .text_signals
            .contains(&TextRunSignal::Event(HarnessEvent::MessageDelta {
                text: "fix-login-redirect".into()
            })),
        "{:?}",
        run.recorded.text_signals
    );
    let [FakeLogRecord::Started { args, env, .. }] = &run
        .text_log
        .iter()
        .filter(|record| matches!(record, FakeLogRecord::Started { .. }))
        .collect::<Vec<_>>()[..]
    else {
        panic!("expected one start in {:?}", run.text_log);
    };
    for absent in [
        "--permission-prompt-tool",
        "--allow-dangerously-skip-permissions",
        "--resume",
    ] {
        assert!(!args.iter().any(|a| a == absent), "{absent} in {args:?}");
    }
    assert!(
        !args.iter().any(|a| a.starts_with("--setting-sources")),
        "{args:?}"
    );
    let id = args
        .iter()
        .position(|a| a == "--session-id")
        .and_then(|at| args.get(at + 1))
        .expect("a session id");
    assert!(uuid::Uuid::parse_str(id).is_ok(), "{args:?}");
    let logged: BTreeMap<String, String> = ISOLATED_VARS
        .iter()
        .chain([&STATE_EVENTS])
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    assert_eq!(env, &logged);
    let asked = stdin(&run.text_log)
        .into_iter()
        .filter(|line| line["request"]["subtype"] == "get_context_usage")
        .count();
    assert_eq!(asked, 0, "{:?}", run.text_log);
}

fn held_text_run(lab: &Lab) -> PathBuf {
    let mut lines = turn_opening();
    lines.push(r#"{"spawn_grandchild": {"setsid": true}}"#.to_owned());
    lines.push(format!(
        r#"{{"emit": {{"type": "stream_event", "session_id": "{SESSION_ID}", "event": {{"type": "content_block_delta", "index": 0, "delta": {{"type": "text_delta", "text": "partial"}}}}}}}}"#
    ));
    lab.scenario("held-text", &lines)
}

#[tokio::test]
async fn a_cancelled_text_run_returns_once_its_cli_is_gone() {
    let lab = Lab::new();
    let request = lab.text_run(&held_text_run(&lab)).request;
    let end = HeldEnd::Cancelled(request.cancel.clone());
    let claude = minicode_integrations::claude::harness();
    let runner = claude.text_runner().expect("Claude runs text");
    let (outcome, streamed) = end_at_partial(end, |signals| runner.run(request, signals)).await;
    assert_eq!(outcome, Err(HarnessError::Cancelled), "{streamed:?}");
    cli_and_grandchild_gone(&lab.path("text.log"), TIMEOUT).await;
}

#[tokio::test]
async fn a_text_run_past_its_time_returns_once_its_cli_is_gone() {
    let lab = Lab::new();
    let request = lab.text_run(&held_text_run(&lab)).request;
    let end = HeldEnd::PastDeadline(request.timeout);
    let claude = minicode_integrations::claude::harness();
    let runner = claude.text_runner().expect("Claude runs text");
    let (outcome, streamed) = end_at_partial(end, |signals| runner.run(request, signals)).await;
    assert_eq!(
        outcome,
        Err(HarnessError::TimedOut {
            what: "Claude Code's text run",
            after: TIMEOUT
        }),
        "{streamed:?}"
    );
    cli_and_grandchild_gone(&lab.path("text.log"), TIMEOUT).await;
}

#[tokio::test]
async fn a_text_run_runs_as_its_account_place() {
    let lab = Lab::new();
    let mut request = lab.text_run(&scenario_path("27-isolated-text")).request;
    request.account = Some(work_place(&lab));
    request.env.0.insert(
        LOGGED_ENV_ENV.into(),
        "CLAUDE_CONFIG_DIR,CLAUDE_SECURESTORAGE_CONFIG_DIR".into(),
    );
    let runner = minicode_integrations::claude::harness();
    let (signals, mut received) = mpsc::channel(SIGNAL_CHANNEL_CAPACITY);
    let drain = tokio::spawn(async move { while received.recv().await.is_some() {} });
    let text = tokio::time::timeout(
        TIMEOUT,
        runner
            .text_runner()
            .expect("a runner")
            .run(request, signals),
    )
    .await
    .expect("the run in time");
    drain.await.expect("drained");
    assert!(text.is_ok(), "{text:?}");
    let log = scenario::read_log(&lab.path("text.log")).expect("log");
    let folder = lab.path(".claude-work").display().to_string();
    let Some(FakeLogRecord::Started { env, .. }) = log.first() else {
        panic!("{log:?}");
    };
    assert_eq!(env.get("CLAUDE_CONFIG_DIR"), Some(&folder));
    assert_eq!(env.get("CLAUDE_SECURESTORAGE_CONFIG_DIR"), Some(&folder));
}
