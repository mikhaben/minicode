use super::*;

fn next_prompt(direct: &Direct) -> Vec<Value> {
    let source = std::fs::read_to_string(direct.lab.scenario("04-steer")).expect("scenario");
    let steps: Vec<Value> = source
        .lines()
        .map(|line| serde_json::from_str(line).expect("step"))
        .collect();
    let catalog = steps
        .iter()
        .position(|step| {
            step.pointer("/expect_http/path").and_then(Value::as_str) == Some("/api/agent")
        })
        .expect("catalog");
    let mut next = steps[catalog..catalog + 2].to_vec();
    next.extend(gap_http(
        direct,
        "/api/session/ses_1/prompt",
        200,
        json!({"id": "msg_next"}),
    ));
    let last = next.len() - 2;
    next[last]["expect_http"]["method"] = json!("POST");
    next.push(live_end());
    next
}

#[tokio::test]
async fn a_clean_recovery_restores_known_execution_and_a_live_descendant_doesnt() {
    let direct = Direct::new();
    let idle = [idle_marker("succeeded"), the_prompt()];
    let mut steps = gap_opening(&direct);
    steps.extend(gap_active(&direct, json!({})));
    steps.extend(gap_page(&direct, first_page(), &idle, Some("c2")));
    steps.extend(gap_none(&direct));
    steps.extend(next_prompt(&direct));
    for path in ["/api/session/ses_1/model", "/api/session/ses_1/compact"] {
        let mut step = gap_http(&direct, path, 200, json!({}));
        step[0]["expect_http"]["method"] = json!("POST");
        steps.extend(step);
    }
    steps.push(live_end());
    let (session, mut seen) = gap_session(&direct, &steps, "").await;
    let signals = gap_settled(&mut seen).await;
    assert!(
        signals
            .iter()
            .any(|signal| matches!(signal, HarnessSignal::ExecutionState { known: false, .. })),
        "the gap made execution unknown: {signals:#?}"
    );
    assert_eq!(last_known(&signals), Some(true), "{signals:#?}");
    assert_eq!(
        session.submit(prompt("after gap")).await,
        Admission::Accepted
    );
    let signals = seen
        .wait_for(|signals| settled(signals).len() == 2)
        .await
        .expect("the stream")
        .clone();
    assert_eq!(last_known(&signals), Some(true), "{signals:#?}");
    let compaction = session
        .control(SessionControl::IdleCompact {
            config: model(),
            instructions: None,
            objectives: None,
        })
        .await;
    assert!(
        matches!(
            compaction,
            Ok(ControlOutcome::Compaction(Admission::Accepted))
        ),
        "{compaction:?}"
    );
    session.close().await;

    let direct = Direct::new();
    let mut steps = gap_opening(&direct);
    steps.extend(gap_active(
        &direct,
        json!({"ses_child": {"type": "running"}}),
    ));
    steps.extend(gap_http(
        &direct,
        "/api/session/ses_child",
        200,
        json!({"id": "ses_child", "parentID": "ses_1"}),
    ));
    steps.extend(gap_page(&direct, first_page(), &idle, Some("c2")));
    steps.extend(gap_none(&direct));
    steps.extend(gap_lists(&direct, "ses_child", json!([]), json!([])));
    let (session, mut seen) = gap_session(&direct, &steps, "").await;
    let signals = gap_settled(&mut seen).await;
    assert_eq!(last_known(&signals), Some(false), "{signals:#?}");
    let compaction = session
        .control(SessionControl::IdleCompact {
            config: model(),
            instructions: None,
            objectives: None,
        })
        .await;
    assert!(
        matches!(
            compaction,
            Ok(ControlOutcome::Compaction(Admission::Rejected { .. }))
        ),
        "{compaction:?}"
    );
    session.close().await;
}

#[tokio::test]
async fn a_history_longer_than_one_page_recovers_the_whole_turn_in_order() {
    let direct = Direct::new();
    let mut steps = gap_opening(&direct);
    steps.extend(gap_active(&direct, json!({})));
    steps.extend(gap_page(
        &direct,
        first_page(),
        &[idle_marker("succeeded"), assistant_said("msg_b", "Second.")],
        Some("c2"),
    ));
    steps.extend(gap_page(
        &direct,
        json!({"cursor": "c2", "limit": "50"}),
        &[assistant_said("msg_a", "First. "), the_prompt()],
        Some("c3"),
    ));
    steps.extend(gap_none(&direct));
    let (session, mut seen) = gap_session(&direct, &steps, "").await;
    let signals = gap_settled(&mut seen).await;
    assert_eq!(said(&signals), "First. Second.");
    let log = direct.log();
    let pages: Vec<&str> = requests(&log)
        .iter()
        .filter(|request| request.path.ends_with("/message"))
        .map(|request| request.query.as_str())
        .collect();
    assert_eq!(pages.len(), 2, "{pages:?}");
    assert!(!pages[1].contains("order="), "{pages:?}");
    session.close().await;
}

