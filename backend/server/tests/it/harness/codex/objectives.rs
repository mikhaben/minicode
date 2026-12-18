use super::*;

const CONTEXT: &str = "<minicode kind=\"environment\">context</minicode>";

fn objectives_opening(resume: bool) -> Vec<String> {
    vec![
        json!({"expect_stdin":{"method":"initialize"}}).to_string(),
        json!({"respond":{"id":"$id","result":{}}}).to_string(),
        json!({"expect_stdin":{"method":"initialized"}}).to_string(),
        json!({"expect_stdin":{"method":if resume {"thread/resume"} else {"thread/start"}}})
            .to_string(),
        json!({"respond":{"id":"$id","result":{"thread":{"id":"thr_1"}}}}).to_string(),
    ]
}

fn objectives_inject(lines: &mut Vec<String>, block: &str) {
    lines.push(json!({"expect_stdin":{"method":"thread/inject_items","params":{
        "threadId":"thr_1","items":[{"type":"message","role":"developer","content":[{"type":"input_text","text":block}]}]
    }}}).to_string());
    lines.push(json!({"respond":{"id":"$id","result":{}}}).to_string());
}

fn objectives_turn(lines: &mut Vec<String>, text: &str, id: &str, compacted: bool) {
    lines.push(json!({"expect_stdin":{"method":"turn/start","params":{"input":[{"type":"text","text":text}]}}}).to_string());
    lines.push(
        json!({"respond":{"id":"$id","result":{"turn":{"id":id,"status":"inProgress"}}}})
            .to_string(),
    );
    if compacted {
        lines.push(
            json!({"emit":{"method":"item/completed","params":{
                "threadId":"thr_1","turnId":id,"item":{"id":"compact","type":"contextCompaction"}
            }}})
            .to_string(),
        );
    }
    lines.push(json!({"emit":{"method":"turn/completed","params":{"threadId":"thr_1","turn":{"id":id,"status":"completed"}}}}).to_string());
}

#[tokio::test]
async fn objectives_reuse_the_process_and_restore_only_before_the_next_turn() {
    const BLOCK: &str = "Current objectives";
    let removed = minicode_transcript::agent_app::OBJECTIVES_REMOVED;
    let lab = Lab::new();
    let mut lines = objectives_opening(false);
    objectives_turn(&mut lines, "before", "t1", false);
    objectives_inject(&mut lines, BLOCK);
    objectives_turn(&mut lines, "after", "t2", true);
    objectives_inject(&mut lines, BLOCK);
    objectives_turn(&mut lines, "restored", "t3", false);
    objectives_turn(&mut lines, "unchanged", "t4", false);
    objectives_inject(&mut lines, removed);
    objectives_turn(&mut lines, "removed", "t5", false);
    objectives_turn(&mut lines, "empty", "t6", false);
    let scenario = lab.scenario("objectives", &lines);
    let fixture = lab.fixture("turn", &scenario, Start::Fresh);
    let mut direct = Direct::open(fixture.request).await;
    for (text, block) in [
        ("before", None),
        ("after", Some(BLOCK)),
        ("restored", Some(BLOCK)),
        ("unchanged", Some(BLOCK)),
        ("removed", None),
        ("empty", None),
    ] {
        direct
            .turn(TurnInput {
                objectives: block.map(String::from),
                ..prompt(text)
            })
            .await;
    }
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).unwrap();
    assert_eq!(started(&log).len(), 1);
    let injects = sent(&log, "thread/inject_items");
    let texts: Vec<_> = injects
        .iter()
        .map(|line| line["items"][0]["content"][0]["text"].as_str().unwrap())
        .collect();
    assert_eq!(texts, vec![BLOCK, BLOCK, removed]);
    let methods: Vec<_> = stdin(&log)
        .into_iter()
        .filter_map(|line| line["method"].as_str().map(String::from))
        .collect();
    let relevant: Vec<_> = methods
        .iter()
        .filter(|method| matches!(method.as_str(), "turn/start" | "thread/inject_items"))
        .map(String::as_str)
        .collect();
    assert_eq!(
        relevant,
        vec![
            "turn/start",
            "thread/inject_items",
            "turn/start",
            "thread/inject_items",
            "turn/start",
            "turn/start",
            "thread/inject_items",
            "turn/start",
            "turn/start"
        ]
    );
}

