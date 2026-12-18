use minicode_protocol::sessions::{Block, SessionStatus, SessionsCreate};
use serde_json::json;

use crate::flow::{Flow, Follower, command, send};
use crate::support::fake::Fake;

#[tokio::test(flavor = "multi_thread")]
async fn a_model_no_catalog_lists_yet_reaches_the_harness_as_saved() {
    let fake = Fake::new("opencode", &["opencode/daemon-turn.jsonl"]);
    let flow = Flow::with_fake(
        fake,
        &[("MINICODE_FAKE_VERSION_OPENCODE", "opencode 2.0.22")],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let params = json!({ "projectId": project.id, "harness": "opencode",
        "model": "opencode:openai/fixture-model", "runtimeMode": "supervised" });
    let session = command::<SessionsCreate>(&client, "create-1", params)
        .await
        .unwrap()
        .session_id;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "send-1", &session, "hello").await.unwrap();
    let settled = follower
        .until("the turn to end", |value| {
            value.status == SessionStatus::Idle
                && value
                    .session
                    .blocks
                    .iter()
                    .any(|block| matches!(&**block, Block::Assistant(_) | Block::System(_)))
        })
        .await;
    let ended: Vec<String> = settled
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::Assistant(assistant) => Some(format!("assistant: {}", assistant.text)),
            Block::System(system) => Some(format!("system: {}", system.text)),
            _ => None,
        })
        .collect();
    assert_eq!(ended, ["assistant: Headless OpenCode completed"]);
}
