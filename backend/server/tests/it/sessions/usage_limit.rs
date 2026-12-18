use crate::flow::{Flow, Follower, command, create};
use crate::sessions::scripts::continues;
use crate::support::fake::Fake;
use minicode_protocol::sessions::{
    Block, LatestTurn, SessionStatus, SessionsCreate, SessionsSend, SessionsUsageLimitUpdate,
    TurnState,
};
use serde_json::json;

const PAST_RESET_MS: i64 = 1_000_000_000_000;

fn turns(value: &minicode_protocol::sessions::HostSession) -> Vec<&LatestTurn> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) => user.turn.as_ref(),
            _ => None,
        })
        .collect()
}

async fn paused_then_continued_at_reset(
    flow: &Flow,
    session: &str,
    window: &str,
    said: &str,
    reply: &str,
) {
    let client = flow.daemon.connect().await;
    let mut follower = Follower::new(&client, session).await;
    let send = json!({ "sessionId": session, "text": "Work" });
    command::<SessionsSend>(&client, "send", send)
        .await
        .unwrap();
    let paused = follower
        .until("the refused turn settled", |value| {
            value.status == SessionStatus::Idle && value.session.usage_limit.is_some()
        })
        .await;
    assert_eq!(
        paused
            .session
            .usage_limit
            .as_ref()
            .and_then(|limit| limit.resets_at),
        Some(PAST_RESET_MS)
    );
    let turns_before = turns(paused);
    let [turn] = turns_before.as_slice() else {
        panic!("expected the refused turn's record");
    };
    assert_eq!(turn.error, None, "a refused turn is paused, not failed");
    assert_eq!(turn.state, TurnState::Settled);
    let run_id = turn.run_id.clone();
    let quota = json!({
        "reason": "usageLimit",
        "window": window,
        "resetsAt": PAST_RESET_MS,
        "resumeAtReset": false,
    });
    assert_eq!(serde_json::to_value(turn).unwrap()["quota"], quota);
    let says = |text: &str| {
        paused.session.blocks.iter().any(|block| match &**block {
            Block::System(line) => line.text == text,
            Block::Assistant(line) => line.text == text,
            _ => false,
        })
    };
    assert!(
        says(said),
        "the transcript no longer says why the turn stopped"
    );

    let arm = json!({ "sessionId": session, "resumeAtReset": true });
    command::<SessionsUsageLimitUpdate>(&client, "arm", arm)
        .await
        .unwrap();
    let value =
        follower
            .until("the continue at the reset", |value| {
                value.status == SessionStatus::Idle
                    && value.session.blocks.iter().any(
                        |block| matches!(&**block, Block::Assistant(said) if said.text == reply),
                    )
            })
            .await;
    assert_eq!(continues(value), 1, "the turn continues once at its reset");
    assert_eq!(value.session.usage_limit, None);
    let turns_after = turns(value);
    let [original, continuation] = turns_after.as_slice() else {
        panic!("expected the original turn and its continuation");
    };
    assert_eq!(original.run_id, run_id);
    assert_eq!(serde_json::to_value(original).unwrap()["quota"], quota);
    assert_eq!(
        serde_json::to_value(continuation).unwrap().get("quota"),
        None
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_codex_refusal_pauses_and_continues_at_its_reset() {
    let flow = Flow::with_fake(
        Fake::new("codex", &["sessions/usage-limited-codex.jsonl"]),
        &[("MINICODE_FAKE_VERSION_CODEX", "codex-cli 0.125.0")],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let params = json!({ "projectId": project.id, "harness": "codex",
        "model": "codex:gpt-5.6", "runtimeMode": "supervised" });
    let session = command::<SessionsCreate>(&client, "create", params)
        .await
        .unwrap()
        .session_id;
    paused_then_continued_at_reset(
        &flow,
        &session,
        "weekly",
        "You've hit your usage limit.",
        "Picking up",
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_claude_refusal_pauses_and_continues_at_its_reset() {
    let flow = Flow::with_fake(
        Fake::new("claude", &["sessions/usage-limited-claude.jsonl"]),
        &[],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    paused_then_continued_at_reset(
        &flow,
        &session,
        "session",
        "You've hit your limit · resets 3am (Europe/Sofia)",
        "3, 4, 5.",
    )
    .await;
}
