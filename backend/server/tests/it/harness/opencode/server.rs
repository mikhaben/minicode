use super::*;

#[tokio::test]
async fn server_readiness_timeout_keeps_connector_output_as_diagnostics() {
    const HELD: &str = "opencode.server.starting";
    const WARNING: &str = "Connector warning: please sign in to the optional connector";
    let lab = Lab::new();
    let script = lab.path("never-listens.jsonl");
    std::fs::write(
        &script,
        format!(
            "{}\n{}",
            json!({"emit_text": WARNING}),
            json!({"pause": HELD})
        ),
    )
    .unwrap();
    let mut request = lab.request("slow-start", &script, model(), Start::Fresh);
    request
        .env
        .0
        .insert("MINICODE_TEST_PAUSE".into(), HELD.into());
    let opened = tokio::spawn(async move {
        minicode_integrations::opencode::harness()
            .open(request)
            .await
    });
    let reached = lab.path(&format!("pause/{HELD}.reached"));
    tokio::task::spawn_blocking(move || crate::support::daemon::wait_for_file(&reached))
        .await
        .unwrap();
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(30)).await;
    tokio::time::resume();
    let error = tokio::time::timeout(TIMEOUT, opened)
        .await
        .unwrap()
        .unwrap()
        .err()
        .expect("the server never announced readiness");
    let HarnessError::StartTimedOut { message } = error else {
        panic!("{error:?}");
    };
    assert!(message.starts_with("OpenCode server didn't say it was listening within 30 s"));
    assert!(message.contains(&format!("Recent OpenCode output:\n{WARNING}")));
}

#[tokio::test]
async fn an_unauthenticated_server_is_refused() {
    let direct = Direct::new();
    let error = open(direct.request("20-unauthenticated", model(), Start::Fresh))
        .await
        .err()
        .expect("the open fails");
    assert_eq!(
        error,
        HarnessError::Spawn {
            message:
                "This OpenCode server accepted a request without its password. Update OpenCode."
                    .into()
        }
    );
    let log = direct.log();
    let paths: Vec<(&str, &str)> = requests(&log)
        .iter()
        .map(|r| (r.method.as_str(), r.path.as_str()))
        .collect();
    assert!(
        !paths.contains(&("POST", CREATE_PATH)),
        "a refused server created a session: {paths:?}"
    );
    assert_eq!(paths.len(), 1, "{paths:?}");
    assert_scoped(&[log], &direct.lab.cwd());
}

#[tokio::test]
async fn a_required_resume_never_starts_fresh() {
    let direct = Direct::new();
    let mut req = direct.request("19-resume-required", model(), Start::Resume("ses_old"));
    req.resume_required = true;
    let error = open(req).await.err().expect("the open fails");
    let HarnessError::Spawn { message } = error else {
        panic!("{error:?}");
    };
    assert!(
        message.starts_with("OpenCode has no session ses_old to resume: "),
        "{message}"
    );
    assert!(
        !requests(&direct.log())
            .iter()
            .any(|r| r.method == "POST" && r.path == CREATE_PATH)
    );
}

#[tokio::test]
async fn unsupported_versions_are_refused_before_starting() {
    for (printed, found) in [
        ("opencode 1.14.39", "1.14.39"),
        ("opencode 3.0.0", "3.0.0"),
        ("not a version", "unknown"),
    ] {
        let refused = HarnessError::VersionUnsupported {
            found: found.into(),
            supported: "2.x".into(),
        };
        let direct = Direct::new();
        let mut req = direct.request("01-plain-turn", model(), Start::Fresh);
        req.env.0.insert(VERSION_ENV.into(), printed.into());
        let error = open(req).await.err().expect("the open fails");
        assert_eq!(error, refused);
        let mut env = direct
            .lab
            .env(&direct.lab.scenario("24-catalog"), &direct.log);
        env.0.insert(VERSION_ENV.into(), printed.into());
        let ctx = CatalogContext {
            binary: fake_harness(),
            env,
            cwd: direct.lab.cwd(),
            guard: guard(),
            state_dir: direct.lab.path("state"),
        };
        let harness = minicode_integrations::opencode::harness();
        assert_eq!(harness.catalog(ctx).await, Err(refused.clone()));
        let mut text = direct.lab.text_run().request;
        text.env.0.insert(VERSION_ENV.into(), printed.into());
        let (signals, _received) = mpsc::channel(SIGNAL_CHANNEL_CAPACITY);
        let runner = harness.text_runner().expect("OpenCode runs text");
        assert_eq!(runner.run(text, signals).await, Err(refused));
        assert!(starts(&direct.log()).is_empty(), "the server started");
        let text_log = direct.lab.path("text.log");
        assert!(
            !text_log.exists() || starts(&scenario::read_log(&text_log).expect("log")).is_empty(),
            "the text run's server started"
        );
    }
}

