use minicode_harness::api::{
    Admission, ControlOutcome, FreshReason, HarnessError, HarnessEvent, HarnessSignal, ResumeRef,
};
use minicode_protocol::HarnessId;
use minicode_protocol::sessions::{
    Block, HandoffReason, HostSession, SessionStatus, SessionsCompact, TurnState, UserBlock,
};
use minicode_testkit::{ScriptStep, ScriptedHarness};
use serde_json::json;

use super::{Engine, completed, opens, run, submits};

fn submit() -> ScriptStep {
    ScriptStep::Submit(Admission::Accepted)
}

fn dies() -> ScriptStep {
    ScriptStep::Exit {
        code: Some(1),
        signal: None,
    }
}

fn notice() -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::Error {
        message: "The conversation was lost, so a new one started.".to_owned(),
        continues: true,
        auth_required: false,
        unavailable: None,
    }))
}

fn refused_lost() -> ScriptStep {
    ScriptStep::Submit(Admission::rejected_by(HarnessError::ConversationLost {
        message: "the conversation is gone".to_owned(),
    }))
}

fn users(value: &HostSession) -> Vec<UserBlock> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) => Some(user.clone()),
            _ => None,
        })
        .collect()
}

fn idle_after(turns: usize) -> impl Fn(&HostSession) -> bool {
    move |value| {
        value.status == SessionStatus::Idle
            && users(value).len() == turns
            && users(value)
                .last()
                .and_then(|user| user.turn.as_ref())
                .is_some_and(|turn| turn.state != TurnState::Running)
    }
}

async fn lost_after_two_turns(after: Vec<ScriptStep>) -> (Engine, String, Option<String>) {
    let mut reopened = vec![
        ScriptStep::LoseResume(FreshReason::ConversationMissing),
        notice(),
    ];
    reopened.extend(after);
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), completed(), submit(), dies()])
        .then(reopened);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    let first = engine.until(&id, "the first turn", idle_after(1)).await;
    engine.send(&id, "second", "Second").await.unwrap();
    engine
        .until(&id, "the second turn fails with its process", idle_after(2))
        .await;
    (engine, id, first.session.provider_session_id)
}

#[tokio::test]
async fn a_first_start_has_no_handoff() {
    let engine = Engine::start(ScriptedHarness::new(vec![submit(), completed()])).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    let done = engine.until(&id, "the first turn", idle_after(1)).await;
    let calls = engine.harness.calls();
    assert_eq!(submits(&calls)[0].text, "First");
    assert_eq!(users(&done)[0].handoff, None);
    assert_eq!(done.session.handoff, None);
    engine.stop().await;
}

#[tokio::test]
async fn a_loss_found_before_preparation_hands_over_once() {
    let (engine, id, conversation) =
        lost_after_two_turns(vec![submit(), completed(), submit(), completed()]).await;
    engine.send(&id, "third", "Third").await.unwrap();
    engine.until(&id, "the third turn", idle_after(3)).await;
    engine.send(&id, "fourth", "Fourth").await.unwrap();
    let done = engine.until(&id, "the fourth turn", idle_after(4)).await;

    let calls = engine.harness.calls();
    let opened = opens(&calls);
    assert_eq!(opened.len(), 2);
    assert_eq!(opened[1].resume, conversation.map(ResumeRef));
    let sent = submits(&calls);
    assert_eq!(sent.len(), 4);
    let third = &sent[2].text;
    assert!(third.starts_with("<minicode kind=\"handoff\""), "{third}");
    assert_eq!(third.matches("kind=\"handoff\"").count(), 1, "{third}");
    assert!(third.contains("[user]\nFirst"), "{third}");
    assert!(third.contains("[user]\nSecond"), "{third}");
    assert!(third.ends_with("</minicode>\n\nThird"), "{third}");
    assert_eq!(sent[3].text, "Fourth");
    let turns = users(&done);
    let carried = turns[2]
        .handoff
        .as_ref()
        .expect("the record of the handoff");
    assert_eq!(carried.reason, HandoffReason::Fresh);
    assert_eq!(carried.from, HarnessId::new("claude"));
    assert_eq!(turns[3].handoff, None);
    assert_eq!(done.session.handoff, None);
    engine.stop().await;
}

