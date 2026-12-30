use super::*;
use crate::antigravity::elicitation::Form;

fn old_tool(core: &mut Core, status: &str) -> u64 {
    let first = core.begin();
    core.update(
        &update("tool_call", json!({"toolCallId":"old","status":status})),
        NOW,
    );
    core.prompt_done(first, Ok(json!({"stopReason":"end_turn"})), NOW);
    events(core);
    core.begin()
}

#[test]
fn review_late_tool_cannot_acknowledge_a_prompt_or_close_its_stream() {
    for streaming in [false, true] {
        let mut core = bound(RuntimeMode::FullAccess);
        let next = old_tool(&mut core, "in_progress");
        if streaming {
            core.update(&text("agent_message_chunk", "New reply"), NOW);
            events(&mut core);
        }
        core.update(
            &update(
                "tool_call_update",
                json!({"toolCallId":"old","kind":"edit","status":"completed","locations":[{"path":"/repo/old"}]}),
            ),
            NOW,
        );
        let out = events(&mut core);
        assert_eq!(tool_events(&out), [("updated", "old".to_owned())]);
        assert!(out.iter().any(|signal| matches!(signal, HarnessSignal::Event(HarnessEvent::ToolUpdated { paths, .. }) if paths.is_empty())));
        assert!(
            !out.iter().any(|signal| matches!(
                signal,
                HarnessSignal::Event(HarnessEvent::MessageCompleted)
            ))
        );
        if !streaming {
            core.prompt_done(next, Err(rpc_failure("refused new prompt", None)), NOW);
            assert!(matches!(core.state(next), TurnState::Refused(_)));
        }
    }
}

fn form_for(tool: &str, required: Value) -> Value {
    json!({
        "sessionId":"s1","toolCallId":tool,"mode":"form","requestedSchema":{
            "type":"object","required":required,"properties":{
                "q1":{"type":"string","title":"Choose","enum":["b"]}
            }
        }
    })
}

#[test]
fn review_tagged_old_requests_do_not_act_under_the_new_turn() {
    for status in ["in_progress", "completed"] {
        let mut core = bound(RuntimeMode::Supervised);
        let next = old_tool(&mut core, status);
        core.runtime_mode = RuntimeMode::FullAccess;
        let permission = json!({
            "sessionId":"s1","toolCall":{"toolCallId":"old","title":"run a command"},
            "options":[{"optionId":"allow","name":"Allow","kind":"allow_once"}]
        });
        assert_eq!(
            core.permission(RpcId::Num(51), &permission),
            PermissionReply::Answer(acp::cancelled_outcome())
        );
        assert_eq!(
            core.elicitation(RpcId::Num(52), &form_for("old", json!([]))),
            PermissionReply::Answer(json!({"action":"cancel"}))
        );
        assert_eq!(core.state(next), TurnState::Waiting);
        assert!(events(&mut core).is_empty());
        assert_eq!(question(&mut core), PermissionReply::Asked);
    }
}

#[test]
fn review_required_fields_are_not_offered_as_skippable_form_pages() {
    assert!(Form::parse(&form_for("current", json!(["q1"]))).is_none());
    assert!(Form::parse(&form_for("current", json!([]))).is_some());
}

#[test]
fn review_a_permission_only_tag_cannot_create_a_tool_in_the_next_turn() {
    let mut core = bound(RuntimeMode::FullAccess);
    let first = core.begin();
    let permission = json!({
        "sessionId":"s1","toolCall":{"toolCallId":"old","title":"Run a command"},
        "options":[{"optionId":"allow","name":"Allow","kind":"allow_once"}]
    });
    assert_eq!(
        core.permission(RpcId::Num(51), &permission),
        PermissionReply::Answer(acp::selected("allow"))
    );
    core.prompt_done(first, Ok(json!({"stopReason":"end_turn"})), NOW);
    events(&mut core);
    let second = core.begin();
    core.update(
        &update(
            "tool_call_update",
            json!({"toolCallId":"old","status":"completed"}),
        ),
        NOW,
    );
    assert_eq!(core.state(second), TurnState::Waiting);
    assert!(events(&mut core).is_empty());
}

