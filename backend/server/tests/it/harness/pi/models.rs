use super::*;

#[tokio::test]
async fn the_model_and_thinking_level_are_set_before_the_prompt() {
    let lab = Lab::new();
    let gpt = TurnConfig {
        model: Some("openai/gpt-5".into()),
        model_settings: [("thinking".to_owned(), "high".to_owned())].into(),
        ..TurnConfig::default()
    };
    let mut run = open(&lab, "turn", &scenario_path("models"), gpt.clone()).await;
    assert_eq!(
        run.submit(input("first", gpt.clone())).await,
        Admission::rejected("Thinking level unavailable")
    );
    run.until("the picker put back", |signals| {
        events(signals).contains(&&HarnessEvent::ConfigChanged {
            model: None,
            model_settings: [("thinking".to_owned(), "medium".to_owned())].into(),
        })
    })
    .await;
    assert_eq!(run.submit(input("again", gpt)).await, Admission::Accepted);
    let signals = run.settled(1).await;
    assert_eq!(outcomes(&signals), [&completed()]);
    assert!(events(&signals).contains(&&HarnessEvent::Context {
        used: Some(310),
        window: Some(400_000),
    }));
    run.close().await;
    assert_eq!(lab.starts("turn").len(), 1, "the refusal ended Pi");
}

#[tokio::test]
async fn the_thinking_level_pi_runs_is_the_one_shown() {
    let lab = Lab::new();
    let mut lines = state_lines("pi-s1", "anthropic/claude-sonnet-5", "low").to_vec();
    lines.extend([
        r#"{"expect_stdin": {"type": "set_model", "provider": "opencode", "modelId": "exo-free"}}"#.to_owned(),
        r#"{"emit": {"type": "thinking_level_changed", "level": "medium"}}"#.to_owned(),
        r#"{"respond": {"type": "response", "id": "$id", "command": "set_model", "success": true, "data": {"contextWindow": 200000}}}"#.to_owned(),
        r#"{"expect_stdin": {"type": "set_thinking_level", "level": "low"}}"#.to_owned(),
        r#"{"emit": {"type": "thinking_level_changed", "level": "high"}}"#.to_owned(),
        r#"{"respond": {"type": "response", "id": "$id", "command": "set_thinking_level", "success": true}}"#.to_owned(),
    ]);
    lines.extend(turn_lines("go"));
    let scenario = lab.scenario("thinking", &lines);
    let exo = TurnConfig {
        model: Some("opencode/exo-free".into()),
        model_settings: [("thinking".to_owned(), "low".to_owned())].into(),
        ..TurnConfig::default()
    };
    let mut run = open(&lab, "turn", &scenario, config()).await;
    assert_eq!(run.submit(input("go", exo)).await, Admission::Accepted);
    let signals = run.settled(1).await;
    assert!(
        events(&signals).contains(&&HarnessEvent::ConfigChanged {
            model: None,
            model_settings: [("thinking".to_owned(), "high".to_owned())].into(),
        }),
        "{signals:?}"
    );
    run.close().await;
}

#[tokio::test]
async fn a_prompt_refused_for_missing_credentials_asks_for_sign_in() {
    let lab = Lab::new();
    let mut lines = state_lines("pi-s1", MODEL, "medium").to_vec();
    lines.extend([
        r#"{"expect_stdin": {"type": "prompt"}}"#.to_owned(),
        r#"{"respond": {"type": "response", "id": "$id", "command": "prompt", "success": false, "error": "No API key found for anthropic.\n\nUse /login to log into a provider via OAuth or API key."}}"#.to_owned(),
    ]);
    let scenario = lab.scenario("no-key", &lines);
    let run = open(&lab, "turn", &scenario, config()).await;
    let refused = run.submit(input("go", config())).await;
    assert!(
        matches!(
            &refused,
            Admission::Rejected {
                cause: Some(HarnessError::NotAuthenticated { .. }),
                ..
            }
        ),
        "{refused:?}"
    );
    run.close().await;
}

#[tokio::test]
async fn the_default_model_pi_resolves_is_published() {
    let lab = Lab::new();
    let mut lines = state_lines("pi-s1", "openai-codex/gpt-5.4", "medium").to_vec();
    lines.extend(turn_lines("go"));
    let scenario = lab.scenario("default", &lines);
    let default = TurnConfig {
        model: Some("default".into()),
        ..TurnConfig::default()
    };
    let mut run = open(&lab, "turn", &scenario, default.clone()).await;
    assert!(
        !lab.starts("turn")[0].0.contains(&"--model".to_owned()),
        "a bare model went to --model"
    );
    assert_eq!(run.submit(input("go", default)).await, Admission::Accepted);
    let signals = run.settled(1).await;
    assert!(events(&signals).contains(&&HarnessEvent::ConfigChanged {
        model: Some("pi:openai-codex/gpt-5.4".into()),
        model_settings: BTreeMap::new(),
    }));
    run.close().await;
}

#[tokio::test]
async fn a_refused_model_change_publishes_no_model() {
    let lab = Lab::new();
    let mut lines = state_lines("pi-s1", MODEL, "medium").to_vec();
    lines.extend([
        r#"{"expect_stdin": {"type": "set_model", "provider": "openai-codex", "modelId": "gpt-5.4"}}"#.to_owned(),
        r#"{"respond": {"type": "response", "id": "$id", "command": "set_model", "success": false, "error": "Model unavailable"}}"#.to_owned(),
    ]);
    let scenario = lab.scenario("refused", &lines);
    let codex = TurnConfig {
        model: Some("openai-codex/gpt-5.4".into()),
        ..TurnConfig::default()
    };
    let run = open(&lab, "turn", &scenario, config()).await;
    assert_eq!(
        run.submit(input("go", codex)).await,
        Admission::rejected("Model unavailable")
    );
    let signals = run.close().await;
    assert!(
        !events(&signals)
            .iter()
            .any(|event| matches!(event, HarnessEvent::ConfigChanged { .. })),
        "{signals:?}"
    );
}
