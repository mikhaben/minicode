use super::*;

#[tokio::test]
async fn objectives_defer_slashes_and_reuse_the_process() {
    const BLOCK: &str = "<minicode kind=\"objectives\">\nGoal\n</minicode>";
    let lab = Lab::new();
    let mut lines = turn_opening()[..2].to_vec();
    let removed = minicode_transcript::agent_app::OBJECTIVES_REMOVED;
    let turns = [
        ("before", None, vec![json!({"type":"text","text":"before"})]),
        (
            "/model",
            Some(BLOCK),
            vec![json!({"type":"text","text":"/model"})],
        ),
        (
            "after",
            Some(BLOCK),
            vec![
                json!({"type":"text","text":BLOCK}),
                json!({"type":"text","text":"after"}),
            ],
        ),
        (
            "unchanged",
            Some(BLOCK),
            vec![json!({"type":"text","text":"unchanged"})],
        ),
        (
            "removed",
            None,
            vec![
                json!({"type":"text","text":removed}),
                json!({"type":"text","text":"removed"}),
            ],
        ),
        ("empty", None, vec![json!({"type":"text","text":"empty"})]),
    ];
    for (_, _, content) in &turns {
        lines.push(
            json!({"expect_stdin":{"type":"user","message":{"role":"user","content":content}}})
                .to_string(),
        );
        lines.push(json!({"emit":{"type":"system","subtype":"session_state_changed","state":"running","session_id":SESSION_ID}}).to_string());
        lines.extend(turn_closing());
    }
    let scenario = lab.scenario("objectives", &lines);
    let fixture = lab.fixture("turn", &scenario, &fake_harness(), Start::Fresh);
    let path = fixture.request.state_dir.join("objectives/session-turn.md");
    let mut direct = Direct::open(fixture.request).await;
    for (index, (text, block, _)) in turns.iter().enumerate() {
        let input = TurnInput {
            objectives: block.map(String::from),
            ..prompt(text)
        };
        assert_eq!(direct.session.submit(input).await, Admission::Accepted);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            block.unwrap_or_default()
        );
        direct
            .until(|signals| settled(signals).len() == index + 1)
            .await;
    }
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).unwrap();
    assert_eq!(started(&log).len(), 1);
    let sent: Vec<_> = stdin(&log)
        .into_iter()
        .filter(|line| line["type"] == "user")
        .map(|line| line["message"]["content"].clone())
        .collect();
    assert_eq!(
        sent,
        turns
            .iter()
            .map(|(_, _, content)| json!(content))
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn objectives_seed_reopen_and_remove_once() {
    use sha2::{Digest, Sha256};
    const BLOCK: &str = "objectives on the provider";
    let lab = Lab::new();
    let mut lines = turn_opening()[..2].to_vec();
    for _ in [
        "same",
        minicode_transcript::agent_app::OBJECTIVES_REMOVED,
        "empty",
    ] {
        lines.push(json!({"expect_stdin":{"type":"user"}}).to_string());
        lines.push(json!({"emit":{"type":"system","subtype":"session_state_changed","state":"running","session_id":SESSION_ID}}).to_string());
        lines.extend(turn_closing());
    }
    let scenario = lab.scenario("reopen-objectives", &lines);
    let mut fixture = lab.fixture("turn", &scenario, &fake_harness(), Start::Resume);
    fixture.request.resume = Some(ResumeRef(SESSION_ID.to_owned()));
    fixture.request.objectives_delivered = Some(hex::encode(Sha256::digest(BLOCK.as_bytes())));
    let mut direct = Direct::open(fixture.request).await;
    for (index, (text, objectives)) in [("same", Some(BLOCK)), ("remove", None), ("empty", None)]
        .into_iter()
        .enumerate()
    {
        assert_eq!(
            direct
                .session
                .submit(TurnInput {
                    objectives: objectives.map(String::from),
                    ..prompt(text)
                })
                .await,
            Admission::Accepted
        );
        direct
            .until(|signals| settled(signals).len() == index + 1)
            .await;
    }
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).unwrap();
    assert_eq!(started(&log).len(), 1);
    let sent: Vec<_> = stdin(&log)
        .into_iter()
        .filter(|line| line["type"] == "user")
        .map(|line| line["message"]["content"].clone())
        .collect();
    assert_eq!(
        sent,
        vec![
            json!([{"type":"text","text":"same"}]),
            json!([{"type":"text","text":minicode_transcript::agent_app::OBJECTIVES_REMOVED},{"type":"text","text":"remove"}]),
            json!([{"type":"text","text":"empty"}]),
        ]
    );
}

