use std::path::PathBuf;
use std::time::Duration;

use minicode_harness::api::{
    Admission, ControlOutcome, HarnessError, HarnessEvent, InteractionReply, OpenRequest,
    PermissionDecision, SessionControl, TurnConfig, TurnOutcome,
};
use minicode_integrations::antigravity;
use minicode_protocol::sessions::{FallbackReason, RuntimeMode};
use serde_json::json;

use super::antigravity::{
    Lab, MODEL, Run, TIMEOUT, approval, prompts, scenario_path, sign_in_probe, text, unenforceable,
};
use super::{events, model_config, prompt, settled};

const FLOODED: &str = "antigravity.flooded";
const FLOOD: usize = 1500;

fn mode(runtime_mode: RuntimeMode) -> TurnConfig {
    TurnConfig {
        runtime_mode,
        ..model_config(MODEL)
    }
}

fn flood_scenario(lab: &Lab) -> PathBuf {
    let opening = std::fs::read_to_string(scenario_path("01-plain-turn")).expect("scenario");
    let mut steps: Vec<String> = opening.lines().take(5).map(str::to_owned).collect();
    let chunk = |text: &str| {
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_1", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}}}}}).to_string()
    };
    steps.push(
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_1"}}})
            .to_string(),
    );
    steps.extend((0..FLOOD).map(|_| chunk("a")));
    steps.push(chunk("Last."));
    steps.push(
        json!({"respond": {"jsonrpc": "2.0", "id": 3, "result": {"stopReason": "end_turn"}}})
            .to_string(),
    );
    steps.push(json!({"pause": FLOODED}).to_string());
    let path = lab.path("flood.jsonl");
    std::fs::write(&path, steps.join("\n") + "\n").expect("flood scenario");
    path
}