#[test]
fn review_a_late_checklist_cannot_replace_the_new_turns_tasks() {
    let mut core = bound(RuntimeMode::FullAccess);
    let first = core.begin();
    let items = |title| json!([{"title":title,"status":"in_progress"}]);
    core.update(&steps("old", "in_progress", items("Old")), NOW);
    core.prompt_done(first, Ok(json!({"stopReason":"end_turn"})), NOW);
    core.begin();
    core.update(&steps("new", "in_progress", items("New")), NOW);
    events(&mut core);
    core.update(&steps("old", "completed", items("Old stale")), NOW);
    assert!(events(&mut core).is_empty());
}

#[test]
fn review_unknown_quota_reset_is_upgraded_by_prompt_error_details() {
    let mut core = bound(RuntimeMode::Supervised);
    let seq = core.begin();
    core.update(
        &text(
            "agent_message_chunk",
            "⚠ agent executor error: RESOURCE_EXHAUSTED",
        ),
        NOW,
    );
    core.prompt_done(
        seq,
        Err(rpc_failure(
            "Internal error",
            Some("RESOURCE_EXHAUSTED, retry in 45s"),
        )),
        NOW,
    );
    assert_eq!(limits(&events(&mut core)), [None, Some(NOW + 45_000)]);
}

#[test]
fn review_model_prose_that_quotes_a_placeholder_remains_a_successful_reply() {
    let mut core = with_model(RuntimeMode::Supervised);
    let seq = core.begin();
    let prose = "⚠ Your log says unknown model key MODEL_PLACEHOLDER_M532: check the configuration";
    core.update(&text("agent_message_chunk", prose), NOW);
    core.prompt_done(seq, Ok(json!({"stopReason":"end_turn"})), NOW);
    let out = events(&mut core);
    assert_eq!(settled(&out), [&TurnOutcome::Completed]);
    assert!(out.iter().any(|signal| matches!(signal, HarnessSignal::Event(HarnessEvent::MessageDelta { text }) if text == prose)));
    assert_eq!(core.config.model.unwrap().current, "gemini-3.5-pro");
}

const CAPACITY_DETAILS: &str = r#"Cloud Code Assist API error (429): {"error":{"code":429,"status":"RESOURCE_EXHAUSTED","details":[{"@type":"type.googleapis.com/google.rpc.ErrorInfo","reason":"MODEL_CAPACITY_EXHAUSTED"},{"@type":"type.googleapis.com/google.rpc.RetryInfo","retryDelay":"15s"}]}}"#;

fn overloaded(out: &[HarnessSignal]) -> usize {
    out.iter()
        .filter(|signal| {
            matches!(
                signal,
                HarnessSignal::Event(HarnessEvent::Error {
                    unavailable: Some(FallbackReason::Overloaded),
                    ..
                })
            )
        })
        .count()
}

#[test]
fn review_model_capacity_in_a_prompt_failure_is_overloaded_not_a_usage_limit() {
    for acked in [true, false] {
        let mut core = bound(RuntimeMode::Supervised);
        let seq = core.begin();
        if acked {
            core.update(&text("agent_thought_chunk", "Working"), NOW);
        }
        core.prompt_done(
            seq,
            Err(rpc_failure("Internal error", Some(CAPACITY_DETAILS))),
            NOW,
        );
        let out = events(&mut core);
        assert!(limits(&out).is_empty(), "acked {acked}: {out:#?}");
        assert!(
            matches!(
                settled(&out)[..],
                [TurnOutcome::Failed {
                    unavailable: Some(FallbackReason::Overloaded),
                    ..
                }]
            ),
            "acked {acked}: {out:#?}"
        );
    }
}

#[test]
fn review_an_executor_capacity_warning_marks_the_turn_overloaded_once_and_is_not_a_reply() {
    let warning = "\u{26a0} agent executor error: generating and executing: Error 429, Status: RESOURCE_EXHAUSTED, Details: [reason: MODEL_CAPACITY_EXHAUSTED]";
    let mut core = bound(RuntimeMode::Supervised);
    let seq = core.begin();
    core.update(&text("agent_message_chunk", warning), NOW);
    core.update(&text("agent_message_chunk", warning), NOW);
    core.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), NOW);
    let out = events(&mut core);
    assert_eq!(overloaded(&out), 1, "{out:#?}");
    assert!(limits(&out).is_empty());
    assert!(!out.iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::MessageDelta { .. })
    )));
}