#[tokio::test]
async fn objectives_seed_reopen_and_remove_once() {
    use sha2::{Digest, Sha256};
    const BLOCK: &str = "Current objectives";
    let lab = Lab::new();
    let mut lines = objectives_opening(true);
    objectives_turn(&mut lines, "same", "t1", false);
    objectives_inject(
        &mut lines,
        minicode_transcript::agent_app::OBJECTIVES_REMOVED,
    );
    objectives_turn(&mut lines, "removed", "t2", false);
    objectives_turn(&mut lines, "empty", "t3", false);
    let scenario = lab.scenario("objectives-reopen", &lines);
    let mut fixture = lab.fixture("turn", &scenario, Start::Resume);
    fixture.request.resume = Some(ResumeRef("thr_1".into()));
    fixture.request.objectives_delivered = Some(hex::encode(Sha256::digest(BLOCK.as_bytes())));
    let mut direct = Direct::open(fixture.request).await;
    for (text, objectives) in [("same", Some(BLOCK)), ("removed", None), ("empty", None)] {
        direct
            .turn(TurnInput {
                objectives: objectives.map(String::from),
                ..prompt(text)
            })
            .await;
    }
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).unwrap();
    assert_eq!(started(&log).len(), 1);
    assert_eq!(sent(&log, "thread/inject_items").len(), 1);
    assert_eq!(
        sent(&log, "thread/inject_items")[0]["items"][0]["content"][0]["text"],
        minicode_transcript::agent_app::OBJECTIVES_REMOVED
    );
}

#[tokio::test]
async fn objectives_after_a_rewind_are_withdrawn_or_restored_once() {
    const BLOCK: &str = "Current objectives";
    let removed = minicode_transcript::agent_app::OBJECTIVES_REMOVED;
    for kept in [false, true] {
        let block = kept.then_some(BLOCK);
        let lab = Lab::new();
        let mut lines = objectives_opening(false);
        objectives_inject(&mut lines, BLOCK);
        objectives_turn(&mut lines, "first", "t1", false);
        objectives_turn(&mut lines, "second", "t2", false);
        lines.push(json!({"expect_stdin":{"method":"thread/revert","params":{"threadId":"thr_1","beforeTurnId":"t2"}}}).to_string());
        lines.push(json!({"respond":{"id":"$id","result":{}}}).to_string());
        objectives_inject(&mut lines, block.unwrap_or(removed));
        objectives_turn(&mut lines, "edited", "t3", false);
        objectives_turn(&mut lines, "after", "t4", false);
        let scenario = lab.scenario("objectives-rewind", &lines);
        let fixture = lab.fixture("turn", &scenario, Start::Fresh);
        let mut direct = Direct::open(fixture.request).await;
        for text in ["first", "second"] {
            direct
                .turn(TurnInput {
                    objectives: Some(BLOCK.into()),
                    ..prompt(text)
                })
                .await;
        }
        assert_eq!(
            direct
                .session
                .control(SessionControl::Rewind {
                    provider_turn_id: Some("t2".into()),
                })
                .await,
            Ok(ControlOutcome::Rewound { resume: None })
        );
        for text in ["edited", "after"] {
            direct
                .turn(TurnInput {
                    objectives: block.map(String::from),
                    ..prompt(text)
                })
                .await;
        }
        direct.close().await;
        let log = scenario::read_log(&lab.path("turn.log")).unwrap();
        let texts: Vec<_> = sent(&log, "thread/inject_items")
            .iter()
            .map(|line| line["items"][0]["content"][0]["text"].clone())
            .collect();
        assert_eq!(
            texts,
            vec![json!(BLOCK), json!(block.unwrap_or(removed))],
            "kept: {kept}"
        );
    }
}