async fn reached(lab: &Lab, point: &str) {
    let file = lab
        .sandbox
        .root()
        .join("pause")
        .join(format!("{point}.reached"));
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    while !file.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "agy never wrote every frame"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_prompt_reply_settles_after_every_update_agy_wrote_before_it() {
    let lab = Lab::new();
    let mut request = lab.request_at("flood", &flood_scenario(&lab), model_config(MODEL));
    request
        .env
        .0
        .insert("MINICODE_TEST_PAUSE".into(), FLOODED.into());
    let opened = tokio::time::timeout(TIMEOUT, antigravity::harness().open(request))
        .await
        .expect("open returned")
        .expect("open");
    let admitted = tokio::time::timeout(
        TIMEOUT,
        opened.session.submit(prompt("Flood", model_config(MODEL))),
    )
    .await
    .expect("submit returned");
    assert_eq!(admitted, Admission::Accepted);
    reached(&lab, FLOODED).await;
    let mut signals = opened.signals;
    let mut seen = Vec::new();
    while settled(&seen).is_empty() {
        let signal = tokio::time::timeout(TIMEOUT, signals.recv())
            .await
            .expect("a signal")
            .expect("signals open");
        seen.push(signal);
    }
    assert_eq!(text(&seen), format!("{}Last.", "a".repeat(FLOOD)));
    assert_eq!(settled(&seen), [&TurnOutcome::Completed]);
    std::fs::write(
        lab.sandbox
            .root()
            .join("pause")
            .join(format!("{FLOODED}.release")),
        "",
    )
    .expect("release agy");
    tokio::time::timeout(TIMEOUT, opened.session.close())
        .await
        .expect("close returned");
}

#[tokio::test]
async fn a_permission_agy_asks_after_stop_is_cancelled_in_every_mode() {
    for runtime_mode in [RuntimeMode::FullAccess, RuntimeMode::Supervised] {
        let lab = Lab::new();
        let mut run = Run::open(lab.request("late", "28-late-permission", mode(runtime_mode)))
            .await
            .expect("open");
        let admitted = tokio::time::timeout(
            TIMEOUT,
            run.session.submit(prompt("Long task", mode(runtime_mode))),
        )
        .await
        .expect("submit returned");
        assert_eq!(admitted, Admission::Accepted);
        run.until(|signals| !text(signals).is_empty()).await;
        run.session.interrupt().await.expect("stop");
        let signals = run.settled().await;
        assert!(
            approval(&signals).is_none(),
            "{runtime_mode:?}: {signals:#?}"
        );
        assert_eq!(settled(&signals), [&TurnOutcome::Cancelled]);
        let answered = lab
            .stdin("late")
            .into_iter()
            .find(|frame| frame["id"] == 0 && frame.get("result").is_some())
            .expect("agy's request answered");
        assert_eq!(
            answered["result"],
            json!({"outcome": {"outcome": "cancelled"}})
        );
        run.close().await;
    }
}

#[tokio::test]
async fn a_mode_agy_did_not_take_refuses_the_turn_before_the_prompt() {
    let lab = Lab::new();
    let error = Run::open(lab.request("not-taken", "29-mode-not-taken", model_config(MODEL)))
        .await
        .map(|_| ())
        .expect_err("agy kept the auto mode");
    assert!(
        matches!(&error, HarnessError::Refused(refused) if refused.message.contains("agy reports mode \"auto\"")),
        "{error:?}"
    );
    assert_eq!(prompts(&lab, "not-taken"), 0);
}

#[tokio::test]
async fn agy_dropping_its_mode_selector_stops_the_turn_and_refuses_the_next() {
    let lab = Lab::new();
    let mut run = Run::open(lab.request("removed", "30-mode-removed", model_config(MODEL)))
        .await
        .expect("open");
    assert_eq!(run.turn("Work").await, Admission::Accepted);
    let signals = run.settled().await;
    assert_eq!(settled(&signals), [&TurnOutcome::Cancelled]);
    let next = run.turn("Again").await;
    let Admission::Rejected {
        cause: Some(error), ..
    } = next
    else {
        panic!("a turn without a mode selector was admitted: {next:?}");
    };
    assert!(unenforceable(&error).is_some(), "{error:?}");
    assert_eq!(prompts(&lab, "removed"), 1);
    run.close().await;
}

#[tokio::test]
async fn a_request_offering_only_a_lasting_allow_is_cancelled_even_in_full_access() {
    let lab = Lab::new();
    let config = mode(RuntimeMode::FullAccess);
    let mut run = Run::open(lab.request("lasting", "31-lasting-only", config.clone()))
        .await
        .expect("open");
    let admitted = tokio::time::timeout(TIMEOUT, run.session.submit(prompt("Build", config)))
        .await
        .expect("submit returned");
    assert_eq!(admitted, Admission::Accepted);
    let signals = run.settled().await;
    assert!(approval(&signals).is_none(), "{signals:#?}");
    assert!(events(&signals).iter().any(|event| matches!(event,
        HarnessEvent::Error { message, .. } if message.contains("never grants a lasting permission"))));
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    run.close().await;
}

#[tokio::test]
async fn auto_accept_edits_allows_edits_inside_the_workspace_and_asks_for_the_rest() {
    let lab = Lab::new();
    let config = mode(RuntimeMode::AutoAcceptEdits);
    let mut run = Run::open(lab.request("edits", "32-workspace-edits", config.clone()))
        .await
        .expect("open");
    let admitted = tokio::time::timeout(TIMEOUT, run.session.submit(prompt("Tidy", config)))
        .await
        .expect("submit returned");
    assert_eq!(admitted, Admission::Accepted);
    let asked = run.until(|signals| approval(signals).is_some()).await;
    assert!(events(&asked).iter().any(|event| matches!(event,
        HarnessEvent::ApprovalRequested { call_id, .. } if call_id.as_deref() == Some("call_2"))));
    run.session
        .respond(
            approval(&asked).expect("asked"),
            InteractionReply::Approval(PermissionDecision::Deny { message: None }),
        )
        .await
        .expect("answered");
    let signals = run.settled().await;
    let asked_for: Vec<&str> = events(&signals)
        .into_iter()
        .filter_map(|event| match event {
            HarnessEvent::ApprovalRequested { call_id, .. } => call_id.as_deref(),
            _ => None,
        })
        .collect();
    assert_eq!(asked_for, ["call_2"]);
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    run.close().await;
}

#[tokio::test]
async fn a_quota_refusal_before_any_update_is_a_usage_limit() {
    let lab = Lab::new();
    let mut run = Run::open(lab.request("quota", "33-quota-first-frame", model_config(MODEL)))
        .await
        .expect("open");
    assert_eq!(run.turn("Work").await, Admission::Accepted);
    let signals = run.settled().await;
    assert!(events(&signals).iter().any(|event| matches!(
        event,
        HarnessEvent::UsageLimited {
            resets_at: None,
            ..
        }
    )));
    assert!(matches!(
        settled(&signals)[..],
        [TurnOutcome::Failed {
            unavailable: Some(FallbackReason::UsageLimit),
            ..
        }]
    ));
    run.close().await;
}

#[tokio::test]
async fn agy_ending_its_login_before_the_code_fails_the_sign_in_without_input() {
    let lab = Lab::new();
    let harness = antigravity::harness();
    let auth = harness.native_auth().expect("native sign-in");
    let started = auth
        .start_code_sign_in(sign_in_probe(
            &lab,
            "exits",
            &["22-signin-methods", "34-signin-login-exits"],
        ))
        .await
        .expect("a sign-in link");
    let ended = tokio::time::timeout(TIMEOUT, started.finished)
        .await
        .expect("agy's exit ends the sign-in");
    assert!(
        matches!(&ended, Err(HarnessError::Failed { message }) if message.contains("before the code arrived")),
        "{ended:?}"
    );
    drop(started.code);
}

const AGY_IDLE: &str = "antigravity.agy_idle";

async fn refused_with_no_prompt(lab: &Lab, name: &str, opened_as: RuntimeMode) {
    let mut request = lab.request(name, name, mode(opened_as));
    request
        .env
        .0
        .insert("MINICODE_TEST_PAUSE".into(), AGY_IDLE.into());
    let run = Run::open(request).await.expect("open");
    let config = TurnConfig {
        model_settings: [("effort".to_owned(), "high".to_owned())].into(),
        ..mode(RuntimeMode::Supervised)
    };
    let admitted = tokio::time::timeout(TIMEOUT, run.session.submit(prompt("Work", config)))
        .await
        .expect("submit returned");
    let Admission::Rejected {
        cause: Some(error), ..
    } = &admitted
    else {
        panic!("a turn in agy's auto mode was not refused: {admitted:?}");
    };
    let message = unenforceable(error).unwrap_or_else(|| panic!("{error:?}"));
    assert!(message.contains("\"auto\""), "{message}");
    run.close().await;
    assert_eq!(prompts(lab, name), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn agy_leaving_the_asking_mode_while_the_turn_is_configured_sends_no_prompt() {
    refused_with_no_prompt(
        &Lab::new(),
        "36-mode-left-while-configuring",
        RuntimeMode::Supervised,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_earlier_mode_reply_never_overrides_a_later_mode_update() {
    refused_with_no_prompt(
        &Lab::new(),
        "37-mode-reply-then-update",
        RuntimeMode::FullAccess,
    )
    .await;
}

async fn compact(run: &Run) -> Admission {
    let op = SessionControl::Compact {
        config: model_config(MODEL),
        instructions: None,
        objectives: None,
    };
    match run.session.control(op).await.expect("compaction answered") {
        ControlOutcome::Compaction(admission) => admission,
        other => panic!("not a compaction: {other:?}"),
    }
}

#[tokio::test]
async fn compaction_needs_a_conversation_and_sends_the_instructions_again_after_it() {
    const RULES: &str = "Follow the project rules.";
    let lab = Lab::new();
    let opening = std::fs::read_to_string(scenario_path("01-plain-turn")).expect("scenario");
    let expect = |prompt: serde_json::Value| {
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_1", "prompt": prompt}}})
            .to_string()
    };
    let ends =
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"stopReason": "end_turn"}}})
            .to_string();
    let rules = json!({"type": "text", "text": format!("{RULES}\n\n")});
    let say = |text: &str| json!({"type": "text", "text": text});
    let mut steps: Vec<String> = opening.lines().take(5).map(str::to_owned).collect();
    for prompt in [
        json!([rules, say("One")]),
        json!([say("Two")]),
        json!([say("/compact")]),
        json!([rules, say("Three")]),
    ] {
        steps.extend([expect(prompt), ends.clone()]);
    }
    let scenario = lab.path("compact-rules.jsonl");
    std::fs::write(&scenario, steps.join("\n")).expect("scenario written");
    let mut run = Run::open(OpenRequest {
        instructions: Some(RULES.into()),
        ..lab.request_at("compact-rules", &scenario, model_config(MODEL))
    })
    .await
    .expect("opened");
    let refused = compact(&run).await;
    assert!(
        matches!(&refused, Admission::Rejected { reason, .. } if reason.contains("no conversation")),
        "{refused:?}"
    );
    for (turn, text) in ["One", "Two", "/compact", "Three"].into_iter().enumerate() {
        let admission = match text {
            "/compact" => compact(&run).await,
            text => run.turn(text).await,
        };
        assert_eq!(admission, Admission::Accepted, "{text}");
        let signals = run
            .until(|signals| settled(signals).len() == turn + 1)
            .await;
        assert_eq!(settled(&signals)[turn], &TurnOutcome::Completed, "{text}");
    }
    run.close().await;
}

#[tokio::test]
async fn a_terminal_not_found_warning_fails_a_text_run_instead_of_returning_warning_prose() {
    let lab = Lab::new();
    let harness = antigravity::harness();
    let runner = harness.text_runner().expect("antigravity text runner");
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let result = runner
        .run(
            minicode_harness::api::TextRunRequest {
                cwd: lab.path("work"),
                binary: PathBuf::from(crate::support::FAKE),
                env: lab.env(&scenario_path("51-not-found-warning"), &lab.log("text-404")),
                model: Some(MODEL.into()),
                settings: Default::default(),
                thread: None,
                ephemeral: true,
                prompt: "Name this session".into(),
                account: None,
                timeout: TIMEOUT,
                cancel: tokio_util::sync::CancellationToken::new(),
                guard: crate::support::guard(),
                state_dir: lab.path("state"),
            },
            tx,
        )
        .await;
    assert!(
        matches!(
            &result,
            Err(HarnessError::Failed { message })
                if message.contains("NOT_FOUND (code 404): Requested entity was not found.")
        ),
        "{result:?}"
    );
}

fn init_with_caps(agent_caps: serde_json::Value) -> Vec<String> {
    vec![
        json!({"expect_args_contain": ["acp"]}).to_string(),
        json!({"expect_stdin": {"jsonrpc": "2.0", "method": "initialize", "params": {"protocolVersion": 1}}}).to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {
            "protocolVersion": 1,
            "agentInfo": {"name": "Antigravity ACP Server", "version": "1.6.4"},
            "agentCapabilities": agent_caps,
            "authMethods": [{"id": "oauth-personal", "name": "Log in with Google"}]
        }}}).to_string(),
    ]
}