#[tokio::test]
async fn a_missing_history_route_keeps_the_status_path() {
    let direct = Direct::new();
    let mut steps = gap_opening(&direct);
    steps.extend(gap_active(&direct, json!({})));
    let mut missing = gap_http(&direct, "/api/session/ses_1/message", 404, json!({}));
    missing[0]["expect_http"]["query"] = first_page();
    steps.extend(missing);
    steps.extend(gap_none(&direct));
    let (session, mut seen) = gap_session(&direct, &steps, "").await;
    let signals = gap_settled(&mut seen).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    assert_eq!(
        last_known(&signals),
        Some(false),
        "a partial recovery proves nothing"
    );
    session.close().await;
}

#[tokio::test]
async fn a_turn_with_no_prompt_recovers_requests_and_settles_once() {
    for kind in ["wake", "compaction"] {
        let direct = Direct::new();
        let text = std::fs::read_to_string(direct.lab.scenario("35-resync-idle")).expect("source");
        let lines: Vec<Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).expect("step"))
            .collect();
        let close = lines.iter().position(is_sse_close).expect("the drop");
        let mut steps: Vec<Value> = lines[..close]
            .iter()
            .filter(|step| step.get("pause").is_none())
            .cloned()
            .collect();
        if kind == "wake" {
            steps.push(live_end());
            steps.push(json!({"pause": "opencode.first-settled"}));
            steps.push(json!({"sse_emit": {"type": "session.execution.started",
                "data": {"sessionID": "ses_1"}}}));
            steps.push(json!({"sse_emit": {"type": "session.text.delta",
                "data": {"sessionID": "ses_1", "assistantMessageID": "msg_w", "ordinal": 0,
                    "delta": "Woken"}}}));
        } else {
            steps.push(live_end());
            steps.push(json!({"pause": "opencode.first-settled"}));
            for path in ["/api/session/ses_1/model", "/api/session/ses_1/compact"] {
                let mut step = gap_http(&direct, path, 200, json!({}));
                step[0]["expect_http"]["method"] = json!("POST");
                steps.extend(step);
            }
        }
        steps.push(json!({"sse_close": {}}));
        steps.push(json!({"sse_wait": {"path": "/api/event"}}));
        steps.extend(gap_active(&direct, json!({"ses_1": {"type": "running"}})));
        steps.extend(gap_lists(
            &direct,
            "ses_1",
            json!([permission_asked("ses_1", "per_gap")]),
            json!([]),
        ));
        let mut reply = gap_http(
            &direct,
            "/api/session/ses_1/permission/per_gap/reply",
            200,
            json!(true),
        );
        reply[0]["expect_http"]["method"] = json!("POST");
        steps.extend(reply);
        steps.push(json!({"sse_close": {}}));
        steps.push(json!({"sse_wait": {"path": "/api/event"}}));
        steps.extend(gap_active(&direct, json!({})));
        steps.extend(gap_none(&direct));
        let (session, mut seen) = gap_session(&direct, &steps, "opencode.first-settled").await;
        gap_settled(&mut seen).await;
        if kind == "compaction" {
            let session = session.clone();
            tokio::spawn(async move {
                session
                    .control(SessionControl::Compact {
                        config: model(),
                        instructions: None,
                        objectives: None,
                    })
                    .await
            });
        }
        gap_release(&direct, "opencode.first-settled");
        let asked = wait_for(&mut seen, |signal| {
            matches!(signal, HarnessSignal::Event(HarnessEvent::ApprovalRequested { request_id, .. })
                if request_id.0 == "per_gap")
        })
        .await;
        assert_eq!(settled(&asked).len(), 1, "{kind}: {asked:#?}");
        session
            .respond(
                RequestId("per_gap".into()),
                InteractionReply::Approval(PermissionDecision::Allow),
            )
            .await
            .expect("the permission's answer");
        let signals = tokio::time::timeout(
            TIMEOUT,
            seen.wait_for(|signals| settled(signals).len() >= 2),
        )
        .await
        .expect("the turn settles")
        .expect("the stream")
        .clone();
        assert_eq!(
            settled(&signals),
            [&TurnOutcome::Completed, &TurnOutcome::Completed],
            "{kind}"
        );
        let log = direct.log();
        let histories = requests(&log)
            .iter()
            .filter(|request| request.path.ends_with("/message"))
            .count();
        assert_eq!(histories, 0, "{kind}: no prompt, no history");
        session.close().await;
    }
}