#[tokio::test]
async fn a_compaction_leaves_the_fresh_handoff_pending() {
    let (engine, id, _) = lost_after_two_turns(vec![
        ScriptStep::Control(Ok(ControlOutcome::Compaction(Admission::Accepted))),
        completed(),
        submit(),
        completed(),
    ])
    .await;
    run::<SessionsCompact>(&engine, "compact", &id, json!({}))
        .await
        .unwrap();
    let compacted = engine
        .until(&id, "the compaction", |value| {
            value.status == SessionStatus::Idle && users(value).len() == 3
        })
        .await;
    let pending = compacted
        .session
        .handoff
        .clone()
        .expect("a pending handoff");
    assert_eq!(pending.conversation, None);
    assert_eq!(users(&compacted)[2].handoff, None);
    engine.send(&id, "third", "Third").await.unwrap();
    let done = engine.until(&id, "the third turn", idle_after(4)).await;
    let calls = engine.harness.calls();
    let sent = submits(&calls);
    let third = &sent.last().expect("the third turn").text;
    assert!(third.starts_with("<minicode kind=\"handoff\""), "{third}");
    assert_eq!(
        users(&done)[3]
            .handoff
            .as_ref()
            .map(|handoff| handoff.reason),
        Some(HandoffReason::Fresh)
    );
    assert_eq!(done.session.handoff, None);
    engine.stop().await;
}

async fn refused_after_one_turn(after: Vec<ScriptStep>) -> (Engine, String, HostSession) {
    let mut reopened = vec![ScriptStep::LoseResume(FreshReason::ConversationMissing)];
    reopened.extend(after);
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), completed(), refused_lost()])
        .then(reopened);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine.until(&id, "the first turn", idle_after(1)).await;
    engine.send(&id, "second", "Second").await.unwrap();
    let done = engine.until(&id, "the second turn", idle_after(2)).await;
    (engine, id, done)
}

#[tokio::test]
async fn a_lost_relaunch_reopens_and_sends_the_turn_once_more_with_the_history() {
    let (engine, _, done) = refused_after_one_turn(vec![submit(), completed()]).await;
    let calls = engine.harness.calls();
    assert_eq!(opens(&calls).len(), 2);
    let sent = submits(&calls);
    assert_eq!(sent.len(), 3);
    assert_eq!(sent[1].text, "Second");
    let retried = &sent[2].text;
    assert!(
        retried.starts_with("<minicode kind=\"handoff\""),
        "{retried}"
    );
    assert_eq!(retried.matches("kind=\"handoff\"").count(), 1, "{retried}");
    assert!(retried.contains("[user]\nFirst"), "{retried}");
    assert!(!retried.contains("[user]\nSecond"), "{retried}");
    assert!(retried.ends_with("</minicode>\n\nSecond"), "{retried}");
    assert_eq!(sent[2].run_id, sent[1].run_id);
    let turns = users(&done);
    assert_eq!(
        turns[1].turn.as_ref().map(|turn| turn.state),
        Some(TurnState::Settled)
    );
    assert_eq!(
        turns[1].handoff.as_ref().map(|handoff| handoff.reason),
        Some(HandoffReason::Fresh)
    );
    assert_eq!(done.session.handoff, None);
    engine.stop().await;
}

#[tokio::test]
async fn a_second_lost_relaunch_fails_the_turn() {
    let (engine, _, done) = refused_after_one_turn(vec![refused_lost()]).await;
    let calls = engine.harness.calls();
    assert_eq!(opens(&calls).len(), 2);
    assert_eq!(submits(&calls).len(), 3);
    assert_eq!(
        users(&done)[1].turn.as_ref().map(|turn| turn.state),
        Some(TurnState::Failed)
    );
    engine.stop().await;
}
