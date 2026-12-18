use super::*;

#[tokio::test]
async fn a_final_answer_lost_in_the_gap_is_shown_once() {
    let direct = Direct::new();
    let mut steps = gap_opening(&direct);
    steps.extend(gap_active(&direct, json!({})));
    steps.extend(gap_page(
        &direct,
        first_page(),
        &[
            idle_marker("succeeded"),
            assistant_said("msg_a", "The unique answer"),
            the_prompt(),
        ],
        Some("c2"),
    ));
    steps.extend(gap_none(&direct));
    let (session, mut seen) = gap_session(&direct, &steps, "").await;
    let signals = gap_settled(&mut seen).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    assert_eq!(said(&signals), "The unique answer");
    session.close().await;
}

#[tokio::test]
async fn a_failure_lost_in_the_gap_fails_the_turn_with_its_error() {
    let direct = Direct::new();
    let mut failed = assistant_said("msg_a", "Partly");
    failed["error"] = json!({"type": "unknown", "message": "The provider exploded"});
    let mut steps = gap_opening(&direct);
    steps.extend(gap_active(&direct, json!({})));
    steps.extend(gap_page(
        &direct,
        first_page(),
        &[idle_marker("failed"), failed, the_prompt()],
        Some("c2"),
    ));
    steps.extend(gap_none(&direct));
    let (session, mut seen) = gap_session(&direct, &steps, "").await;
    let signals = gap_settled(&mut seen).await;
    let message = failure(&signals);
    assert!(message.contains("The provider exploded"), "{message}");
    assert_eq!(said(&signals), "Partly");
    session.close().await;
}

#[tokio::test]
async fn requests_opened_in_the_gap_are_visible_and_answerable() {
    for (who, active) in [
        ("ses_1", json!({"ses_1": {"type": "running"}})),
        (
            "ses_child",
            json!({"ses_1": {"type": "running"}, "ses_child": {"type": "running"}}),
        ),
    ] {
        let direct = Direct::new();
        let mut steps = gap_opening(&direct);
        steps.extend(gap_active(&direct, active));
        if who == "ses_child" {
            steps.extend(gap_http(
                &direct,
                "/api/session/ses_child",
                200,
                json!({"id": "ses_child", "parentID": "ses_1"}),
            ));
        }
        steps.extend(gap_page(&direct, first_page(), &[the_prompt()], Some("c2")));
        let (permissions, forms) = (
            json!([permission_asked(who, "per_gap")]),
            json!([form_asked(who, "frm_gap")]),
        );
        if who == "ses_child" {
            steps.extend(gap_none(&direct));
        }
        steps.extend(gap_lists(&direct, who, permissions, forms));
        let mut reply = gap_http(
            &direct,
            &format!("/api/session/{who}/permission/per_gap/reply"),
            200,
            json!(true),
        );
        reply[0]["expect_http"]["method"] = json!("POST");
        reply[0]["expect_http"]["body"] = json!({"decision": "once"});
        steps.extend(reply);
        let mut answer = gap_http(
            &direct,
            &format!("/api/session/{who}/form/frm_gap/reply"),
            200,
            json!(true),
        );
        answer[0]["expect_http"]["method"] = json!("POST");
        answer[0]["expect_http"]["body"] = json!({"answer": {"color": "red"}});
        steps.extend(answer);
        steps.push(live_end());
        let (session, mut seen) = gap_session(&direct, &steps, "").await;
        let asked = wait_for(&mut seen, |signal| {
            matches!(signal, HarnessSignal::Event(HarnessEvent::QuestionAsked { request_id, .. })
                if request_id.0 == "frm_gap")
        })
        .await;
        let command = asked.iter().find_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::ApprovalRequested {
                request_id,
                preview,
                ..
            }) if request_id.0 == "per_gap" => preview.as_ref()?.command.as_deref(),
            _ => None,
        });
        assert_eq!(command, Some("ls"), "{who}: {asked:#?}");
        session
            .respond(
                RequestId("per_gap".into()),
                InteractionReply::Approval(PermissionDecision::Allow),
            )
            .await
            .expect("the permission's answer");
        session
            .respond(
                RequestId("frm_gap".into()),
                InteractionReply::Answer(UserQuestionReply::Answered {
                    answers: BTreeMap::from([("color".to_owned(), vec!["red".to_owned()])]),
                    custom: BTreeMap::new(),
                }),
            )
            .await
            .expect("the form's answer");
        let signals = gap_settled(&mut seen).await;
        assert_eq!(settled(&signals), [&TurnOutcome::Completed], "{who}");
        session.close().await;
    }
}