#[test]
fn config_and_mode_updates_acknowledge_an_active_prompt_only() {
    let mut core = bound(RuntimeMode::Supervised);
    core.update(
        &update(
            "config_option_update",
            json!({"configOptions": [{"id": "model", "category": "model", "type": "select", "currentValue": "gemini-3.5-pro", "options": [{"value": "gemini-3.5-pro", "name": "Gemini"}]}]}),
        ),
        NOW,
    );
    let first = core.begin();
    assert_eq!(core.state(first), TurnState::Waiting);
    core.update(
        &update(
            "config_option_update",
            json!({"configOptions": [{"id": "model", "category": "model", "type": "select", "currentValue": "gemini-3.5-pro", "options": [{"value": "gemini-3.5-pro", "name": "Gemini"}]}]}),
        ),
        NOW,
    );
    assert_eq!(core.state(first), TurnState::Acked);
    core.prompt_done(first, Ok(json!({"stopReason": "end_turn"})), NOW);
    events(&mut core);

    let second = core.begin();
    assert_eq!(core.state(second), TurnState::Waiting);
    core.update(
        &update("current_mode_update", json!({"currentModeId": "default"})),
        NOW,
    );
    assert_eq!(core.state(second), TurnState::Acked);
}

#[test]
fn mid_turn_steer_keeps_the_turn_open_until_the_last_prompt_rpc_settles() {
    let mut core = bound(RuntimeMode::Supervised);
    assert!(core.steerable().is_err());
    let seq = core.begin();
    core.prompting(seq, 10, "run-1".into());
    assert_eq!(core.steerable().as_deref(), Ok("s1"));
    core.add_steer(11);
    assert_eq!(core.prompt_seq(10), Some(seq));
    assert_eq!(core.prompt_seq(11), Some(seq));

    core.prompt_done_rpc(seq, 10, Ok(json!({"stopReason": "cancelled"})), NOW);
    assert!(core.busy());
    assert!(settled(&events(&mut core)).is_empty());

    core.update(&text("agent_message_chunk", "Steered reply"), NOW);
    core.prompt_done_rpc(seq, 11, Ok(json!({"stopReason": "end_turn"})), NOW);
    assert!(!core.busy());
    let out = events(&mut core);
    assert_eq!(settled(&out), [&TurnOutcome::Completed]);
    assert!(out.iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::MessageDelta { text }) if text == "Steered reply"
    )));
}

#[test]
fn steer_is_rejected_while_waiting_for_a_reply_or_stopping() {
    let mut core = bound(RuntimeMode::Supervised);
    let seq = core.begin();
    core.prompting(seq, 10, "run-1".into());
    assert_eq!(question(&mut core), PermissionReply::Asked);
    assert!(core.steerable().is_err());
    core.cancel(Instant::now());
    assert!(core.steerable().is_err());
}

#[test]
fn a_rejected_steer_rpc_reports_continuing_error_without_ending_the_active_turn() {
    let mut core = bound(RuntimeMode::Supervised);
    let seq = core.begin();
    core.prompting(seq, 10, "run-1".into());
    core.add_steer(11);
    core.prompt_done_rpc(
        seq,
        11,
        Err(rpc_failure("cannot steer right now", None)),
        NOW,
    );
    assert!(core.busy());
    let out = events(&mut core);
    assert!(settled(&out).is_empty());
    assert!(out.iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::Error { continues: true, message, .. })
            if message.contains("cannot steer right now")
    )));
}

