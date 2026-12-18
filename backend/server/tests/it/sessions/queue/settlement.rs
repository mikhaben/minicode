use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn codex_queue_waits_for_the_whole_tool_turn() {
    queue_waits_for_settlement("codex", false, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pi_queue_waits_for_the_whole_tool_turn() {
    queue_waits_for_settlement("pi", false, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn opencode_queue_waits_for_the_whole_tool_turn() {
    queue_waits_for_settlement("opencode", false, false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_queue_waits_through_nonterminal_phases() {
    for phase in 0..4 {
        queue_waits_through_nonterminal_phase("claude", phase).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn codex_queue_waits_through_nonterminal_phases() {
    for phase in 0..4 {
        queue_waits_through_nonterminal_phase("codex", phase).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn opencode_queue_waits_through_nonterminal_phases() {
    for phase in 0..4 {
        queue_waits_through_nonterminal_phase("opencode", phase).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn pi_queue_waits_through_nonterminal_phases() {
    for phase in 0..4 {
        queue_waits_through_nonterminal_phase("pi", phase).await;
    }
}

async fn queue_waits_through_nonterminal_phase(harness: &str, phase_index: usize) {
    let (mut steps, finish, next, model) = queue_turn(harness);
    let phases: Vec<(Vec<Value>, Vec<Value>)> = match harness {
        "claude" => {
            let question =
                scenario_steps(include_str!("../../../scenarios/claude/14-question.jsonl"));
            vec![
                (
                    vec![question[6].clone()],
                    vec![
                        json!({"expect_stdin":{"type":"control_response","response":{"request_id":"q_1"}}}),
                    ],
                ),
                (
                    vec![
                        json!({"emit":{"type":"system","subtype":"status","message":"Retrying in 5s (attempt 2)"}}),
                    ],
                    vec![],
                ),
                (
                    vec![
                        json!({"emit":{"type":"system","subtype":"status","status":"compacting"}}),
                    ],
                    vec![],
                ),
                (
                    vec![
                        finish[1].clone(),
                        json!({"emit":{"type":"stream_event","event":{"type":"message_start","message":{"id":"late"}}}}),
                    ],
                    vec![],
                ),
            ]
        }
        "codex" => {
            let question = scenario_steps(include_str!("../../../scenarios/codex/question.jsonl"));
            vec![
                (vec![question[9].clone()], vec![question[10].clone()]),
                (
                    vec![
                        json!({"emit":{"method":"error","params":{"threadId":"thr_1","turnId":"turn_1","willRetry":true,"error":{"message":"Retrying"}}}}),
                    ],
                    vec![],
                ),
                (
                    vec![
                        json!({"emit":{"method":"item/started","params":{"threadId":"thr_1","turnId":"turn_1","item":{"id":"compact","type":"contextCompaction"}}}}),
                    ],
                    vec![
                        json!({"emit":{"method":"item/completed","params":{"threadId":"thr_1","turnId":"turn_1","item":{"id":"compact","type":"contextCompaction"}}}}),
                    ],
                ),
                (
                    vec![
                        json!({"emit":{"method":"item/started","params":{"threadId":"thr_1","turnId":"turn_1","item":{"id":"late","type":"agentMessage","text":""}}}}),
                    ],
                    vec![],
                ),
            ]
        }
        "opencode" => vec![
            (
                vec![
                    json!({"sse_emit":{"id":"evt","type":"form.created","data":{"form":{"id":"question","sessionID":"fixture_open","fields":[{"key":"q","type":"string","title":"Continue?"}]}}}}),
                ],
                vec![
                    json!({"expect_http":{"method":"DELETE","path":"/api/session/fixture_open/form/question","auth":{"basic_user":"opencode","password_env":"OPENCODE_SERVER_PASSWORD"}}}),
                    json!({"http_respond":{"status":200,"body":{"data":true}}}),
                ],
            ),
            (
                vec![
                    json!({"sse_emit":{"id":"evt","type":"session.retry.scheduled","data":{"sessionID":"fixture_open","attempt":2,"error":{"message":"Retrying"}}}}),
                ],
                vec![],
            ),
            (
                vec![
                    json!({"sse_emit":{"id":"evt","type":"session.compaction.started","data":{"sessionID":"fixture_open"}}}),
                ],
                vec![
                    json!({"sse_emit":{"id":"evt","type":"session.compaction.ended","data":{"sessionID":"fixture_open"}}}),
                ],
            ),
            (
                vec![
                    json!({"sse_emit":{"id":"evt","type":"session.step.started","data":{"sessionID":"fixture_open","assistantMessageID":"late"}}}),
                ],
                vec![],
            ),
        ],
        "pi" => vec![
            (
                vec![
                    json!({"emit":{"type":"extension_ui_request","id":"question","method":"input","title":"Continue?"}}),
                ],
                vec![
                    json!({"expect_stdin":{"type":"extension_ui_response","id":"question","cancelled":true}}),
                ],
            ),
            (
                vec![
                    json!({"emit":{"type":"agent_end","willRetry":true}}),
                    json!({"emit":{"type":"auto_retry_start","attempt":1,"maxAttempts":3}}),
                ],
                vec![json!({"emit":{"type":"auto_retry_end","success":true}})],
            ),
            (
                vec![json!({"emit":{"type":"compaction_start","reason":"threshold"}})],
                vec![json!({"emit":{"type":"compaction_end","reason":"threshold","result":{}}})],
            ),
            (
                vec![
                    json!({"emit":{"type":"agent_settled"}}),
                    json!({"expect_stdin":{"type":"get_state"}}),
                    json!({"respond":{"type":"response","id":"$id","command":"get_state","success":true,"data":{"sessionId":"pi-s1","isStreaming":true,"isCompacting":false,"pendingMessageCount":0}}}),
                ],
                vec![],
            ),
        ],
        _ => unreachable!(),
    };
    let (enter, leave) = phases.into_iter().nth(phase_index).unwrap();
    let marker = format!("phase-{phase_index}");
    steps.extend(enter);
    if phase_index == 3 || (phase_index == 2 && matches!(harness, "codex" | "opencode")) {
        steps.push(match harness {
            "claude" => json!({"emit":{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":marker}}}}),
            "codex" => json!({"emit":{"method":"item/agentMessage/delta","params":{"threadId":"thr_1","turnId":"turn_1","itemId":"late","delta":marker}}}),
            "opencode" => json!({"sse_emit":{"id":"evt","type":"session.text.delta","data":{"sessionID":"fixture_open","assistantMessageID":"late","ordinal":0,"delta":marker}}}),
            "pi" => json!({"emit":{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":marker}}}),
            _ => unreachable!(),
        });
    }
    steps.push(json!({"pause":format!("queue.phase.{phase_index}")}));
    steps.extend(leave);
    steps.extend(finish);
    steps.extend(next);
    let fake = crate::support::fake::Fake::new(harness, &[]);
    std::fs::write(
        fake.scenario_path(1),
        steps
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    minicode_testkit::scenario::load(&fake.scenario_path(1)).unwrap();
    let flow = Flow::with_fake(
        fake,
        &[
            (
                "MINICODE_TEST_PAUSE",
                "queue.phase.0,queue.phase.1,queue.phase.2,queue.phase.3",
            ),
            ("MINICODE_FAKE_VERSION_OPENCODE", "opencode 2.0.32"),
        ],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = command::<minicode_protocol::sessions::SessionsCreate>(
        &client,
        "create",
        json!({"projectId":project.id,"harness":harness,"model":model,"runtimeMode":"supervised"}),
    )
    .await
    .unwrap()
    .session_id;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "first", &session, "hello").await.unwrap();
    let pause = flow.daemon.sandbox().root().join("pause");
    let original_run = follower
        .until("active turn", |v| v.session.busy)
        .await
        .run_id
        .clone();
    let phase = follower
        .until(&marker, |v| match phase_index {
            0 => v.session.pending_question.is_some(),
            1 if matches!(harness, "codex" | "opencode") => v.session.provider_retry.is_some(),
            1 => texts(v, "system")
                .iter()
                .any(|s| s.to_lowercase().contains("retry")),
            2 if matches!(harness, "claude" | "pi") => {
                texts(v, "system").iter().any(|s| s.contains("Compacting"))
            }
            _ => texts(v, "assistant")
                .iter()
                .any(|text| text.contains(&marker)),
        })
        .await
        .clone();
    crate::support::daemon::wait_for_file(
        &pause.join(format!("queue.phase.{phase_index}.reached")),
    );
    if phase_index == 0 {
        assert!(phase.session.pending_question.is_some());
    }
    if phase_index == 1 {
        if matches!(harness, "codex" | "opencode") {
            assert!(phase.session.provider_retry.is_some());
        } else {
            assert!(
                texts(&phase, "system")
                    .iter()
                    .any(|s| s.to_lowercase().contains("retry"))
            );
        }
    }
    if phase_index == 2 && matches!(harness, "claude" | "pi") {
        assert!(
            texts(&phase, "system")
                .iter()
                .any(|s| s.contains("Compacting"))
        );
    }
    assert!(phase.session.busy, "{harness} {marker}");
    assert_eq!(phase.run_id, original_run);
    let before = flow.fake.log();
    command::<SessionsQueue>(
        &client,
        &marker,
        json!({"sessionId":session,"text":"hello","followUp":"queue"}),
    )
    .await
    .unwrap();
    let row = json!({"sessionId":session,"queueId":marker});
    command::<SessionsQueueHold>(&client, "hold", row.clone())
        .await
        .unwrap();
    let waiting = Follower::new(&client, &session).await.value;
    assert_eq!(waiting.session.queued_messages.len(), 1);
    assert_eq!(users(&waiting), ["hello"]);
    assert_eq!(flow.fake.log(), before);
    command::<SessionsQueueRelease>(&client, "release", row)
        .await
        .unwrap();
    std::fs::write(
        pause.join(format!("queue.phase.{phase_index}.release")),
        b"",
    )
    .unwrap();
    if phase_index == 0 {
        command::<SessionsAnswer>(&client, "answer", json!({"sessionId":session,"runId":original_run,"requestId":phase.session.pending_question.unwrap().request_id,"reply":{"kind":"skipped"}})).await.unwrap();
    }
    let done = follower
        .until("phase follow-up settled", |v| {
            idle(v) && users(v).len() == 2
        })
        .await;
    assert!(queued(done).is_empty());
    assert_eq!(
        user_ids(done),
        [
            "first".to_owned(),
            drain_id(&session, &format!("phase-{phase_index}"))
        ]
    );
    assert!(stdin(&flow.fake.log()).iter().all(|line| {
        line["priority"].is_null()
            && line["streamingBehavior"].is_null()
            && line["method"] != "turn/steer"
            && line["method"] != "turn/interrupt"
            && line.pointer("/request/subtype") != Some(&json!("interrupt"))
    }));
    assert!(flow.fake.log().iter().all(|record| match record {
        minicode_testkit::scenario::FakeLogRecord::Http { http, .. } =>
            http.body["delivery"] != "steer" && !http.path.ends_with("/interrupt"),
        _ => true,
    }));
}
