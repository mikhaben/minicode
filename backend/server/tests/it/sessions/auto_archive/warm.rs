use super::*;
use minicode_testkit::{Call, Gate};

#[tokio::test]
async fn unknown_execution_holds_a_restored_session_until_the_harness_reports_quiescence() {
    tokio::time::pause();
    let gate = Gate::default();
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Submit(Admission::Accepted),
        completed(),
        ScriptStep::Wait(gate.clone()),
        quiescent(),
    ]);
    let job = Job::on_harness(Fixture::with_agents().await, START, None, harness).await;
    job.seed("anchor", MINIBOT_APP, None, START, |_| {}).await;
    job.minicode_days(1).await;
    job.seed("user", AppId::MINICODE, None, SWEEP - 10 * DAY, |_| {})
        .await;
    job.sweep(SWEEP).await;
    assert!(job.archived("user").await);
    let restored_at = SWEEP + HOUR;
    job.clock.set_ms(restored_at);
    job.engine.send("user", "send-user", "Again").await.unwrap();
    let restored = job
        .engine
        .until("user", "turn settled", |value| {
            value.status == SessionStatus::Idle
                && !value.session.busy
                && value.session.sending.is_empty()
        })
        .await;
    let after_age = restored_at + DAY + HOUR;
    assert!(restored.updated_at < after_age - DAY);
    job.sweep(after_age).await;
    assert!(
        !job.archived("user").await,
        "unknown execution must hold the warm session"
    );
    assert_eq!(job.engine.fixture.rows("SELECT coalesce(json_extract(body, '$.autoArchiveKept'), 0) FROM sessions WHERE id = 'user'").await, vec![vec![Some("0".to_owned())]]);
    let ledger = job.ledger.clone();
    assert!(
        SessionStore::read(&job.engine.fixture.store, move |conn| Ok(
            ledger.subtree_settled(conn, "user")?
        ))
        .await
        .unwrap()
    );
    let mut events = job.engine.events();
    gate.release();
    super::super::saved_at(&mut events, "user", restored.revision, async || true).await;
    job.sweep(after_age + HOUR).await;
    assert!(
        job.archived("user").await,
        "positive execution snapshot must release the hold without restart"
    );
    assert_eq!(
        job.engine
            .harness
            .calls()
            .iter()
            .filter(|call| matches!(call, Call::Open(_)))
            .count(),
        1,
        "the same warm harness process must be used"
    );
}