#[tokio::test]
async fn objectives_refused_after_a_compaction_go_in_on_the_retry() {
    const BLOCK: &str = "Current objectives";
    let lab = Lab::new();
    let mut lines = objectives_opening(false);
    objectives_inject(&mut lines, BLOCK);
    objectives_turn(&mut lines, "first", "t1", true);
    lines.push(json!({"expect_stdin":{"method":"thread/inject_items"}}).to_string());
    lines.push(
        json!({"respond":{"id":"$id","error":{"code":-32000,"message":"injection refused"}}})
            .to_string(),
    );
    objectives_inject(&mut lines, BLOCK);
    objectives_turn(&mut lines, "retry", "t2", false);
    let scenario = lab.scenario("objectives-restore-refused", &lines);
    let fixture = lab.fixture("turn", &scenario, Start::Fresh);
    let mut direct = Direct::open(fixture.request).await;
    direct
        .turn(TurnInput {
            objectives: Some(BLOCK.into()),
            ..prompt("first")
        })
        .await;
    let rejected = direct
        .session
        .submit(TurnInput {
            objectives: Some(BLOCK.into()),
            ..prompt("refused")
        })
        .await;
    assert!(
        matches!(rejected, Admission::Rejected { .. }),
        "{rejected:?}"
    );
    direct
        .until(|signals| {
            signals.iter().any(|signal| {
                matches!(
                    signal,
                    HarnessSignal::Event(HarnessEvent::ObjectivesDelivered { hash: Some(hash) })
                        if hash == minicode_harness::shared::objectives::UNKNOWN
                )
            })
        })
        .await;
    direct
        .turn(TurnInput {
            objectives: Some(BLOCK.into()),
            ..prompt("retry")
        })
        .await;
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).unwrap();
    assert_eq!(started(&log).len(), 1);
    assert_eq!(sent(&log, "thread/inject_items").len(), 3);
    let texts: Vec<_> = sent(&log, "turn/start")
        .iter()
        .map(|line| line["input"][0]["text"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(texts, vec!["first", "retry"]);
}

#[tokio::test]
async fn objectives_manual_compaction_defers_injection_until_the_next_turn() {
    const BLOCK: &str = "Current objectives";
    let lab = Lab::new();
    let mut lines = objectives_opening(false);
    lines.push(json!({"expect_stdin":{"method":"thread/compact/start"}}).to_string());
    lines.push(
        json!({"respond":{"id":"$id","result":{"turn":{"id":"compact","status":"inProgress"}}}})
            .to_string(),
    );
    lines.push(json!({"emit":{"method":"thread/compacted","params":{"threadId":"thr_1","turnId":"compact"}}}).to_string());
    lines.push(json!({"emit":{"method":"turn/completed","params":{"threadId":"thr_1","turn":{"id":"compact","status":"completed"}}}}).to_string());
    objectives_inject(&mut lines, BLOCK);
    objectives_turn(&mut lines, "next", "t2", false);
    let scenario = lab.scenario("objectives-manual-compact", &lines);
    let fixture = lab.fixture("turn", &scenario, Start::Fresh);
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct
            .session
            .control(SessionControl::Compact {
                config: model_config(),
                instructions: None,
                objectives: Some(BLOCK.into()),
            })
            .await
            .unwrap(),
        ControlOutcome::Compaction(Admission::Accepted)
    );
    direct.until(|signals| settled(signals).len() == 1).await;
    direct
        .turn(TurnInput {
            objectives: Some(BLOCK.into()),
            ..prompt("next")
        })
        .await;
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).unwrap();
    assert_eq!(started(&log).len(), 1);
    assert_eq!(sent(&log, "thread/inject_items").len(), 1);
}

#[tokio::test]
async fn objectives_restore_after_compaction_and_reopen() {
    const BLOCK: &str = "Current objectives";
    let lab = Lab::new();
    let mut lines = objectives_opening(false);
    objectives_inject(&mut lines, BLOCK);
    objectives_turn(&mut lines, "first", "t1", true);
    let scenario = lab.scenario("objectives-before-park", &lines);
    let fixture = lab.fixture("turn", &scenario, Start::Fresh);
    let mut direct = Direct::open(fixture.request).await;
    let signals = direct
        .turn(TurnInput {
            objectives: Some(BLOCK.into()),
            ..prompt("first")
        })
        .await;
    assert!(signals.iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::ObjectivesDelivered { hash: Some(_) })
    )));
    let persisted = signals
        .iter()
        .rev()
        .find_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::ObjectivesDelivered { hash }) => Some(hash.clone()),
            _ => None,
        })
        .unwrap();
    direct.close().await;
    let mut lines = objectives_opening(true);
    objectives_inject(&mut lines, BLOCK);
    objectives_turn(&mut lines, "next", "t2", false);
    let scenario = lab.scenario("objectives-after-park", &lines);
    let mut fixture = lab.fixture("reopen", &scenario, Start::Resume);
    fixture.request.resume = Some(ResumeRef("thr_1".into()));
    fixture.request.objectives_delivered = persisted;
    let mut direct = Direct::open(fixture.request).await;
    let admission = direct
        .session
        .submit(TurnInput {
            objectives: Some(BLOCK.into()),
            ..prompt("next")
        })
        .await;
    let log = scenario::read_log(&lab.path("reopen.log")).unwrap();
    assert_eq!(admission, Admission::Accepted, "reopen requests: {log:#?}");
    direct.until(|signals| settled(signals).len() == 1).await;
    direct.close().await;
    let log = scenario::read_log(&lab.path("reopen.log")).unwrap();
    assert_eq!(started(&log).len(), 1);
    assert_eq!(sent(&log, "thread/inject_items").len(), 1);
}