#[tokio::test]
async fn a_status_read_that_fails_once_is_retried_and_the_turn_settles() {
    let direct = Direct::new();
    let mut steps = gap_opening(&direct);
    steps.extend(gap_http(&direct, "/api/session/active", 503, json!({})));
    steps.extend(gap_active(&direct, json!({})));
    steps.extend(gap_page(
        &direct,
        first_page(),
        &[
            idle_marker("succeeded"),
            assistant_said("msg_a", "Done"),
            the_prompt(),
        ],
        Some("c2"),
    ));
    steps.extend(gap_none(&direct));
    let (session, mut seen) = gap_session(&direct, &steps, "").await;
    let signals = gap_settled(&mut seen).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    assert_eq!(said(&signals), "Done");
    session.close().await;
}

#[tokio::test]
async fn recovery_reads_failing_past_their_budget_fail_the_turn_visibly() {
    let direct = Direct::new();
    let mut steps = gap_opening(&direct);
    for _ in 0..3 {
        steps.extend(gap_http(&direct, "/api/session/active", 503, json!({})));
    }
    let mut abort = gap_http(&direct, ABORT_PATH, 200, json!({}));
    abort[0]["expect_http"]["method"] = json!("POST");
    steps.extend(abort);
    let (session, mut seen) = gap_session(&direct, &steps, "").await;
    let signals = gap_settled(&mut seen).await;
    let message = failure(&signals);
    assert!(
        message.ends_with("opencode_recovery_attempts=3, asked for 4"),
        "{message}"
    );
    session.close().await;
}

#[tokio::test]
async fn a_running_turn_stays_running_after_a_clean_recovery() {
    for (case, history) in [
        (
            "plain",
            vec![assistant_said("msg_a", "So far"), the_prompt()],
        ),
        (
            "older run's outcome in the turn's window",
            vec![
                idle_marker("failed"),
                assistant_said("msg_a", "So far"),
                the_prompt(),
            ],
        ),
        (
            "outcome before the prompt",
            vec![
                assistant_said("msg_a", "So far"),
                the_prompt(),
                idle_marker("failed"),
            ],
        ),
    ] {
        let direct = Direct::new();
        let mut steps = gap_opening(&direct);
        steps.extend(gap_active(&direct, json!({"ses_1": {"type": "running"}})));
        steps.extend(gap_page(&direct, first_page(), &history, Some("c2")));
        steps.extend(gap_none(&direct));
        steps.push(json!({"pause": "opencode.gap-tail"}));
        steps.push(live_end());
        let (session, mut seen) = gap_session(&direct, &steps, "opencode.gap-tail").await;
        let shown = wait_for(&mut seen, |signal| {
            matches!(signal, HarnessSignal::ExecutionState { known: true, .. })
        })
        .await;
        assert_eq!(said(&shown), "So far", "{case}");
        assert!(settled(&shown).is_empty(), "{case}: {shown:#?}");
        gap_release(&direct, "opencode.gap-tail");
        let signals = gap_settled(&mut seen).await;
        assert_eq!(settled(&signals), [&TurnOutcome::Completed], "{case}");
        session.close().await;
    }
}

#[tokio::test]
async fn live_events_racing_a_recovery_show_no_text_twice() {
    let direct = Direct::new();
    let text = |kind: &str, data: Value| {
        let mut body = json!({"sessionID": "ses_1", "assistantMessageID": "msg_a", "ordinal": 0});
        body.as_object_mut()
            .unwrap()
            .extend(data.as_object().unwrap().clone());
        json!({"sse_emit": {"type": kind, "data": body}})
    };
    let mut steps = gap_opening(&direct);
    steps.extend(gap_active(&direct, json!({"ses_1": {"type": "running"}})));
    let mut page = gap_page(
        &direct,
        first_page(),
        &[assistant_said("msg_a", "Hello there"), the_prompt()],
        Some("c2"),
    );
    let answer = page.pop().expect("the answer");
    steps.extend(page);
    steps.push(text("session.text.delta", json!({"delta": "Hello"})));
    steps.push(json!({"pause": "opencode.live-first"}));
    steps.push(answer);
    steps.extend(gap_none(&direct));
    steps.extend(gap_active(&direct, json!({"ses_1": {"type": "running"}})));
    steps.push(text("session.text.delta", json!({"delta": " there"})));
    steps.push(text("session.text.ended", json!({"text": "Hello there"})));
    steps.push(live_end());
    let (session, mut seen) = gap_session(&direct, &steps, "opencode.live-first").await;
    wait_for(&mut seen, |signal| {
        matches!(
            signal,
            HarnessSignal::Event(HarnessEvent::MessageDelta { .. })
        )
    })
    .await;
    gap_release(&direct, "opencode.live-first");
    let signals = gap_settled(&mut seen).await;
    assert_eq!(said(&signals), "Hello there");
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    session.close().await;
}