#[test]
fn tool_events_and_approvals_carry_structured_previews() {
    use minicode_protocol::sessions::PreviewKind;

    let mut core = bound(RuntimeMode::Supervised);
    let seq = core.begin();
    core.update(
        &update(
            "tool_call",
            json!({
                "toolCallId": "t-read",
                "title": "read_file",
                "kind": "read",
                "status": "in_progress",
                "rawInput": {"Path": "/repo/src/main.rs", "StartLine": 12}
            }),
        ),
        NOW,
    );
    core.update(
        &update(
            "tool_call_update",
            json!({
                "toolCallId": "t-read",
                "title": "read_file",
                "kind": "read",
                "status": "completed",
                "locations": [{"path": "/repo/src/main.rs", "line": 12}]
            }),
        ),
        NOW,
    );
    let permission = json!({
        "sessionId": "s1",
        "toolCall": {
            "toolCallId": "t-cmd",
            "title": "run_command",
            "kind": "execute",
            "rawInput": {"CommandLine": "cargo test -p minicode-accounts"}
        },
        "options": [{"optionId": "allow", "name": "Allow", "kind": "allow_once"}]
    });
    assert_eq!(
        core.permission(RpcId::Num(99), &permission),
        PermissionReply::Asked
    );
    let out = events(&mut core);
    assert!(out.iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::ToolStarted {
            call_id,
            preview: Some(preview),
            ..
        }) if call_id == "t-read"
            && preview.kind == PreviewKind::Read
            && preview.path.as_deref() == Some("/repo/src/main.rs")
            && preview.start_line == Some(12)
    )));
    assert!(out.iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::ToolUpdated {
            call_id,
            preview: Some(preview),
            ..
        }) if call_id == "t-read" && preview.kind == PreviewKind::Read
    )));
    assert!(out.iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::ApprovalRequested {
            call_id: Some(call_id),
            preview: Some(preview),
            ..
        }) if call_id == "t-cmd"
            && preview.kind == PreviewKind::Shell
            && preview.command.as_deref() == Some("cargo test -p minicode-accounts")
    )));
    core.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), NOW);
}

#[test]
fn prompt_result_usage_emits_turn_metrics_for_single_and_steered_turns() {
    let mut core = bound(RuntimeMode::FullAccess);
    let seq = core.begin();
    core.prompting(seq, 10, "run-1".into());
    core.add_steer(11);
    core.update(&text("agent_message_chunk", "working"), NOW);
    let _ = events(&mut core);

    core.prompt_done_rpc(
        seq,
        10,
        Ok(json!({
            "stopReason": "end_turn",
            "usage": {
                "inputTokens": 20,
                "outputTokens": 50,
                "cachedReadTokens": 180,
                "cachedWriteTokens": 0,
                "totalTokens": 250
            }
        })),
        NOW,
    );
    let mid = events(&mut core);
    assert!(matches!(
        mid.as_slice(),
        [HarnessSignal::Event(HarnessEvent::TurnMetrics(metrics))]
            if metrics.input_tokens == Some(20)
                && metrics.output_tokens == Some(50)
                && metrics.cache_read_tokens == Some(180)
                && metrics.cache_hit_percent.is_some_and(|hit| (hit - 90.0).abs() < 1e-6)
    ));

    core.prompt_done_rpc(
        seq,
        11,
        Ok(json!({
            "stopReason": "end_turn",
            "usage": {
                "inputTokens": 80,
                "outputTokens": 150,
                "cachedReadTokens": 720,
                "cachedWriteTokens": 0,
                "totalTokens": 950
            }
        })),
        NOW,
    );
    let end = events(&mut core);
    assert!(end.iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::TurnMetrics(metrics))
            if metrics.input_tokens == Some(100)
                && metrics.output_tokens == Some(200)
                && metrics.cache_read_tokens == Some(900)
                && metrics.cache_hit_percent.is_some_and(|hit| (hit - 90.0).abs() < 1e-6)
    )));
    assert_eq!(settled(&end), [&TurnOutcome::Completed]);
}

const NOT_FOUND_WARNING: &str = "\u{26a0} NOT_FOUND (code 404): Requested entity was not found.";

