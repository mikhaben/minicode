use super::*;

fn pi_lines(name: &str) -> Vec<serde_json::Value> {
    scenario_lines("pi", name)
}

pub(super) fn scenario_lines(harness: &str, name: &str) -> Vec<serde_json::Value> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/scenarios")
        .join(harness)
        .join(format!("{name}.jsonl"));
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn pi_response(command: &str, data: serde_json::Value) -> serde_json::Value {
    json!({"respond":{"type":"response","id":"$id","command":command,"success":true,"data":data}})
}

pub(super) async fn native_engine(
    native: Box<dyn Harness>,
    model: &str,
    lines: Vec<serde_json::Value>,
    clock: &ManualClock,
    count: Arc<std::sync::atomic::AtomicUsize>,
) -> (Engine, String) {
    let fixture = Fixture::new().await;
    let scenario = fixture.sandbox.root().join("native.jsonl");
    std::fs::write(
        &scenario,
        lines
            .iter()
            .map(serde_json::Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    let log = fixture.sandbox.root().join("native.log");
    let mut request = native_request(&fixture, &scenario, &log);
    request.env.0.insert(
        "MINICODE_TEST_PAUSE".into(),
        lines
            .iter()
            .filter_map(|line| line["pause"].as_str())
            .collect::<Vec<_>>()
            .join(",")
            .into(),
    );
    let harness = native.descriptor().id;
    let launcher = Arc::new(NativeLauncher {
        epoch: uuid::Uuid::now_v7().to_string(),
        request,
        native: Arc::from(native),
    });
    let started = start_with(
        &fixture,
        launcher,
        clock.clock(),
        Wiring {
            settled: vec![Arc::new(OutcomeProjection(count))],
            ..Wiring::default()
        },
    )
    .await;
    let engine = Engine {
        fixture,
        harness: ScriptedHarness::new(Vec::new()),
        fence: started.fence,
        clients: started.clients,
        paths: started.paths,
        module: started.module,
        organization: started.organization,
        workers: started.workers,
    };
    let id = engine.command(SessionsCreate::NAME, "create", json!({"projectId":engine.fixture.project.id,"harness":harness,"model":model,"runtimeMode":"supervised"})).await.unwrap().session_id;
    (engine, id)
}

#[tokio::test]
async fn claude_codex_and_opencode_native_compaction_keep_the_real_turn_open() {
    let session = "11111111-1111-4111-8111-111111111111";
    let claude = vec![
        json!({"expect_stdin":{"type":"control_request","request":{"subtype":"initialize"}}}),
        json!({"emit":{"type":"control_response","response":{"subtype":"success","request_id":"mc_1","response":{}}}}),
        json!({"expect_stdin":{"type":"user"}}),
        json!({"emit":{"type":"system","subtype":"init","session_id":session,"model":"claude-sonnet-5"}}),
        json!({"emit":{"type":"system","subtype":"session_state_changed","state":"running","session_id":session}}),
        json!({"emit":{"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"auto"},"session_id":session}}),
        json!({"emit":{"type":"assistant","session_id":session,"message":{"role":"assistant","id":"reply","content":[{"type":"text","text":"Continuing after compaction"}]}}}),
        json!({"pause":"compaction.native"}),
        json!({"emit":{"type":"result","subtype":"success","is_error":false,"session_id":session,"usage":{"input_tokens":5,"output_tokens":2}}}),
        json!({"emit":{"type":"system","subtype":"session_state_changed","state":"idle","session_id":session}}),
    ];
    let codex = vec![
        json!({"expect_stdin":{"method":"initialize"}}),
        json!({"respond":{"id":"$id","result":{}}}),
        json!({"expect_stdin":{"method":"initialized"}}),
        json!({"expect_stdin":{"method":"thread/start"}}),
        json!({"respond":{"id":"$id","result":{"thread":{"id":"thr_1"}}}}),
        json!({"expect_stdin":{"method":"turn/start"}}),
        json!({"respond":{"id":"$id","result":{"turn":{"id":"turn_1","status":"inProgress"}}}}),
        json!({"emit":{"method":"item/completed","params":{"threadId":"thr_1","turnId":"turn_1","item":{"id":"compact","type":"contextCompaction"}}}}),
        json!({"emit":{"method":"thread/compacted","params":{"threadId":"thr_1","turnId":"turn_1"}}}),
        json!({"emit":{"method":"item/completed","params":{"threadId":"thr_1","turnId":"turn_1","item":{"id":"reply","type":"agentMessage","text":"Continuing after compaction"}}}}),
        json!({"pause":"compaction.native"}),
        json!({"emit":{"method":"turn/completed","params":{"threadId":"thr_1","turn":{"id":"turn_1","status":"completed"}}}}),
    ];
    let mut opencode = scenario_lines("opencode", "daemon-turn")
        .into_iter()
        .take(18)
        .collect::<Vec<_>>();
    opencode.extend([
        json!({"expect_http":{"method":"POST","path":"/api/session/fixture_open/prompt","auth":{"basic_user":"opencode","password_env":"OPENCODE_SERVER_PASSWORD"},"body":{"text":"hello","files":[]}}}),
        json!({"http_respond":{"status":200,"body":{"data":{"id":"prompt"}}}}),
        json!({"sse_emit":{"id":"evt","type":"session.execution.started","data":{"sessionID":"fixture_open"}}}),
        json!({"sse_emit":{"id":"evt","type":"session.compaction.ended","data":{"sessionID":"fixture_open","reason":"auto"}}}),
        json!({"sse_emit":{"id":"evt","type":"session.text.ended","data":{"sessionID":"fixture_open","assistantMessageID":"reply","ordinal":0,"text":"Continuing after compaction"}}}),
        json!({"pause":"compaction.native"}),
        json!({"sse_emit":{"id":"evt","type":"session.execution.succeeded","data":{"sessionID":"fixture_open"}}}),
    ]);
    for (native, model, lines) in [
        (
            minicode_integrations::claude::harness(),
            "claude:sonnet-5",
            claude,
        ),
        (
            minicode_integrations::codex::harness(),
            "codex:gpt-5.6",
            codex,
        ),
        (
            minicode_integrations::opencode::harness(),
            "opencode:openai/fixture-model",
            opencode,
        ),
    ] {
        let clock = ManualClock::new(START);
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (engine, id) = native_engine(native, model, lines, &clock, count.clone()).await;
        engine.send(&id, "first", "hello").await.unwrap();
        native_paused(&engine, "compaction.native").await;
        engine.until(&id, "real output after native compaction", |value| value.session.blocks.iter().any(|block| matches!(&**block, Block::Assistant(reply) if reply.text.contains("Continuing after compaction")))).await;
        run::<minicode_protocol::sessions::SessionsQueue>(
            &engine,
            "queued",
            &id,
            json!({"text":"Queued work","followUp":"queue"}),
        )
        .await
        .unwrap();
        let current = engine.fixture.find(&id).await.unwrap();
        assert_eq!(current.status, SessionStatus::Running, "{model}");
        assert_eq!(current.session.queued_messages.len(), 1, "{model}");
        assert_eq!(
            count.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "{model}"
        );
        assert!(!unseen(
            &engine
                .module
                .api()
                .summary_any_app(&SessionId(id.clone()))
                .await
                .unwrap()
                .unwrap()
        ));
        run::<minicode_protocol::sessions::SessionsQueueRemove>(
            &engine,
            "remove",
            &id,
            json!({"queueId":"queued"}),
        )
        .await
        .unwrap();
        native_release(&engine, "compaction.native");
        engine
            .until(&id, "one real completion", |value| {
                value.status == SessionStatus::Idle
            })
            .await;
        barrier(&engine).await;
        assert_eq!(
            count.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "{model}"
        );
        engine.stop().await;
    }
}

#[tokio::test]
async fn native_threshold_retry_and_detached_compaction_do_not_finish_or_drain_early() {
    let clock = ManualClock::new(START);
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut lines = pi_lines("turn").into_iter().take(2).collect::<Vec<_>>();
    lines.extend([
        json!({"expect_stdin":{"type":"prompt"}}),
        pi_response("prompt", json!({"disposition":"started"})),
        json!({"emit":{"type":"agent_start"}}),
        json!({"emit":{"type":"message_end","message":{"role":"assistant","content":[],"stopReason":"error","errorMessage":"Context overflow"}}}),
        json!({"emit":{"type":"agent_end","willRetry":true}}),
        json!({"emit":{"type":"auto_retry_start","attempt":1,"maxAttempts":3}}),
        json!({"emit":{"type":"compaction_start","reason":"threshold"}}),
        json!({"pause":"compaction.retry"}),
        json!({"emit":{"type":"compaction_end","willRetry":true,"result":{"estimatedTokensAfter":123}}}),
        json!({"emit":{"type":"auto_retry_end","success":true}}),
        json!({"emit":{"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"Recovered"}],"stopReason":"stop"}}}),
        json!({"emit":{"type":"agent_settled"}}),
        json!({"expect_stdin":{"type":"get_state"}}),
        pi_response("get_state", json!({"isStreaming":false,"isCompacting":true,"pendingMessageCount":0})),
        json!({"emit":{"type":"compaction_start","reason":"threshold"}}),
        json!({"pause":"compaction.detached"}),
        json!({"emit":{"type":"compaction_end","willRetry":false,"result":{}}}),
        json!({"expect_stdin":{"type":"get_state"}}),
        pi_response("get_state", json!({"isStreaming":false,"isCompacting":false,"pendingMessageCount":0})),
        json!({"expect_stdin":{"type":"get_session_stats"}}),
        pi_response("get_session_stats", json!({})),
        json!({"expect_stdin":{"type":"prompt","message":"Queued work"}}),
        pi_response("prompt", json!({"disposition":"started"})),
        json!({"emit":{"type":"agent_start"}}),
        json!({"pause":"compaction.queued"}),
    ]);
    lines.extend(pi_lines("turn").into_iter().skip(5));
    let (engine, id) = native_engine(
        minicode_integrations::pi::harness(),
        "pi:anthropic/claude-sonnet-5",
        lines,
        &clock,
        count.clone(),
    )
    .await;
    engine
        .send(&id, "first", "Work through overflow")
        .await
        .unwrap();
    native_paused(&engine, "compaction.retry").await;
    run::<minicode_protocol::sessions::SessionsQueue>(
        &engine,
        "queued",
        &id,
        json!({"text":"Queued work","followUp":"queue"}),
    )
    .await
    .unwrap();
    for point in ["compaction.retry", "compaction.detached"] {
        native_paused(&engine, point).await;
        let value = engine.fixture.find(&id).await.unwrap();
        assert_eq!(value.status, SessionStatus::Running);
        assert_eq!(value.session.queued_messages.len(), 1);
        let summary = engine
            .module
            .api()
            .summary_any_app(&SessionId(id.clone()))
            .await
            .unwrap()
            .unwrap();
        assert!(!unseen(&summary));
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 0);
        native_release(&engine, point);
    }
    native_paused(&engine, "compaction.queued").await;
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(
        engine
            .fixture
            .find(&id)
            .await
            .unwrap()
            .session
            .queued_messages
            .is_empty()
    );
    native_release(&engine, "compaction.queued");
    engine
        .until(&id, "the queued real response completes", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    barrier(&engine).await;
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 2);
    engine.stop().await;
}

#[tokio::test]
async fn old_native_compaction_end_does_not_settle_a_new_user_turn() {
    use minicode_sessions::metadata::SessionPatch;
    for ending in [
        json!({"type":"compaction_end","aborted":false,"result":{"estimatedTokensAfter":123}}),
        json!({"type":"compaction_end","aborted":true}),
        json!({"type":"compaction_end","error":"Compaction failed"}),
    ] {
        let clock = ManualClock::new(START);
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut lines = pi_lines("turn");
        lines.extend([
            json!({"pause":"compaction.before-old"}),
            json!({"emit":{"type":"compaction_start","reason":"idle"}}),
            json!({"pause":"compaction.old"}),
            json!({"expect_stdin":{"type":"prompt"}}),
            pi_response("prompt", json!({"disposition":"started"})),
            json!({"emit":{"type":"agent_start"}}),
            json!({"emit":ending}),
            json!({"emit":{"type":"message_update","assistantMessageEvent":{"type":"text_delta","delta":"New turn still working"}}}),
            json!({"pause":"compaction.new"}),
        ]);
        lines.extend(pi_lines("turn").into_iter().skip(7));
        let (engine, id) = native_engine(
            minicode_integrations::pi::harness(),
            "pi:anthropic/claude-sonnet-5",
            lines,
            &clock,
            count.clone(),
        )
        .await;
        engine.send(&id, "first", "First").await.unwrap();
        native_paused(&engine, "compaction.before-old").await;
        engine
            .until(&id, "first real completion", |value| {
                value.status == SessionStatus::Idle
            })
            .await;
        native_release(&engine, "compaction.before-old");
        native_paused(&engine, "compaction.old").await;
        let key = SessionId(id.clone());
        let before = engine
            .module
            .api()
            .update_session(
                AppId::MINICODE,
                &key,
                SessionPatch {
                    seen_at: Some(START),
                    ..SessionPatch::default()
                },
            )
            .await
            .unwrap();
        clock.set_ms(START + 1);
        barrier(&engine).await;
        unchanged_list_state(
            &before,
            &engine
                .module
                .api()
                .summary_any_app(&key)
                .await
                .unwrap()
                .unwrap(),
        );
        native_release(&engine, "compaction.old");
        engine.send(&id, "new", "New real turn").await.unwrap();
        native_paused(&engine, "compaction.new").await;
        engine.until(&id, "new turn output after the old compaction ended", |value| value.session.blocks.iter().any(|block| matches!(&**block, Block::Assistant(reply) if reply.text.contains("New turn still working")))).await;
        let running = engine
            .module
            .api()
            .summary_any_app(&key)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(running.status, SessionStatus::Running);
        assert_ne!(running.run_id, before.run_id);
        assert_eq!(running.seen_at, before.seen_at);
        assert!(!unseen(&running));
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
        native_release(&engine, "compaction.new");
        engine
            .until(&id, "new real turn completes normally", |value| {
                value.status == SessionStatus::Idle
            })
            .await;
        barrier(&engine).await;
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert!(unseen(
            &engine
                .module
                .api()
                .summary_any_app(&key)
                .await
                .unwrap()
                .unwrap()
        ));
        engine.stop().await;
    }
}
