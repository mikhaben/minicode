use std::time::Duration;

use minicode_harness::api::{Admission, HarnessEvent, HarnessSignal, TurnOutcome};
use minicode_protocol::sessions::{RuntimeMode, SessionsCreate, TurnState};
use serde_json::{Value, json};

use super::antigravity::{Lab, MODEL, Run, scenario_path};
use super::{events, model_config, settled};
use crate::flow::{Flow, Follower, command, idle, send, texts};
use crate::support::fake::{Fake, stdin};

fn base_init() -> Vec<Value> {
    let all: Vec<Value> = std::fs::read_to_string(scenario_path("01-plain-turn"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    all[..3].to_vec()
}

fn config_options() -> Value {
    json!([
        {"id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": MODEL, "options": [{"value": MODEL, "name": "Gemini 3.5 Pro"}]},
        {"id": "thinking", "name": "Thinking level", "category": "thought_level", "type": "select", "currentValue": "medium", "options": [{"value": "low", "name": "Low"}, {"value": "medium", "name": "Medium"}, {"value": "high", "name": "High"}]},
        {"id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": "default", "options": [{"value": "default", "name": "Default"}, {"value": "accept-edits", "name": "Accept edits"}, {"value": "auto", "name": "Auto"}]}
    ])
}

fn install(fake: &Fake, start: usize, steps: impl IntoIterator<Item = Value>) {
    let text: String = steps.into_iter().map(|step| format!("{step}\n")).collect();
    std::fs::write(fake.scenario_path(start), text).unwrap();
}

async fn create(flow: &Flow, client: &crate::support::daemon::TestClient) -> String {
    let project = flow.open_project(client).await;
    command::<SessionsCreate>(
        client,
        "create",
        json!({"projectId": project.id, "harness": "antigravity", "model": MODEL, "runtimeMode": "full-access"}),
    )
    .await
    .unwrap()
    .session_id
}

#[tokio::test(flavor = "multi_thread")]
async fn poisoned_conversation_reopens_fresh_with_handoff_even_when_agy_still_resumes_old_id() {
    let fake = Fake::new("agy", &[]).with_catalog("antigravity/11-catalog.jsonl");
    let mut first = base_init();
    first.extend([
        json!({"expect_stdin": {"method": "session/new"}}),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"sessionId": "agy_1", "configOptions": config_options()}}}),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_1"}}}),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_1", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Noted secret 42."}}}}}),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"stopReason": "end_turn"}}}),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_1"}}}),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_1", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "\u{26a0} INVALID_ARGUMENT (code 400): Corrupted thought signature"}}}}}),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_1", "update": {"sessionUpdate": "usage_update", "used": 1200, "size": 1048576}}}}),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"stopReason": "end_turn"}}}),
        json!({"read_stdin_lines": 1}),
    ]);
    install(&fake, 1, first);

    let mut second = base_init();
    second.extend([
        json!({"expect_stdin": {"jsonrpc": "2.0"}}),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"sessionId": "agy_2", "configOptions": config_options()}}}),
        json!({"expect_stdin": {"method": "session/prompt"}}),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_2", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Recovered: 42."}}}}}),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"stopReason": "end_turn"}}}),
    ]);
    install(&fake, 2, second);

    let flow = Flow::with_fake(fake, &[]);
    let client = flow.daemon.connect().await;
    let id = create(&flow, &client).await;
    let mut follower = Follower::new(&client, &id).await;

    send(&client, "t1", &id, "Remember secret 42")
        .await
        .unwrap();
    follower
        .until("turn 1 settled", |value| {
            idle(value) && texts(value, "assistant") == ["Noted secret 42."]
        })
        .await;

    send(&client, "t2", &id, "What was the secret?")
        .await
        .unwrap();
    let recovered = match tokio::time::timeout(
        Duration::from_secs(8),
        follower.until("turn 2 recovered on fresh session", |value| {
            idle(value) && texts(value, "assistant").len() >= 2
        }),
    )
    .await
    {
        Ok(value) => value.clone(),
        Err(_) => panic!(
            "timed out waiting for fresh recovery; starts={} status={:?} blocks={:#?} frames={:#?}",
            flow.fake.starts().len(),
            follower.value.status,
            follower.value.session.blocks,
            stdin(&flow.fake.log())
        ),
    };
    assert_eq!(
        texts(&recovered, "assistant"),
        ["Noted secret 42.", "Recovered: 42."]
    );
    assert_eq!(flow.fake.starts().len(), 2);

    let frames = stdin(&flow.fake.log());
    assert!(
        !frames
            .iter()
            .any(|frame| frame["method"] == "session/resume"),
        "poisoned conversation id must not be passed to session/resume: {frames:#?}"
    );
    let fresh_prompts: Vec<&Value> = frames
        .iter()
        .filter(|frame| {
            frame["method"] == "session/prompt" && frame["params"]["sessionId"] == "agy_2"
        })
        .collect();
    assert_eq!(fresh_prompts.len(), 1, "{frames:#?}");
    assert!(
        fresh_prompts[0].to_string().contains("Noted secret 42."),
        "fresh retry prompt must carry conversation handoff: {}",
        fresh_prompts[0]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn second_poisoning_in_same_turn_does_not_loop() {
    let fake = Fake::new("agy", &[]).with_catalog("antigravity/11-catalog.jsonl");
    let mut first = base_init();
    first.extend([
        json!({"expect_stdin": {"method": "session/new"}}),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"sessionId": "agy_1", "configOptions": config_options()}}}),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_1"}}}),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_1", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Turn one."}}}}}),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"stopReason": "end_turn"}}}),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_1"}}}),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_1", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "\u{26a0} INVALID_ARGUMENT (code 400): Corrupted thought signature"}}}}}),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"stopReason": "end_turn"}}}),
        json!({"read_stdin_lines": 1}),
    ]);
    install(&fake, 1, first);

    let mut second = base_init();
    second.extend([
        json!({"expect_stdin": {"jsonrpc": "2.0"}}),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"sessionId": "agy_2", "configOptions": config_options()}}}),
        json!({"expect_stdin": {"method": "session/prompt"}}),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_2", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "\u{26a0} INVALID_ARGUMENT (code 400): Corrupted thought signature"}}}}}),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"stopReason": "end_turn"}}}),
        json!({"read_stdin_lines": 1}),
    ]);
    install(&fake, 2, second);

    let flow = Flow::with_fake(fake, &[]);
    let client = flow.daemon.connect().await;
    let id = create(&flow, &client).await;
    let mut follower = Follower::new(&client, &id).await;

    send(&client, "t1", &id, "First").await.unwrap();
    follower
        .until("turn 1 settled", |value| {
            idle(value) && texts(value, "assistant") == ["Turn one."]
        })
        .await;

    send(&client, "t2", &id, "Second").await.unwrap();
    let failed = match tokio::time::timeout(
        Duration::from_secs(8),
        follower.until("turn 2 failed without looping", |value| {
            idle(value)
                && value.session.blocks.iter().any(|block| {
                    matches!(
                        block.as_ref(),
                        minicode_protocol::sessions::Block::User(user)
                            if user.id == "t2" && user.turn.as_ref().is_some_and(|t| t.state == TurnState::Failed)
                    )
                })
        }),
    )
    .await
    {
        Ok(value) => value.clone(),
        Err(_) => panic!(
            "timed out waiting for turn 2 failure; starts={} status={:?} blocks={:#?} frames={:#?}",
            flow.fake.starts().len(),
            follower.value.status,
            follower.value.session.blocks,
            stdin(&flow.fake.log())
        ),
    };
    assert_eq!(flow.fake.starts().len(), 2, "must not retry more than once");
    assert!(
        texts(&failed, "system")
            .iter()
            .any(|text| text.contains("Corrupted thought signature")),
        "{:?}",
        texts(&failed, "system")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn mid_turn_poisoning_remembers_id_and_reopens_fresh_on_next_turn() {
    let fake = Fake::new("agy", &[]).with_catalog("antigravity/11-catalog.jsonl");
    let mut first = base_init();
    first.extend([
        json!({"expect_stdin": {"method": "session/new"}}),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"sessionId": "agy_1", "configOptions": config_options()}}}),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_1"}}}),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_1", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Turn one."}}}}}),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"stopReason": "end_turn"}}}),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_1"}}}),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_1", "update": {"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "Thinking..."}}}}}),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_1", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "\u{26a0} INVALID_ARGUMENT (code 400): Corrupted thought signature"}}}}}),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"stopReason": "end_turn"}}}),
    ]);
    install(&fake, 1, first);

    let mut second = base_init();
    second.extend([
        json!({"expect_stdin": {"jsonrpc": "2.0"}}),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"sessionId": "agy_2", "configOptions": config_options()}}}),
        json!({"expect_stdin": {"method": "session/prompt"}}),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_2", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Fresh after mid-turn poison."}}}}}),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"stopReason": "end_turn"}}}),
    ]);
    install(&fake, 2, second);

    let flow = Flow::with_fake(fake, &[]);
    let client = flow.daemon.connect().await;
    let id = create(&flow, &client).await;
    let mut follower = Follower::new(&client, &id).await;

    send(&client, "t1", &id, "First").await.unwrap();
    follower
        .until("turn 1 settled", |value| {
            idle(value) && texts(value, "assistant") == ["Turn one."]
        })
        .await;

    send(&client, "t2", &id, "Second").await.unwrap();
    follower
        .until("turn 2 failed mid-turn", |value| {
            idle(value)
                && value.session.blocks.iter().any(|block| {
                    matches!(
                        block.as_ref(),
                        minicode_protocol::sessions::Block::User(user)
                            if user.id == "t2" && user.turn.as_ref().is_some_and(|t| t.state == TurnState::Failed)
                    )
                })
        })
        .await;

    send(&client, "t3", &id, "Third").await.unwrap();
    let recovered = follower
        .until("turn 3 recovered fresh", |value| {
            idle(value)
                && texts(value, "assistant")
                    .iter()
                    .any(|text| text == "Fresh after mid-turn poison.")
        })
        .await
        .clone();
    assert!(
        texts(&recovered, "assistant")
            .iter()
            .any(|text| text == "Fresh after mid-turn poison.")
    );
    let frames = stdin(&flow.fake.log());
    assert!(
        !frames
            .iter()
            .any(|frame| frame["method"] == "session/resume"),
        "mid-turn poisoned id must not be resumed: {frames:#?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn idle_interrupt_work_none_stops_daemon_without_cancelling_a_running_turn() {
    let lab = Lab::new();
    let scenario = lab.path("idle-stop-race.jsonl");
    let mut steps = base_init();
    steps.extend([
        json!({"expect_stdin": {"method": "session/new"}}),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"sessionId": "agy_1", "configOptions": config_options()}}}),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_1"}}}),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_1", "update": {"sessionUpdate": "tool_call", "toolCallId": "call_daemon", "title": "python3 -m http.server 8742", "kind": "execute", "status": "in_progress", "rawInput": {"CommandLine": "python3 -m http.server 8742", "IsDaemon": true, "WaitMsBeforeAsync": 500}}}}}),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_1", "update": {"sessionUpdate": "tool_call_update", "toolCallId": "call_daemon", "status": "completed", "content": [{"type": "content", "content": {"type": "text", "text": "Tool is running as a background task with task id: agy_1/task-9"}}]}}}}) ,
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"stopReason": "end_turn"}}}),
        json!({"expect_stdin": {"id": 4, "method": "session/prompt", "params": {"sessionId": "agy_1"}}}),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_1", "update": {"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "Working..."}}}}}),
        json!({"pause": "antigravity.foreground_hold"}),
        json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_1", "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Done."}}}}}),
        json!({"respond": {"jsonrpc": "2.0", "id": 4, "result": {"stopReason": "end_turn"}}}),
        json!({"expect_stdin": {"method": "session/cancel", "params": {"sessionId": "agy_1"}}}),
    ]);
    let text: String = steps.into_iter().map(|s| format!("{s}\n")).collect();
    std::fs::write(&scenario, text).unwrap();

    let mut config = model_config(MODEL);
    config.runtime_mode = RuntimeMode::FullAccess;
    let mut req = lab.request_at("idle-stop", &scenario, config);
    req.env.0.insert(
        "MINICODE_TEST_PAUSE".into(),
        "antigravity.foreground_hold".into(),
    );
    let mut run = Run::open(req).await.expect("open");

    assert_eq!(run.turn("Start server").await, Admission::Accepted);
    assert_eq!(settled(&run.settled().await), [&TurnOutcome::Completed]);

    assert_eq!(run.turn("Second turn").await, Admission::Accepted);
    let pause_dir = lab.sandbox.root().join("pause");
    crate::support::daemon::wait_for_file(&pause_dir.join("antigravity.foreground_hold.reached"));

    run.session
        .interrupt_work(None)
        .await
        .expect("idle interrupt while busy is no-op");
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !lab.stdin("idle-stop")
            .iter()
            .any(|frame| frame["method"] == "session/cancel"),
        "interrupt_work(None) must never cancel an active foreground turn"
    );

    std::fs::write(pause_dir.join("antigravity.foreground_hold.release"), "").unwrap();
    let after_second = run.until(|signals| settled(signals).len() == 2).await;
    assert_eq!(
        settled(&after_second),
        [&TurnOutcome::Completed, &TurnOutcome::Completed]
    );

    run.session
        .interrupt_work(None)
        .await
        .expect("idle stop reaches daemon");
    let stopped = run
        .until(|signals| {
            events(signals).iter().any(|event| {
                matches!(
                    event,
                    HarnessEvent::ToolUpdated {
                        call_id,
                        status: Some(status),
                        ..
                    } if call_id == "call_daemon" && status == "cancelled"
                )
            })
        })
        .await;
    assert!(
        stopped.iter().any(|signal| matches!(
            signal,
            HarnessSignal::ExecutionState {
                running,
                known: true,
                ..
            } if running.is_empty()
        )),
        "{stopped:#?}"
    );
    assert!(
        lab.stdin("idle-stop")
            .iter()
            .any(|frame| frame["method"] == "session/cancel"),
        "idle Stop must send session/cancel to agy"
    );
    run.close().await;
}
