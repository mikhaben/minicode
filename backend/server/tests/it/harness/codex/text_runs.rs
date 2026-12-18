use super::*;

#[tokio::test]
async fn a_text_run_is_a_supervised_one_turn_process() {
    let run = run(Setup::turn("01-plain-turn", Action::Watch).whole_suite()).await;
    assert_eq!(
        run.recorded.text_outcome,
        Some(Ok("Short answer.".to_owned()))
    );
    let signals = &run.recorded.text_signals;
    assert_eq!(
        signals.first(),
        Some(&TextRunSignal::Thread("thr_text".into()))
    );
    assert!(
        !signals.iter().any(|s| matches!(
            s,
            TextRunSignal::Event(
                HarnessEvent::ApprovalRequested { .. } | HarnessEvent::QuestionAsked { .. }
            )
        )),
        "{signals:?}"
    );
    assert_eq!(
        answer(&run.text_log, json!(91)).expect("answered")["result"],
        json!({"decision": "decline"})
    );
    assert_eq!(
        answer(&run.text_log, json!(92)).expect("answered")["result"],
        json!({"answers": {}})
    );
    let [
        FakeLogRecord::Started {
            args,
            env,
            text_run: true,
            ..
        },
    ] = &run
        .text_log
        .iter()
        .filter(|record| matches!(record, FakeLogRecord::Started { .. }))
        .collect::<Vec<_>>()[..]
    else {
        panic!("expected one text-run start in {:?}", run.text_log);
    };
    assert_eq!(args, &["app-server"]);
    assert_eq!(env.get(TEXT_RUN_ENV).map(String::as_str), Some("1"));
}

fn held_text_run(lab: &Lab) -> PathBuf {
    let mut lines = handshake();
    lines.pop();
    lines.extend([
        r#"{"respond": {"id": "$id", "result": {"thread": {"id": "thr_1", "ephemeral": true}}}}"#
            .to_owned(),
        r#"{"expect_stdin": {"method": "turn/start"}}"#.to_owned(),
        r#"{"respond": {"id": "$id", "result": {"turn": {"id": "turn_1"}}}}"#.to_owned(),
        r#"{"spawn_grandchild": {"setsid": true}}"#.to_owned(),
        r#"{"emit": {"method": "item/agentMessage/delta", "params": {"threadId": "thr_1", "itemId": "m", "delta": "partial"}}}"#.to_owned(),
    ]);
    lab.scenario("held-text", &lines)
}

#[tokio::test]
async fn a_cancelled_text_run_returns_once_codex_is_gone() {
    let lab = Lab::new();
    let request = lab.text_run(&held_text_run(&lab)).request;
    let end = HeldEnd::Cancelled(request.cancel.clone());
    let codex = codex::harness();
    let runner = codex.text_runner().expect("Codex runs text");
    let (outcome, streamed) = end_at_partial(end, |signals| runner.run(request, signals)).await;
    assert_eq!(outcome, Err(HarnessError::Cancelled), "{streamed:?}");
    cli_and_grandchild_gone(&lab.path("text.log"), TIMEOUT).await;
}

#[tokio::test]
async fn a_text_run_past_its_time_returns_once_codex_is_gone() {
    let lab = Lab::new();
    let request = lab.text_run(&held_text_run(&lab)).request;
    let end = HeldEnd::PastDeadline(request.timeout);
    let codex = codex::harness();
    let runner = codex.text_runner().expect("Codex runs text");
    let (outcome, streamed) = end_at_partial(end, |signals| runner.run(request, signals)).await;
    assert_eq!(
        outcome,
        Err(HarnessError::TimedOut {
            what: "Codex's text run",
            after: TIMEOUT
        }),
        "{streamed:?}"
    );
    cli_and_grandchild_gone(&lab.path("text.log"), TIMEOUT).await;
}