#[tokio::test]
async fn objectives_compaction_resends_even_when_hooks_are_enabled() {
    const BLOCK: &str = "Current objectives";
    for user_hooks in [true, false] {
        let lab = Lab::new();
        let mut lines = turn_opening()[..2].to_vec();
        lines.push(json!({"expect_stdin":{"type":"user"}}).to_string());
        lines.push(json!({"emit":{"type":"system","subtype":"session_state_changed","state":"running","session_id":SESSION_ID}}).to_string());
        lines.extend(turn_closing());
        lines.push(json!({"expect_stdin":{"type":"user","message":{"content":[{"type":"text","text":"/compact"}]}}}).to_string());
        lines.push(json!({"emit":{"type":"system","subtype":"compact_boundary"}}).to_string());
        lines.push(json!({"emit":{"type":"system","subtype":"session_state_changed","state":"running","session_id":SESSION_ID}}).to_string());
        lines.extend(turn_closing());
        lines.push(json!({"expect_stdin":{"type":"user"}}).to_string());
        lines.push(json!({"emit":{"type":"system","subtype":"session_state_changed","state":"running","session_id":SESSION_ID}}).to_string());
        lines.extend(turn_closing());
        let scenario = lab.scenario("objectives-compact", &lines);
        let mut fixture = lab.fixture("turn", &scenario, &fake_harness(), Start::Fresh);
        fixture.request.user_hooks = user_hooks;
        let path = fixture.request.state_dir.join("objectives/session-turn.md");
        let mut direct = Direct::open(fixture.request).await;
        assert_eq!(
            direct
                .session
                .submit(TurnInput {
                    objectives: Some(BLOCK.into()),
                    ..prompt("first")
                })
                .await,
            Admission::Accepted
        );
        direct.until(|signals| settled(signals).len() == 1).await;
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
        assert_eq!(std::fs::read_to_string(path).unwrap(), BLOCK);
        direct.until(|signals| settled(signals).len() == 2).await;
        assert_eq!(
            direct
                .session
                .submit(TurnInput {
                    objectives: Some(BLOCK.into()),
                    ..prompt("next")
                })
                .await,
            Admission::Accepted
        );
        direct.until(|signals| settled(signals).len() == 3).await;
        direct.close().await;
        let log = scenario::read_log(&lab.path("turn.log")).unwrap();
        assert_eq!(started(&log).len(), 1);
        let sent: Vec<_> = stdin(&log)
            .into_iter()
            .filter(|line| line["type"] == "user")
            .map(|line| line["message"]["content"].clone())
            .collect();
        let next = json!([{"type":"text","text":BLOCK},{"type":"text","text":"next"}]);
        assert_eq!(
            sent,
            vec![
                json!([{"type":"text","text":BLOCK},{"type":"text","text":"first"}]),
                json!([{"type":"text","text":"/compact"}]),
                next,
            ]
        );
    }
}

