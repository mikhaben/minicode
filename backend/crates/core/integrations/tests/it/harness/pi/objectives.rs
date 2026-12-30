use super::*;

fn objectives_prompt(text: &str, block: Option<&str>) -> TurnInput {
    TurnInput {
        objectives: block.map(String::from),
        ..input(text, config())
    }
}

#[tokio::test]
async fn objectives_defer_slashes_and_reuse_the_process() {
    const BLOCK: &str = "Current objectives";
    let removed = minicode_transcript::agent_app::OBJECTIVES_REMOVED;
    let lab = Lab::new();
    let mut lines = state_lines("pi-s1", MODEL, "medium").to_vec();
    lines.extend(turn_lines("before"));
    lines.extend(
        std::fs::read_to_string(scenario_path("handled"))
            .unwrap()
            .lines()
            .skip(2)
            .map(String::from),
    );
    for message in [
        format!("{BLOCK}\n\nafter"),
        "unchanged".into(),
        format!("{removed}\n\nremoved"),
        "empty".into(),
    ] {
        lines.extend(turn_lines(&message));
    }
    let scenario = lab.scenario("objectives", &lines);
    let mut run = open(&lab, "turn", &scenario, config()).await;
    for (index, (text, block)) in [
        ("before", None),
        ("/some-command", Some(BLOCK)),
        ("after", Some(BLOCK)),
        ("unchanged", Some(BLOCK)),
        ("removed", None),
        ("empty", None),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            run.submit(objectives_prompt(text, block)).await,
            Admission::Accepted
        );
        run.settled(index + 1).await;
    }
    run.close().await;
    assert_eq!(lab.starts("turn").len(), 1);
    let prompts: Vec<_> = lab
        .stdin("turn")
        .into_iter()
        .filter(|line| line["type"] == "prompt")
        .collect();
    assert!(
        prompts
            .iter()
            .all(|line| line.get("streamingBehavior").is_none())
    );
    assert_eq!(
        prompts
            .iter()
            .map(|line| line["message"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec![
            "before",
            "/some-command",
            &format!("{BLOCK}\n\nafter"),
            "unchanged",
            &format!("{removed}\n\nremoved"),
            "empty"
        ]
    );
}

#[tokio::test]
async fn objectives_seed_reopen_and_remove_once() {
    use sha2::{Digest, Sha256};
    const BLOCK: &str = "Current objectives";
    let lab = Lab::new();
    let mut lines = state_lines("pi-s1", MODEL, "medium").to_vec();
    for message in [
        "same".to_owned(),
        format!(
            "{}\n\nremoved",
            minicode_transcript::agent_app::OBJECTIVES_REMOVED
        ),
        "empty".into(),
    ] {
        lines.extend(turn_lines(&message));
    }
    let scenario = lab.scenario("objectives-reopen", &lines);
    let mut request = lab.request("turn", &scenario, config());
    request.resume = Some(ResumeRef("pi-s1".into()));
    request.objectives_delivered = Some(hex::encode(Sha256::digest(BLOCK.as_bytes())));
    let mut run = Run::open(&*harness(), request).await;
    for (index, (text, block)) in [("same", Some(BLOCK)), ("removed", None), ("empty", None)]
        .into_iter()
        .enumerate()
    {
        assert_eq!(
            run.submit(objectives_prompt(text, block)).await,
            Admission::Accepted
        );
        run.settled(index + 1).await;
    }
    run.close().await;
    assert_eq!(lab.starts("turn").len(), 1);
    let messages: Vec<_> = lab
        .stdin("turn")
        .into_iter()
        .filter(|line| line["type"] == "prompt")
        .map(|line| line["message"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(
        messages,
        vec![
            "same".to_owned(),
            format!(
                "{}\n\nremoved",
                minicode_transcript::agent_app::OBJECTIVES_REMOVED
            ),
            "empty".into()
        ]
    );
}

#[tokio::test]
async fn objectives_mid_turn_compaction_defers_until_next_owner_prompt() {
    const BLOCK: &str = "Current objectives";
    let lab = Lab::new();
    let mut lines = state_lines("pi-s1", MODEL, "medium").to_vec();
    let first = turn_lines(&format!("{BLOCK}\n\nfirst"));
    lines.extend(first[..2].iter().cloned());
    lines.push(json!({"emit":{"type":"agent_start"}}).to_string());
    lines.push(json!({"emit":{"type":"compaction_start","reason":"threshold"}}).to_string());
    lines.push(json!({"emit":{"type":"compaction_end","result":{}}}).to_string());
    lines.extend(first[2..].iter().cloned());
    lines.extend(turn_lines(&format!("{BLOCK}\n\nnext")));
    let scenario = lab.scenario("objectives-streaming-compact", &lines);
    let mut run = open(&lab, "turn", &scenario, config()).await;
    assert_eq!(
        run.submit(objectives_prompt("first", Some(BLOCK))).await,
        Admission::Accepted
    );
    run.settled(1).await;
    assert_eq!(
        run.submit(objectives_prompt("next", Some(BLOCK))).await,
        Admission::Accepted
    );
    run.settled(2).await;
    run.close().await;
    assert_eq!(lab.starts("turn").len(), 1);
    let prompts: Vec<_> = lab
        .stdin("turn")
        .into_iter()
        .filter(|line| line["type"] == "prompt")
        .map(|mut line| {
            line.as_object_mut().unwrap().remove("id");
            line
        })
        .collect();
    assert_eq!(
        prompts,
        vec![
            json!({"type":"prompt","message":format!("{BLOCK}\n\nfirst")}),
            json!({"type":"prompt","message":format!("{BLOCK}\n\nnext")}),
        ]
    );
}

#[tokio::test]
async fn objectives_compaction_holds_does_not_steer_and_next_prompt_restores() {
    const BLOCK: &str = "Current objectives";
    let lab = Lab::new();
    let mut lines: Vec<_> = std::fs::read_to_string(scenario_path("compaction-holds"))
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    lines.extend(turn_lines(&format!("{BLOCK}\n\nnext")));
    let scenario = lab.scenario("objectives-compaction-holds", &lines);
    let mut run = open(&lab, "turn", &scenario, config()).await;
    assert_eq!(
        run.submit(objectives_prompt("go", Some(BLOCK))).await,
        Admission::Accepted
    );
    run.settled(1).await;
    assert_eq!(
        run.submit(objectives_prompt("next", Some(BLOCK))).await,
        Admission::Accepted
    );
    run.settled(2).await;
    run.close().await;
    assert_eq!(lab.starts("turn").len(), 1);
    let prompts: Vec<_> = lab
        .stdin("turn")
        .into_iter()
        .filter(|line| line["type"] == "prompt")
        .map(|mut line| {
            line.as_object_mut().unwrap().remove("id");
            line
        })
        .collect();
    assert_eq!(
        prompts,
        vec![
            json!({"type":"prompt","message":format!("{BLOCK}\n\ngo")}),
            json!({"type":"prompt","message":format!("{BLOCK}\n\nnext")}),
        ]
    );
}

#[tokio::test]
async fn objectives_manual_compaction_does_not_steer_and_next_prompt_restores() {
    const BLOCK: &str = "Current objectives";
    let lab = Lab::new();
    let mut lines = state_lines("pi-s1", MODEL, "medium").to_vec();
    lines.extend(turn_lines(&format!("{BLOCK}\n\nfirst")));
    lines.extend(
        std::fs::read_to_string(scenario_path("compact"))
            .unwrap()
            .lines()
            .skip(2)
            .map(String::from),
    );
    lines.extend(turn_lines(&format!("{BLOCK}\n\nnext")));
    let scenario = lab.scenario("objectives-manual-compact", &lines);
    let mut run = open(&lab, "turn", &scenario, config()).await;
    assert_eq!(
        run.submit(objectives_prompt("first", Some(BLOCK))).await,
        Admission::Accepted
    );
    run.settled(1).await;
    assert_eq!(
        run.session
            .control(SessionControl::Compact {
                config: config(),
                instructions: None,
                objectives: Some(BLOCK.into()),
            })
            .await
            .unwrap(),
        ControlOutcome::Compaction(Admission::Accepted)
    );
    run.settled(2).await;
    assert_eq!(
        run.submit(objectives_prompt("next", Some(BLOCK))).await,
        Admission::Accepted
    );
    run.settled(3).await;
    run.close().await;
    assert_eq!(lab.starts("turn").len(), 1);
    let prompts: Vec<_> = lab
        .stdin("turn")
        .into_iter()
        .filter(|line| line["type"] == "prompt")
        .map(|mut line| {
            line.as_object_mut().unwrap().remove("id");
            line
        })
        .collect();
    assert_eq!(
        prompts,
        vec![
            json!({"type":"prompt","message":format!("{BLOCK}\n\nfirst")}),
            json!({"type":"prompt","message":format!("{BLOCK}\n\nnext")}),
        ]
    );
}

#[tokio::test]
async fn objectives_restore_on_next_owner_prompt_preserves_rewind() {
    const BLOCK: &str = "Current objectives";
    let lab = Lab::new();
    let mut lines = state_lines("pi-s1", MODEL, "medium").to_vec();
    let first = turn_lines(&format!("{BLOCK}\n\nfirst"));
    lines.extend(first[..2].iter().cloned());
    lines.push(json!({"emit":{"type":"agent_start"}}).to_string());
    lines.push(json!({"emit":{"type":"compaction_start"}}).to_string());
    lines.push(json!({"emit":{"type":"compaction_end","result":{}}}).to_string());
    lines.extend(first[2..].iter().cloned());
    lines.extend(turn_lines(&format!("{BLOCK}\n\nnext")));
    lines.push(json!({"expect_stdin":{"type":"get_fork_messages"}}).to_string());
    lines.push(json!({"respond":{"type":"response","id":"$id","command":"get_fork_messages","success":true,"data":{"messages":[
        {"entryId":"first-entry","text":format!("{BLOCK}\n\nfirst")},
        {"entryId":"owner-entry","text":format!("{BLOCK}\n\nnext")}
    ]}}}).to_string());
    lines.push(json!({"expect_stdin":{"type":"fork","entryId":"owner-entry"}}).to_string());
    lines.push(json!({"respond":{"type":"response","id":"$id","command":"fork","success":true,"data":{"cancelled":false}}}).to_string());
    lines.extend(state_lines("pi-s2", MODEL, "medium"));
    lines.extend(turn_lines(&format!("{BLOCK}\n\nedited")));
    let scenario = lab.scenario("objectives-rewind", &lines);
    let mut run = open(&lab, "turn", &scenario, config()).await;
    assert_eq!(
        run.submit(objectives_prompt("first", Some(BLOCK))).await,
        Admission::Accepted
    );
    run.settled(1).await;
    assert_eq!(
        run.submit(objectives_prompt("next", Some(BLOCK))).await,
        Admission::Accepted
    );
    run.settled(2).await;
    let outcome = run
        .session
        .control(SessionControl::Rewind {
            provider_turn_id: None,
        })
        .await;
    assert_eq!(
        outcome,
        Ok(ControlOutcome::Rewound {
            resume: Some(ResumeRef("pi-s2".into()))
        }),
        "requests: {:?}",
        lab.stdin("turn")
    );
    assert_eq!(
        run.submit(objectives_prompt("edited", Some(BLOCK))).await,
        Admission::Accepted
    );
    run.settled(3).await;
    run.close().await;
    assert_eq!(lab.starts("turn").len(), 1);
    let prompts: Vec<_> = lab
        .stdin("turn")
        .into_iter()
        .filter(|line| line["type"] == "prompt")
        .map(|mut line| {
            line.as_object_mut().unwrap().remove("id");
            line
        })
        .collect();
    assert_eq!(
        prompts,
        vec![
            json!({"type":"prompt","message":format!("{BLOCK}\n\nfirst")}),
            json!({"type":"prompt","message":format!("{BLOCK}\n\nnext")}),
            json!({"type":"prompt","message":format!("{BLOCK}\n\nedited")}),
        ]
    );
}

#[tokio::test]
async fn objectives_after_a_rewind_are_withdrawn_or_restored_once() {
    const BLOCK: &str = "Current objectives";
    let removed = minicode_transcript::agent_app::OBJECTIVES_REMOVED;
    for kept in [false, true] {
        let block = kept.then_some(BLOCK);
        let lab = Lab::new();
        let mut lines = state_lines("pi-s1", MODEL, "medium").to_vec();
        lines.extend(turn_lines(&format!("{BLOCK}\n\nfirst")));
        lines.extend(turn_lines("second"));
        lines.push(json!({"expect_stdin":{"type":"get_fork_messages"}}).to_string());
        lines.push(json!({"respond":{"type":"response","id":"$id","command":"get_fork_messages","success":true,"data":{"messages":[
            {"entryId":"first-entry","text":format!("{BLOCK}\n\nfirst")},
            {"entryId":"second-entry","text":"second"}
        ]}}}).to_string());
        lines.push(json!({"expect_stdin":{"type":"fork","entryId":"second-entry"}}).to_string());
        lines.push(json!({"respond":{"type":"response","id":"$id","command":"fork","success":true,"data":{"cancelled":false}}}).to_string());
        lines.extend(state_lines("pi-s2", MODEL, "medium"));
        let edited = format!("{}\n\nedited", block.unwrap_or(removed));
        lines.extend(turn_lines(&edited));
        lines.extend(turn_lines("after"));
        let scenario = lab.scenario("objectives-rewind-removed", &lines);
        let mut run = open(&lab, "turn", &scenario, config()).await;
        for (index, text) in ["first", "second"].into_iter().enumerate() {
            assert_eq!(
                run.submit(objectives_prompt(text, Some(BLOCK))).await,
                Admission::Accepted
            );
            run.settled(index + 1).await;
        }
        assert_eq!(
            run.session
                .control(SessionControl::Rewind {
                    provider_turn_id: None,
                })
                .await,
            Ok(ControlOutcome::Rewound {
                resume: Some(ResumeRef("pi-s2".into()))
            })
        );
        for (index, text) in ["edited", "after"].into_iter().enumerate() {
            assert_eq!(
                run.submit(objectives_prompt(text, block)).await,
                Admission::Accepted,
                "kept: {kept}"
            );
            run.settled(index + 3).await;
        }
        run.close().await;
        let prompts: Vec<_> = lab
            .stdin("turn")
            .into_iter()
            .filter(|line| line["type"] == "prompt")
            .map(|line| line["message"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            prompts,
            vec![
                format!("{BLOCK}\n\nfirst"),
                "second".to_owned(),
                edited,
                "after".to_owned(),
            ],
            "kept: {kept}"
        );
    }
}