fn session_config_result(session_id: Option<&str>) -> serde_json::Value {
    let mut result = json!({
        "configOptions": [
            {"id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": MODEL, "options": [{"value": MODEL, "name": "Gemini 3.5 Pro"}]},
            {"id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": "default", "options": [{"value": "default", "name": "Default"}]}
        ]
    });
    if let Some(id) = session_id {
        result["sessionId"] = serde_json::Value::from(id);
    }
    result
}

#[tokio::test]
async fn native_system_prompt_append_is_sent_on_session_new_and_resent_after_compact() {
    const RULES: &str = "Follow the project rules.";
    let lab = Lab::new();
    let ends =
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"stopReason": "end_turn"}}})
            .to_string();
    let rules = json!({"type": "text", "text": format!("{RULES}\n\n")});
    let say = |text: &str| json!({"type": "text", "text": text});
    let expect_prompt = |prompt: serde_json::Value| {
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_1", "prompt": prompt}}})
            .to_string()
    };
    let mut steps = init_with_caps(json!({
        "loadSession": true,
        "sessionCapabilities": {"resume": {}},
        "_meta": {"antigravity": {"systemPrompt": {"append": true}}}
    }));
    steps.extend([
        json!({"expect_stdin": {"method": "session/new", "params": {
            "mcpServers": [],
            "_meta": {"antigravity": {"systemPrompt": {"append": RULES}}}
        }}})
        .to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": session_config_result(Some("agy_1"))}})
            .to_string(),
        expect_prompt(json!([say("One")])),
        ends.clone(),
        expect_prompt(json!([say("/compact")])),
        ends.clone(),
        expect_prompt(json!([rules, say("Two")])),
        ends,
    ]);
    let scenario = lab.path("native-instructions.jsonl");
    std::fs::write(&scenario, steps.join("\n")).expect("scenario");
    let mut run = Run::open(OpenRequest {
        instructions: Some(RULES.into()),
        ..lab.request_at("native-instructions", &scenario, model_config(MODEL))
    })
    .await
    .expect("open");
    for (turn, text) in ["One", "/compact", "Two"].into_iter().enumerate() {
        let admission = match text {
            "/compact" => compact(&run).await,
            text => run.turn(text).await,
        };
        assert_eq!(admission, Admission::Accepted, "{text}");
        let signals = run
            .until(|signals| settled(signals).len() == turn + 1)
            .await;
        assert_eq!(settled(&signals)[turn], &TurnOutcome::Completed, "{text}");
    }
    let new_req = lab
        .stdin("native-instructions")
        .into_iter()
        .find(|frame| frame["method"] == "session/new")
        .expect("session/new");
    assert!(new_req["params"].get("systemPrompt").is_none(), "{new_req}");
    run.close().await;
}