fn message_text(out: &[HarnessSignal]) -> String {
    out.iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::MessageDelta { text }) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_terminal_google_not_found_warning_fails_the_turn_and_retains_prior_output() {
    let mut core = bound(RuntimeMode::FullAccess);
    let seq = core.begin();
    core.update(
        &update(
            "tool_call",
            json!({"toolCallId": "t1", "title": "Read README.md", "kind": "read", "status": "in_progress"}),
        ),
        NOW,
    );
    core.update(
        &update(
            "tool_call_update",
            json!({"toolCallId": "t1", "status": "completed"}),
        ),
        NOW,
    );
    core.update(
        &update(
            "tool_call",
            json!({"toolCallId": "t2", "title": "Run check", "kind": "execute", "status": "in_progress"}),
        ),
        NOW,
    );
    core.update(
        &update(
            "tool_call_update",
            json!({"toolCallId": "t2", "status": "failed"}),
        ),
        NOW,
    );
    core.update(&text("agent_message_chunk", NOT_FOUND_WARNING), NOW);
    core.update(
        &update("usage_update", json!({"used": 5210, "size": 1048576})),
        NOW,
    );
    core.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), NOW);
    let out = events(&mut core);
    assert_eq!(message_text(&out), "", "{out:#?}");
    assert_eq!(
        tool_events(&out),
        [
            ("started", "t1".to_owned()),
            ("updated", "t1".to_owned()),
            ("started", "t2".to_owned()),
            ("updated", "t2".to_owned()),
        ]
    );
    assert!(
        matches!(
            settled(&out)[..],
            [TurnOutcome::FailedBy {
                cause: HarnessError::Failed { message },
                ..
            }] if message.contains("NOT_FOUND (code 404): Requested entity was not found.")
        ),
        "{out:#?}"
    );
    assert_eq!(settled(&out)[0].unavailable(), None);
    assert!(!settled(&out)[0].auth_required());

    let mut partial = bound(RuntimeMode::FullAccess);
    let seq = partial.begin();
    partial.update(
        &text("agent_message_chunk", "Here is what I checked so far."),
        NOW,
    );
    partial.update(&text("agent_message_chunk", NOT_FOUND_WARNING), NOW);
    partial.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), NOW);
    let out = events(&mut partial);
    assert_eq!(message_text(&out), "Here is what I checked so far.");
    assert!(
        matches!(
            settled(&out)[..],
            [TurnOutcome::FailedBy {
                cause: HarnessError::Failed { message },
                ..
            }] if message.contains("NOT_FOUND (code 404): Requested entity was not found.")
        ),
        "{out:#?}"
    );

    let mut executor = bound(RuntimeMode::FullAccess);
    let seq = executor.begin();
    let wrapped = "\u{26a0} agent executor error: generating and executing: Error 404, Message: Requested entity was not found., Status: NOT_FOUND, Details: []";
    executor.update(&text("agent_message_chunk", wrapped), NOW);
    executor.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), NOW);
    let out = events(&mut executor);
    assert_eq!(message_text(&out), "");
    assert!(
        matches!(
            settled(&out)[..],
            [TurnOutcome::FailedBy {
                cause: HarnessError::Failed { message },
                ..
            }] if message.contains("Error 404") && message.contains("NOT_FOUND")
        ),
        "{out:#?}"
    );
    assert_eq!(settled(&out)[0].unavailable(), None);
}