fn instructed(text: &str, instructions: &str) -> TurnInput {
    TurnInput {
        instructions: Some(instructions.into()),
        ..prompt(text)
    }
}

#[tokio::test]
async fn steer_keeps_the_running_turn_environment_context() {
    let lab = Lab::new();
    let mut lines: Vec<String> = std::fs::read_to_string(scenario_path("12-steer"))
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    let context = json!({"minicode":{"kind":"application","value":CONTEXT}});
    for line in &mut lines {
        let mut step: Value = serde_json::from_str(line).unwrap();
        if matches!(
            step.pointer("/expect_stdin/method").and_then(Value::as_str),
            Some("turn/start" | "turn/steer")
        ) {
            step["expect_stdin"]["params"]["additionalContext"] = context.clone();
        }
        *line = step.to_string();
    }
    let path = lab.path("steer-context.jsonl");
    std::fs::write(&path, lines.join("\n")).unwrap();
    let mut fixture = lab.fixture("turn", &path, Start::Fresh);
    fixture.request.instructions = Some(CONTEXT.into());
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct
            .session
            .submit(instructed("contract steer", CONTEXT))
            .await,
        Admission::Accepted
    );
    direct
        .until(|signals| signals.contains(&delta("Working")))
        .await;
    assert_eq!(
        direct
            .session
            .steer(SteerInput {
                text: "contract steer more".into(),
                attachments: Vec::new()
            })
            .await
            .unwrap(),
        Admission::Accepted
    );
    direct.until(|signals| !settled(signals).is_empty()).await;
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).unwrap();
    assert_eq!(started(&log).len(), 1);
    let steers = sent(&log, "turn/steer");
    assert_eq!(steers.len(), 1);
    assert_eq!(steers[0]["additionalContext"], context);
    assert_eq!(sent(&log, "turn/start")[0]["additionalContext"], context);
}

#[tokio::test]
async fn unchanged_instructions_go_back_after_a_compaction() {
    let lab = Lab::new();
    let fixture = lab.fixture(
        "turn",
        &scenario_path("33-instructions-after-compaction"),
        Start::Fresh,
    );
    let mut direct = Direct::open(fixture.request).await;
    let moved = "<minicode kind=\"environment\">moved</minicode>";
    for (text, instructions) in [
        ("summarize the changelog", CONTEXT),
        ("continue", CONTEXT),
        ("with moved context", moved),
        ("another turn", moved),
    ] {
        direct.turn(instructed(text, instructions)).await;
    }
    let signals = direct.until(|signals| settled(signals).len() == 4).await;
    assert!(
        settled(&signals)
            .iter()
            .all(|outcome| **outcome == TurnOutcome::Completed),
        "{signals:#?}"
    );
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).expect("log");
    assert_eq!(sent(&log, "thread/inject_items").len(), 1, "{log:?}");
    assert_eq!(sent(&log, "turn/start").len(), 4, "{log:?}");
}

#[tokio::test]
async fn a_refused_restore_neither_stops_the_turn_nor_repeats() {
    let lab = Lab::new();
    let fixture = lab.fixture(
        "turn",
        &scenario_path("34-instructions-restore-refused"),
        Start::Fresh,
    );
    let mut direct = Direct::open(fixture.request).await;
    for text in ["summarize the changelog", "continue", "another turn"] {
        direct.turn(instructed(text, CONTEXT)).await;
    }
    let signals = direct.until(|signals| settled(signals).len() == 3).await;
    assert!(
        settled(&signals)
            .iter()
            .all(|outcome| **outcome == TurnOutcome::Completed),
        "{signals:#?}"
    );
    assert!(!has_error(&signals), "{signals:#?}");
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).expect("log");
    assert_eq!(sent(&log, "thread/inject_items").len(), 1, "{log:?}");
}
