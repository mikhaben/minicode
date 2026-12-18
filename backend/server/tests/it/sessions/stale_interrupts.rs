use minicode_harness::api::Admission;
use minicode_kernel::Clock;
use minicode_protocol::sessions::{Block, SessionStatus, UserBlock};
use minicode_sessions::store::SaveEvent;
use minicode_testkit::{ScriptStep, ScriptedHarness};

use super::{Engine, Fixture, completed, fields, submits};
use crate::support::logs::Captured;

const TWELVE_HOURS_AND_A_MINUTE_MS: i64 = (12 * 60 + 1) * 60 * 1000;

async fn crashed(fixture: &Fixture, id: &str, conversation: Option<&str>) {
    let saved_at = minicode_kernel::now_ms();
    let mut value = fixture.session(
        id,
        vec![Block::User(UserBlock {
            id: format!("{id}-user"),
            text: "Work".to_owned(),
            started_at: Some(saved_at - 2_000),
            ..UserBlock::default()
        })],
    );
    value.status = SessionStatus::Running;
    value.run_id = Some("crashed".to_owned());
    value.session.busy = true;
    value.updated_at = saved_at;
    value.session.provider_session_id = conversation.map(str::to_owned);
    fixture
        .save(&value, None, fields(), SaveEvent::Changed)
        .await;
}

#[tokio::test]
async fn boot_rejects_a_stale_interrupted_session_before_reading_its_transcript() {
    let logs = Captured::install();
    let fixture = Fixture::new().await;
    crashed(&fixture, "stale", None).await;
    let engine = Engine::boot(fixture, ScriptedHarness::new(Vec::new()), Clock::system()).await;
    let fixture = engine.stop().await;
    let stale = fixture.find("stale").await.unwrap();
    assert_eq!(stale.status, SessionStatus::Interrupted);
    fixture
        .sql(&format!(
            "UPDATE sessions SET updated_at = updated_at - {TWELVE_HOURS_AND_A_MINUTE_MS}, \
             body = json_set(body, '$.updatedAt', \
             json_extract(body, '$.updatedAt') - {TWELVE_HOURS_AND_A_MINUTE_MS}) \
             WHERE id = 'stale';
             UPDATE session_blocks SET body = 'not json' \
             WHERE session_id = 'stale' AND block_id = 'stale-user'"
        ))
        .await;
    crashed(&fixture, "fresh", Some("conversation")).await;
    let harness = ScriptedHarness::new(vec![ScriptStep::Submit(Admission::Accepted), completed()]);
    let engine = Engine::boot(fixture, harness, Clock::system()).await;
    engine
        .until("fresh", "the continue settles", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    assert_eq!(submits(&engine.harness.calls()).len(), 1);
    let decoded: Vec<_> = logs
        .of("sessions.recover")
        .into_iter()
        .filter(|record| record["error_kind"] == "store.decode")
        .collect();
    assert!(decoded.is_empty(), "{decoded:?}");
    engine.stop().await;
}