#[tokio::test]
async fn a_text_run_resumes_its_thread_or_starts_fresh() {
    let lab = Lab::new();
    let mut request = lab.text_run(&scenario_path("07-resume-not-found")).request;
    request.thread = Some(OLD_THREAD.into());
    request.ephemeral = false;
    let codex = codex::harness();
    let runner = codex.text_runner().expect("Codex runs text");
    let (outcome, signals) = text_outcome(|signals| runner.run(request, signals)).await;
    assert_eq!(outcome, Ok("Fresh start.".into()));
    assert_eq!(signals.first(), Some(&TextRunSignal::Thread(THREAD.into())));
    assert!(
        !signals
            .iter()
            .any(|s| matches!(s, TextRunSignal::Event(HarnessEvent::Error { .. }))),
        "{signals:?}"
    );
    let log = scenario::read_log(&lab.path("text.log")).expect("text run log");
    assert_eq!(sent(&log, "thread/resume")[0]["threadId"], OLD_THREAD);
    assert_eq!(sent(&log, "thread/start")[0].get("ephemeral"), None);
}

#[tokio::test]
async fn a_text_run_refuses_a_thread_codex_keeps() {
    let lab = Lab::new();
    let mut lines = handshake();
    lines.pop();
    lines.pop();
    lines.extend([
        r#"{"expect_stdin": {"method": "thread/start", "params": {"ephemeral": true}}}"#.to_owned(),
        r#"{"respond": {"id": "$id", "result": {"thread": {"id": "thr_text"}}}}"#.to_owned(),
    ]);
    let request = lab.text_run(&lab.scenario("kept-thread", &lines)).request;
    assert!(request.ephemeral);
    let codex = codex::harness();
    let runner = codex.text_runner().expect("Codex runs text");
    let (outcome, _) = text_outcome(|signals| runner.run(request, signals)).await;
    assert!(
        matches!(outcome, Err(HarnessError::Protocol { .. })),
        "{outcome:?}"
    );
    let log = scenario::read_log(&lab.path("text.log")).expect("text run log");
    assert!(sent(&log, "turn/start").is_empty(), "{log:?}");
    all_gone(&lab.path("text.log"), TIMEOUT).await;
}

#[tokio::test]
async fn the_account_place_reaches_text_runs_and_the_native_place_resumes_as_is() {
    let lab = Lab::new();
    let logged_env = format!("{TEXT_RUN_ENV},CODEX_HOME,OPENAI_API_KEY");
    let mut request = lab.text_run(&scenario_path("20-text-run")).request;
    for (key, value) in [
        ("CODEX_HOME", "/elsewhere/.codex"),
        ("OPENAI_API_KEY", "sk-foreign"),
        (LOGGED_ENV_ENV, logged_env.as_str()),
    ] {
        request.env.0.insert(key.into(), value.into());
    }
    request.account = Some(work_place(&lab));
    let codex = codex::harness();
    let runner = codex.text_runner().expect("Codex runs text");
    let (outcome, _) = text_outcome(|signals| runner.run(request, signals)).await;
    assert_eq!(outcome, Ok("Short answer.".into()));
    let home = lab.path(".codex-work").display().to_string();
    let starts = started_env(&lab.path("text.log"));
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0].get("CODEX_HOME"), Some(&home));
    assert_eq!(starts[0].get("OPENAI_API_KEY"), None);

    let mut fixture = lab.fixture("native", &scenario_path("05-resume"), Start::Resume);
    for (key, value) in [
        ("CODEX_HOME", "/elsewhere/.codex"),
        (LOGGED_ENV_ENV, "CODEX_HOME"),
    ] {
        fixture.request.env.0.insert(key.into(), value.into());
    }
    fixture.request.account = Some(AccountBinding {
        account_id: None,
        resume: None,
        usage: None,
        place_id: "default".into(),
        folder: None,
        oauth_token: None,
    });
    let mut direct = Direct::open(fixture.request).await;
    let signals = direct.turn(prompt("go on")).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    direct.close().await;
    let log = scenario::read_log(&lab.path("native.log")).expect("log");
    assert_eq!(sent(&log, "thread/resume")[0]["threadId"], OLD_THREAD);
    assert!(sent(&log, "thread/start").is_empty(), "{log:?}");
    let starts = started_env(&lab.path("native.log"));
    assert_eq!(
        starts[0].get("CODEX_HOME").map(String::as_str),
        Some("/elsewhere/.codex")
    );
}

fn started_env(log: &Path) -> Vec<BTreeMap<String, String>> {
    scenario::read_log(log)
        .expect("log")
        .into_iter()
        .filter_map(|record| match record {
            FakeLogRecord::Started { env, .. } => Some(env),
            _ => None,
        })
        .collect()
}