#[test]
fn quoted_or_mid_message_not_found_warnings_and_tool_details_remain_completed_replies() {
    for single in [
        format!("The screenshot shows {NOT_FOUND_WARNING}"),
        format!("{NOT_FOUND_WARNING}\nThat came from Google."),
        format!("`{NOT_FOUND_WARNING}`"),
        format!("> {NOT_FOUND_WARNING}"),
        "\u{26a0} NOT_FOUND (code 200): mismatched code".to_owned(),
        "\u{26a0} Heads up: requested entity was not found.".to_owned(),
    ] {
        let mut core = bound(RuntimeMode::FullAccess);
        let seq = core.begin();
        core.update(&text("agent_message_chunk", &single), NOW);
        core.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), NOW);
        let out = events(&mut core);
        assert_eq!(settled(&out), [&TurnOutcome::Completed], "{single}");
        assert_eq!(message_text(&out), single);
    }

    for chunks in [
        vec![
            NOT_FOUND_WARNING,
            "\nThis means the upstream entity was missing.",
        ],
        vec!["```\n", NOT_FOUND_WARNING, "\n```"],
    ] {
        let mut core = bound(RuntimeMode::FullAccess);
        let seq = core.begin();
        for chunk in &chunks {
            core.update(&text("agent_message_chunk", chunk), NOW);
        }
        core.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), NOW);
        let out = events(&mut core);
        assert_eq!(settled(&out), [&TurnOutcome::Completed], "{chunks:?}");
        assert_eq!(message_text(&out), chunks.concat());
    }

    let mut followed_by_tool = bound(RuntimeMode::FullAccess);
    let seq = followed_by_tool.begin();
    followed_by_tool.update(&text("agent_message_chunk", NOT_FOUND_WARNING), NOW);
    followed_by_tool.update(
        &update(
            "tool_call",
            json!({"toolCallId": "t3", "title": "Read logs", "kind": "read", "status": "completed"}),
        ),
        NOW,
    );
    followed_by_tool.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), NOW);
    let out = events(&mut followed_by_tool);
    assert_eq!(settled(&out), [&TurnOutcome::Completed]);
    assert_eq!(message_text(&out), NOT_FOUND_WARNING);

    let mut tool_detail = bound(RuntimeMode::FullAccess);
    let seq = tool_detail.begin();
    tool_detail.update(
        &update(
            "tool_call",
            json!({"toolCallId": "t4", "title": "Run curl", "kind": "execute", "status": "in_progress"}),
        ),
        NOW,
    );
    tool_detail.update(
        &update(
            "tool_call_update",
            json!({
                "toolCallId": "t4",
                "status": "completed",
                "content": [{"type": "content", "content": {"type": "text", "text": NOT_FOUND_WARNING}}]
            }),
        ),
        NOW,
    );
    tool_detail.update(&text("agent_message_chunk", "Checked the endpoint."), NOW);
    tool_detail.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), NOW);
    let out = events(&mut tool_detail);
    assert_eq!(settled(&out), [&TurnOutcome::Completed]);
    assert_eq!(message_text(&out), "Checked the endpoint.");
}

#[test]
fn a_prompt_rpc_internal_error_preserves_google_not_found_details_and_keeps_acp_not_found_distinct()
{
    let details = "NOT_FOUND (code 404): Requested entity was not found.";
    for acked in [true, false] {
        let mut core = bound(RuntimeMode::Supervised);
        let seq = core.begin();
        if acked {
            core.update(&text("agent_thought_chunk", "Working"), NOW);
        }
        core.prompt_done(seq, Err(rpc_failure("Internal error", Some(details))), NOW);
        if acked {
            let out = events(&mut core);
            assert!(
                matches!(
                    settled(&out)[..],
                    [TurnOutcome::FailedBy {
                        cause: HarnessError::Failed { message },
                        ..
                    }] if message.contains(details)
                ),
                "{out:#?}"
            );
            assert_eq!(settled(&out)[0].unavailable(), None);
        } else {
            assert!(
                matches!(
                    core.state(seq),
                    TurnState::Refused(HarnessError::Failed { message }) if message.contains(details)
                ),
                "unacked refusal dropped details"
            );
        }
    }

    let mut acp_not_found = bound(RuntimeMode::Supervised);
    let seq = acp_not_found.begin();
    acp_not_found.update(&text("agent_thought_chunk", "Working"), NOW);
    acp_not_found.prompt_done(
        seq,
        Err(RpcError::Remote {
            method: "session/prompt".into(),
            code: Some(acp::RESOURCE_NOT_FOUND),
            message: "Resource not found: s1".into(),
            data: None,
        }),
        NOW,
    );
    let out = events(&mut acp_not_found);
    assert!(
        matches!(
            settled(&out)[..],
            [TurnOutcome::FailedBy {
                cause: HarnessError::Failed { message },
                ..
            }] if message.contains("Resource not found: s1")
        ),
        "{out:#?}"
    );
    assert_eq!(settled(&out)[0].unavailable(), None);
}