#[tokio::test]
async fn objectives_removed_around_a_compaction_are_withdrawn_once() {
    const BLOCK: &str = "Current objectives";
    let removed = minicode_transcript::agent_app::OBJECTIVES_REMOVED;
    for had_objectives in [true, false] {
        let lab = Lab::new();
        let mut lines = turn_opening()[..2].to_vec();
        for compact in [false, true, false, false] {
            lines.push(json!({"expect_stdin":{"type":"user"}}).to_string());
            lines.push(json!({"emit":{"type":"system","subtype":"session_state_changed","state":"running","session_id":SESSION_ID}}).to_string());
            if compact {
                lines.push(
                    json!({"emit":{"type":"system","subtype":"compact_boundary"}}).to_string(),
                );
            }
            lines.extend(turn_closing());
        }
        let scenario = lab.scenario("objectives-compact-removed", &lines);
        let fixture = lab.fixture("turn", &scenario, &fake_harness(), Start::Fresh);
        let mut direct = Direct::open(fixture.request).await;
        let block = had_objectives.then(|| BLOCK.to_owned());
        assert_eq!(
            direct
                .session
                .submit(TurnInput {
                    objectives: block,
                    ..prompt("first")
                })
                .await,
            Admission::Accepted
        );
        direct.until(|signals| settled(signals).len() == 1).await;
        assert_eq!(
            direct
                .session
                .control(SessionControl::Compact {
                    config: model_config(),
                    instructions: None,
                    objectives: None,
                })
                .await
                .unwrap(),
            ControlOutcome::Compaction(Admission::Accepted)
        );
        direct.until(|signals| settled(signals).len() == 2).await;
        for (index, text) in ["next", "after"].into_iter().enumerate() {
            assert_eq!(
                direct.session.submit(prompt(text)).await,
                Admission::Accepted
            );
            direct
                .until(|signals| settled(signals).len() == 3 + index)
                .await;
        }
        direct.close().await;
        let log = scenario::read_log(&lab.path("turn.log")).unwrap();
        let sent: Vec<_> = stdin(&log)
            .into_iter()
            .filter(|line| line["type"] == "user")
            .map(|line| line["message"]["content"].clone())
            .collect();
        let first = if had_objectives {
            json!([{"type":"text","text":BLOCK},{"type":"text","text":"first"}])
        } else {
            json!([{"type":"text","text":"first"}])
        };
        let next = if had_objectives {
            json!([{"type":"text","text":removed},{"type":"text","text":"next"}])
        } else {
            json!([{"type":"text","text":"next"}])
        };
        assert_eq!(
            sent,
            vec![
                first,
                json!([{"type":"text","text":"/compact"}]),
                next,
                json!([{"type":"text","text":"after"}]),
            ],
            "had objectives: {had_objectives}"
        );
    }
}

#[tokio::test]
async fn objectives_fresh_start_fallback_does_not_reuse_the_delivery_hash() {
    use sha2::{Digest, Sha256};
    const BLOCK: &str = "Current objectives";
    let lab = Lab::new();
    let mut second = turn_opening()[..2].to_vec();
    second.push(json!({"expect_stdin":{"type":"user"}}).to_string());
    second.push(json!({"emit":{"type":"system","subtype":"session_state_changed","state":"running","session_id":SESSION_ID}}).to_string());
    second.extend(turn_closing());
    let scenario = lab.scenarios(
        "objectives-missing",
        &[
            vec![
                r#"{"expect_stdin":{"type":"control_request","request":{"subtype":"initialize"}}}"#
                    .into(),
                r#"{"emit":"No conversation found"}"#.into(),
                r#"{"exit":1}"#.into(),
            ],
            second,
        ],
    );
    let mut fixture = lab.fixture("turn", &scenario, &fake_harness(), Start::Resume);
    fixture.request.resume = Some(ResumeRef(SESSION_ID.into()));
    fixture.request.objectives_delivered = Some(hex::encode(Sha256::digest(BLOCK.as_bytes())));
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct
            .session
            .submit(TurnInput {
                objectives: Some(BLOCK.into()),
                ..prompt("next")
            })
            .await,
        Admission::Accepted
    );
    direct
        .until(|signals| {
            settled(signals).len() == 1
                && matches!(
                    signals.iter().rev().find_map(|signal| match signal {
                        HarnessSignal::Event(HarnessEvent::ObjectivesDelivered { hash }) =>
                            Some(hash),
                        _ => None,
                    }),
                    Some(Some(_))
                )
        })
        .await;
    let signals = direct.seen.borrow().signals.clone();
    let hashes: Vec<_> = signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::ObjectivesDelivered { hash }) => Some(hash.clone()),
            _ => None,
        })
        .collect();
    assert!(matches!(hashes.as_slice(), [None, Some(_)]), "{hashes:?}");
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).unwrap();
    assert_eq!(started(&log).len(), 2);
    let sent: Vec<_> = stdin(&log)
        .into_iter()
        .filter(|line| line["type"] == "user")
        .map(|line| line["message"]["content"].clone())
        .collect();
    assert_eq!(
        sent,
        vec![json!([{"type":"text","text":BLOCK},{"type":"text","text":"next"}])]
    );
}