#[tokio::test]
async fn a_prompt_without_an_answer_is_unknown() {
    let direct = Direct::new();
    let config = TurnConfig {
        runtime_mode: RuntimeMode::FullAccess,
        ..model()
    };
    let mut request = direct.request("21-prompt-timeout-denies", config.clone(), Start::Fresh);
    request.env.0.insert(
        "MINICODE_TEST_PAUSE".into(),
        "opencode.prompt.pending".into(),
    );
    let opened = open(request).await.expect("open");
    let mut seen = collect(opened.signals);
    let session = opened.session;
    let first = TurnInput {
        config: config.clone(),
        ..prompt("first")
    };
    assert_eq!(session.submit(first).await, Admission::Accepted);
    wait_for(&mut seen, is_settled).await;
    let second = TurnInput {
        config,
        ..prompt("never answered")
    };
    let pending = Arc::clone(&session);
    let submit = tokio::spawn(async move { pending.submit(second).await });
    let reached = direct.lab.path("pause/opencode.prompt.pending.reached");
    tokio::task::spawn_blocking(move || crate::support::daemon::wait_for_file(&reached))
        .await
        .expect("pause receipt");
    tokio::time::pause();
    let admission = submit.await.unwrap();
    tokio::time::resume();
    assert!(
        matches!(&admission, Admission::Unknown { reason } if reason.contains("30000 ms")),
        "{admission:?}"
    );
    session.close().await;
}

#[tokio::test]
async fn v2_waits_for_server_connected() {
    let direct = Direct::new();
    let error = open(direct.request("22-not-connected", model(), Start::Fresh))
        .await
        .err()
        .expect("the open fails");
    assert_eq!(
        error,
        HarnessError::Spawn {
            message: "OpenCode's event stream ended before server.connected".into()
        }
    );
}

#[tokio::test]
async fn v2_a_refused_policy_keeps_the_prompt_back() {
    let direct = Direct::new();
    let opened = open(direct.request("33-policy-refused", model(), Start::Fresh))
        .await
        .expect("open");
    let mut seen = collect(opened.signals);
    let session = opened.session;
    let admission = session.submit(prompt("contract turn")).await;
    assert_eq!(
        admission,
        Admission::rejected("OpenCode didn't take the access policy: Policy refused")
    );
    let signals = wait_for(&mut seen, |signal| {
        matches!(signal, HarnessSignal::Exited { .. })
    })
    .await;
    assert!(settled(&signals).is_empty(), "{signals:#?}");
    assert!(
        !requests(&direct.log())
            .iter()
            .any(|request| request.path.ends_with("/prompt"))
    );
}

#[tokio::test]
async fn v2_html_readiness_is_refused() {
    let direct = Direct::new();
    let error = open(direct.request("34-html-info", model(), Start::Fresh))
        .await
        .err()
        .expect("the open fails");
    assert_eq!(
        error,
        HarnessError::Spawn {
            message: "OpenCode /api/info did not return a supported 2.x JSON response.".into()
        }
    );
}

#[tokio::test]
async fn v2_catalog_comes_from_a_temporary_server() {
    let direct = Direct::new();
    let scenario = direct.lab.scenario("24-catalog");
    let ctx = CatalogContext {
        binary: fake_harness(),
        env: direct.lab.env(&scenario, &direct.log),
        cwd: direct.lab.cwd(),
        guard: guard(),
        state_dir: direct.lab.path("state"),
    };
    let models = minicode_integrations::opencode::harness()
        .catalog(ctx)
        .await
        .expect("catalog");
    assert_eq!(models.len(), 1, "{models:?}");
    let model = &models[0];
    assert_eq!(
        (model.id.as_str(), model.name.as_str()),
        ("openai/gpt-5", "GPT 5")
    );
    assert_eq!(model.context_window, Some(128_000));
    let values = |at: usize| -> Vec<&str> {
        model.settings[at]
            .options
            .iter()
            .map(|o| o.value.as_str())
            .collect()
    };
    assert_eq!(values(0), ["default", "low", "high"]);
    assert_eq!(values(1), ["build"]);
    let log = direct.log();
    let started = starts(&log);
    assert_eq!(started.len(), 1);
    assert!(
        !started[0].0.iter().any(|arg| arg == "models"),
        "{:?}",
        started[0].0
    );
    assert_scoped(&[log], &direct.lab.cwd());
}

