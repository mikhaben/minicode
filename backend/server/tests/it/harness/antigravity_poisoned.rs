use std::time::Duration;

use minicode_protocol::sessions::{SessionsCreate, TurnState};
use serde_json::{Value, json};

use super::antigravity::{MODEL, scenario_path};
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