#[test]
fn a_generic_rpc_data_object_still_falls_back_to_the_pending_google_warning() {
    for data in [
        None,
        Some(json!({})),
        Some(json!({"details": ""})),
        Some(json!({"details": "   ", "requestId": "req-42"})),
        Some(json!({"requestId": "req-42", "code": 404})),
    ] {
        let mut core = bound(RuntimeMode::FullAccess);
        let seq = core.begin();
        core.update(&text("agent_message_chunk", NOT_FOUND_WARNING), NOW);
        core.prompt_done(
            seq,
            Err(RpcError::Remote {
                method: "session/prompt".into(),
                code: Some(-32603),
                message: "Internal error".into(),
                data: data.clone().map(Box::new),
            }),
            NOW,
        );
        let out = events(&mut core);
        assert_eq!(message_text(&out), "", "data={data:?}");
        assert!(
            matches!(
                settled(&out)[..],
                [TurnOutcome::FailedBy {
                    cause: HarnessError::Failed { message },
                    ..
                }] if message.contains("NOT_FOUND (code 404): Requested entity was not found.")
                    && !message.contains("req-42")
                    && !message.contains('{')
            ),
            "data={data:?}: {out:#?}"
        );
        assert_eq!(settled(&out)[0].unavailable(), None);
    }

    let mut with_detail = bound(RuntimeMode::FullAccess);
    let seq = with_detail.begin();
    with_detail.update(&text("agent_message_chunk", NOT_FOUND_WARNING), NOW);
    with_detail.prompt_done(
        seq,
        Err(RpcError::Remote {
            method: "session/prompt".into(),
            code: Some(-32603),
            message: "Internal error".into(),
            data: Some(Box::new(json!({
                "details": "Upstream detail",
                "requestId": "req-42"
            }))),
        }),
        NOW,
    );
    let out = events(&mut with_detail);
    assert!(
        matches!(
            settled(&out)[..],
            [TurnOutcome::FailedBy {
                cause: HarnessError::Failed { message },
                ..
            }] if message.contains("Upstream detail")
                && !message.contains("req-42")
                && !message.contains('{')
        ),
        "{out:#?}"
    );
}

#[test]
fn auto_mode_escalates_every_permission_request_and_ignores_auto_review_meta() {
    let workspace = tempfile::tempdir().expect("workspace");
    let inside = workspace.path().join("a.rs").to_string_lossy().into_owned();
    let mut core = bound_in(RuntimeMode::Auto, workspace.path());
    core.begin();
    let reply = core.permission(
        RpcId::Num(9),
        &json!({
            "sessionId": "s1",
            "toolCall": {
                "toolCallId": "call-auto",
                "title": "Edit a.rs",
                "kind": "edit",
                "locations": [{"path": inside}],
                "_meta": {"antigravity": {"autoReview": {"trigger": "risky"}}}
            },
            "options": [
                {"optionId": "yes", "name": "Allow", "kind": "allow_once"},
                {"optionId": "no", "name": "Deny", "kind": "reject_once"}
            ],
            "_meta": {"antigravity": {"autoReview": {"escalated": true}}}
        }),
    );
    assert_eq!(reply, PermissionReply::Asked);
    let out = events(&mut core);
    assert!(out.iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::ApprovalRequested { call_id, .. })
            if call_id.as_deref() == Some("call-auto")
    )));
}

#[test]
fn auto_mode_stops_the_turn_if_agy_leaves_auto_mid_turn() {
    let mut core = bound(RuntimeMode::Auto);
    core.config = SessionConfig::read(&json!({
        "configOptions": [{
            "id": "mode",
            "category": "mode",
            "type": "select",
            "currentValue": "auto",
            "options": [
                {"value": "default", "name": "Default"},
                {"value": "auto", "name": "Auto"}
            ]
        }]
    }));
    core.begin();
    assert!(core.stop_if_mode_unenforced(Instant::now()).is_none());
    core.update(
        &update("current_mode_update", json!({"currentModeId": "default"})),
        NOW,
    );
    assert!(core.stop_if_mode_unenforced(Instant::now()).is_some());
    let out = events(&mut core);
    assert!(out.iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::Error { message, .. })
            if message.contains("\"default\"") && message.contains("instead of Auto")
    )));
}
