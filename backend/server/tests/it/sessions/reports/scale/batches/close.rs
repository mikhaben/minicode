use super::*;

#[tokio::test]
async fn withdrawing_the_last_question_closes_an_accepted_waiting_part() {
    let gate = Gate::default();
    let mut harness = ScriptedHarness::new(vec![
        submit(),
        ScriptStep::Wait(gate.clone()),
        completed(),
        submit(),
        completed(),
    ]);
    let mut descriptor = harness.descriptor().clone();
    descriptor.capabilities.steer = false;
    harness = harness.with_descriptor(descriptor);
    let engine = engine(Fixture::with_agents().await, harness).await;
    let parent = engine.create("parent").await;
    seed_children(&engine.fixture, &parent, 2).await;
    for at in 0..2 {
        let asked = AgentMessage {
            to: parent.clone(),
            ..question(at, &"q".repeat(130_000))
        };
        record_report(&engine.fixture, &asked, "pending").await;
    }
    engine.module.api().reports_ready().await;
    let calls = engine
        .calls_until("first part", |calls| !submits(calls).is_empty())
        .await;
    assert!(submits(&calls)[0].text.ends_with(MORE_PENDING));
    close_question(&engine, "s-0001").await;
    engine.module.api().reports_ready().await;
    gate.release();
    engine
        .until(&parent, "the withdrawal is processed", settled)
        .await;
    barrier(&engine).await;
    let rows = engine
        .fixture
        .rows("SELECT delivery_id FROM agent_batches WHERE delivery_id LIKE 'close:%'")
        .await;
    assert_eq!(rows, [vec![Some("close:s-0000".to_owned())]]);
    let ended = until_delivered(&engine, &parent, 2, settled).await;
    assert_eq!(delivered_ids(&ended), ["s-0000", "close:s-0000"]);
    assert_eq!(submits(&engine.harness.calls()).len(), 2);
    engine.stop().await;
}