#[tokio::test]
async fn resume_load_and_dead_session_capability_keep_text_prefix_instructions() {
    const RULES: &str = "Follow the project rules.";
    let rules = json!({"type": "text", "text": format!("{RULES}\n\n")});
    let say = |text: &str| json!({"type": "text", "text": text});
    let ends =
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"stopReason": "end_turn"}}})
            .to_string();

    for (name, method, caps, resume) in [
        (
            "resume-prefix",
            "session/resume",
            json!({
                "loadSession": true,
                "sessionCapabilities": {"resume": {}},
                "_meta": {"antigravity": {"systemPrompt": {"append": true}}}
            }),
            Some(minicode_harness::api::ResumeRef("agy_old".into())),
        ),
        (
            "load-prefix",
            "session/load",
            json!({
                "loadSession": true,
                "sessionCapabilities": {},
                "_meta": {"antigravity": {"systemPrompt": {"append": true}}}
            }),
            Some(minicode_harness::api::ResumeRef("agy_old".into())),
        ),
        (
            "dead-cap-prefix",
            "session/new",
            json!({
                "loadSession": true,
                "sessionCapabilities": {"resume": {}, "systemPrompt": {}}
            }),
            None,
        ),
    ] {
        let lab = Lab::new();
        let sid = resume.as_ref().map_or("agy_1", |r| r.0.as_str());
        let mut steps = init_with_caps(caps);
        steps.extend([
            json!({"expect_stdin": {"method": method, "params": {"mcpServers": []}}}).to_string(),
            json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": session_config_result(resume.is_none().then_some("agy_1"))}})
                .to_string(),
            json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": sid, "prompt": [rules, say("Continue")]}}})
                .to_string(),
            ends.clone(),
        ]);
        let scenario = lab.path(&format!("{name}.jsonl"));
        std::fs::write(&scenario, steps.join("\n")).expect("scenario");
        let mut run = Run::open(OpenRequest {
            resume,
            instructions: Some(RULES.into()),
            ..lab.request_at(name, &scenario, model_config(MODEL))
        })
        .await
        .expect(name);
        assert_eq!(run.turn("Continue").await, Admission::Accepted, "{name}");
        assert_eq!(settled(&run.settled().await), [&TurnOutcome::Completed]);
        let open_req = lab
            .stdin(name)
            .into_iter()
            .find(|frame| frame["method"] == method)
            .expect(method);
        assert!(
            open_req["params"].get("systemPrompt").is_none(),
            "{name}: {open_req}"
        );
        assert!(
            open_req["params"].get("_meta").is_none(),
            "{name}: {open_req}"
        );
        run.close().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn close_sends_session_close_when_advertised_and_bounds_a_hung_reply() {
    let caps = json!({
        "loadSession": true,
        "sessionCapabilities": {"resume": {}, "close": {}}
    });

    let lab = Lab::new();
    let mut steps = init_with_caps(caps.clone());
    steps.extend([
        json!({"expect_stdin": {"method": "session/new", "params": {"mcpServers": []}}})
            .to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": session_config_result(Some("agy_1"))}})
            .to_string(),
        json!({"expect_stdin": {"method": "session/close", "params": {"sessionId": "agy_1"}}})
            .to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {}}}).to_string(),
    ]);
    let ok_scenario = lab.path("close-ok.jsonl");
    std::fs::write(&ok_scenario, steps.join("\n") + "\n").expect("scenario");
    let run = Run::open(lab.request_at("close-ok", &ok_scenario, model_config(MODEL)))
        .await
        .expect("open close-ok");
    run.close().await;
    assert!(
        lab.stdin("close-ok")
            .iter()
            .any(|frame| frame["method"] == "session/close"
                && frame["params"]["sessionId"] == "agy_1"),
        "close() did not send session/close: {:?}",
        lab.stdin("close-ok")
    );

    let hung_lab = Lab::new();
    let pause_point = "antigravity.close_hung";
    let mut hung_steps = init_with_caps(caps);
    hung_steps.extend([
        json!({"expect_stdin": {"method": "session/new", "params": {"mcpServers": []}}})
            .to_string(),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": session_config_result(Some("agy_2"))}})
            .to_string(),
        json!({"expect_stdin": {"method": "session/close", "params": {"sessionId": "agy_2"}}})
            .to_string(),
        json!({"pause": pause_point}).to_string(),
    ]);
    let hung_scenario = hung_lab.path("close-hung.jsonl");
    std::fs::write(&hung_scenario, hung_steps.join("\n") + "\n").expect("scenario");
    let mut req = hung_lab.request_at("close-hung", &hung_scenario, model_config(MODEL));
    req.env
        .0
        .insert("MINICODE_TEST_PAUSE".into(), pause_point.into());
    let hung = Run::open(req).await.expect("open close-hung");
    let started = tokio::time::Instant::now();
    hung.close().await;
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "close() blocked too long on hung session/close: {:?}",
        started.elapsed()
    );
    assert!(
        hung_lab
            .stdin("close-hung")
            .iter()
            .any(|frame| frame["method"] == "session/close"
                && frame["params"]["sessionId"] == "agy_2"),
        "close() did not send session/close before bounding: {:?}",
        hung_lab.stdin("close-hung")
    );
}