fn ports(log: &[FakeLogRecord]) -> Vec<String> {
    starts(log)
        .iter()
        .map(|(args, _)| {
            args.iter()
                .find(|arg| arg.starts_with("--port="))
                .cloned()
                .expect("a --port argument")
        })
        .collect()
}

#[tokio::test]
async fn a_server_that_exits_before_listening_starts_on_a_new_port() {
    let direct = Direct::new();
    let starts_dir = direct.lab.path("starts");
    std::fs::create_dir(&starts_dir).expect("scenario folder");
    std::fs::write(starts_dir.join("1.jsonl"), r#"{"exit": 1}"#).expect("first start");
    std::fs::copy(
        direct.lab.scenario("01-plain-turn"),
        starts_dir.join("2.jsonl"),
    )
    .expect("second start");
    let req = direct
        .lab
        .request("direct", &starts_dir, model(), Start::Fresh);
    let opened = open(req).await.expect("the second start serves");
    let ports = ports(&direct.log());
    assert_eq!(ports.len(), 2, "{ports:?}");
    assert_ne!(ports[0], ports[1]);
    opened.session.close().await;
}

#[tokio::test]
async fn a_server_that_keeps_exiting_names_the_limit() {
    let direct = Direct::new();
    let starts_dir = direct.lab.path("starts");
    std::fs::create_dir(&starts_dir).expect("scenario folder");
    std::fs::write(starts_dir.join("default.jsonl"), r#"{"exit": 1}"#).expect("every start");
    let req = direct
        .lab
        .request("direct", &starts_dir, model(), Start::Fresh);
    let error = open(req).await.err().expect("the open fails");
    let HarnessError::Spawn { message } = error else {
        panic!("{error:?}");
    };
    assert!(
        message.starts_with("OpenCode server exited before it was listening (code 1)")
            && message.ends_with("start_attempts=2, asked for 3"),
        "{message}"
    );
    assert_eq!(ports(&direct.log()).len(), 2);
}

#[tokio::test]
async fn a_daemon_session_runs_on_an_opencode_server() {
    use crate::flow::{Flow, Follower, command, send};
    use crate::support::fake::Fake;
    use minicode_protocol::HarnessId;
    use minicode_protocol::sessions::{
        Block, ModelsList, ModelsListParams, SessionStatus, SessionsCreate,
    };

    let fake = Fake::new("opencode", &["opencode/daemon-turn.jsonl"])
        .with_catalog("opencode/daemon-catalog.jsonl");
    let flow = Flow::with_fake(
        fake,
        &[("MINICODE_FAKE_VERSION_OPENCODE", "opencode 2.0.22")],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let catalog = client
        .call::<ModelsList>(ModelsListParams {
            project_id: Some(project.id.clone()),
            harnesses: Some(vec![HarnessId::new("opencode")]),
        })
        .await
        .expect("models.list");
    let ids: Vec<&str> = catalog.models[&HarnessId::new("opencode")]
        .iter()
        .map(|model| model.id.as_str())
        .collect();
    assert_eq!(ids, ["opencode:openai/fixture-model"], "{catalog:?}");
    let params = json!({ "projectId": project.id, "harness": "opencode",
        "model": "opencode:openai/fixture-model", "runtimeMode": "supervised" });
    let session = command::<SessionsCreate>(&client, "create-opencode", params)
        .await
        .expect("create")
        .session_id;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "send-opencode", &session, "hello")
        .await
        .expect("send");
    let answered = follower
        .until("the answered turn", |value| {
            value.status == SessionStatus::Idle
                && value.session.blocks.iter().any(|block| {
                    matches!(&**block, Block::Assistant(assistant) if assistant.text.contains("Headless OpenCode completed"))
                })
        })
        .await;
    assert_eq!(
        answered.session.provider_session_id.as_deref(),
        Some("fixture_open")
    );
}
