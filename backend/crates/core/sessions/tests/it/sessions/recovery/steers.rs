use super::*;

#[derive(Default)]
struct LostSteers(Mutex<Vec<String>>);

impl minicode_sessions::ports::SettledTurns for LostSteers {
    fn settled(
        &self,
        _: &rusqlite::Transaction<'_>,
        _: &minicode_sessions::ports::SettledTurn<'_>,
        _: i64,
    ) -> Result<Option<minicode_sessions::ports::AfterCommit>, rusqlite::Error> {
        Ok(None)
    }

    fn steer_lost(
        &self,
        _: &rusqlite::Transaction<'_>,
        _: &str,
        message_id: &str,
        _: i64,
    ) -> Result<Option<minicode_sessions::ports::AfterCommit>, rusqlite::Error> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(message_id.to_owned());
        Ok(None)
    }
}

fn a_steer(id: &str, dispatched: bool, accepted: bool) -> Block {
    Block::User(UserBlock {
        id: id.to_owned(),
        text: format!("Steer {id}"),
        dispatched_at: dispatched.then_some(1),
        accepted_at: accepted.then_some(2),
        ..UserBlock::default()
    })
}

async fn crashed_with_steers(fixture: &Fixture, id: &str, steers: Vec<Block>) {
    let saved_at = minicode_kernel::now_ms();
    let mut blocks = vec![Block::User(UserBlock {
        id: format!("{id}-user"),
        text: "Work".to_owned(),
        started_at: Some(saved_at - 2_000),
        turn: Some(minicode_protocol::sessions::LatestTurn {
            run_id: "crashed".to_owned(),
            state: TurnState::Running,
            dispatched_at: Some(saved_at - 2_000),
            accepted_at: Some(saved_at - 2_000),
            ..Default::default()
        }),
        ..UserBlock::default()
    })];
    let ids: Vec<String> = steers.iter().map(|block| block.id().to_owned()).collect();
    blocks.extend(steers);
    let mut value = fixture.session(id, blocks);
    value.status = SessionStatus::Running;
    value.run_id = Some("crashed".to_owned());
    value.session.busy = true;
    value.updated_at = saved_at;
    value.session.provider_session_id = Some("conversation".to_owned());
    fixture
        .save(&value, None, fields(), SaveEvent::Changed)
        .await;
    for steer in ids {
        let envelope = serde_json::to_string(&QueuedMessage {
            id: steer.clone(),
            text: format!("Steer {steer}"),
            ..QueuedMessage::default()
        })
        .unwrap();
        fixture
            .sql(&format!(
                "INSERT INTO session_steer_envelopes (session_id, block_id, body) \
                 VALUES ('{id}', '{steer}', '{envelope}')"
            ))
            .await;
    }
}

fn uncertain(block: &Block) -> bool {
    matches!(block, Block::System(system) if system.text.contains("is uncertain"))
}

#[tokio::test]
async fn a_steer_of_unknown_fate_gets_its_notice_and_the_turn_still_continues() {
    let fixture = Fixture::new().await;
    crashed_with_steers(
        &fixture,
        "s",
        vec![a_steer("lost", true, false), a_steer("taken", true, true)],
    )
    .await;
    let lost = Arc::new(LostSteers::default());
    let harness = ScriptedHarness::new(vec![submit(), completed()]);
    let engine = Engine::wired(
        fixture,
        harness,
        Clock::system(),
        super::super::Wiring {
            settled: vec![Arc::clone(&lost) as _],
            ..super::super::Wiring::default()
        },
    )
    .await;
    let calls = engine
        .calls_until("the continue", |calls| !submits(calls).is_empty())
        .await;
    assert_eq!(
        submits(&calls)
            .iter()
            .map(|input| input.text.as_str())
            .collect::<Vec<_>>(),
        [CONTINUE]
    );
    let value = engine
        .until("s", "the continue settles", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    let blocks = &value.session.blocks;
    assert_eq!(
        blocks.iter().filter(|block| uncertain(block)).count(),
        1,
        "{blocks:#?}"
    );
    let at = blocks.iter().position(|block| uncertain(block)).unwrap();
    assert!(
        matches!(&*blocks[at + 1], Block::System(system) if system.text == INTERRUPTED),
        "{blocks:#?}"
    );
    assert_eq!(
        *lost.0.lock().unwrap_or_else(PoisonError::into_inner),
        ["lost"]
    );
    assert_eq!(
        engine
            .fixture
            .rows("SELECT block_id FROM session_steer_envelopes")
            .await,
        Vec::<Vec<Option<String>>>::new()
    );
    let fixture = engine.stop().await;
    let again = Engine::boot(fixture, ScriptedHarness::new(Vec::new()), Clock::system()).await;
    boot_settled(&again, "s").await;
    let value = again.fixture.find("s").await.unwrap();
    assert_eq!(
        value
            .session
            .blocks
            .iter()
            .filter(|block| uncertain(block))
            .count(),
        1
    );
    again.stop().await;
}

#[tokio::test]
async fn a_steer_never_dispatched_still_goes_back_to_the_queue() {
    let fixture = Fixture::new().await;
    crashed_with_steers(
        &fixture,
        "s",
        vec![
            a_steer("lost", true, false),
            a_steer("unsent", false, false),
        ],
    )
    .await;
    let engine = Engine::boot(
        fixture,
        ScriptedHarness::new(vec![submit(), completed(), submit(), completed()]),
        Clock::system(),
    )
    .await;
    let calls = engine
        .calls_until("the requeued steer goes", |calls| {
            submits(calls)
                .iter()
                .any(|input| input.text == "Steer unsent")
        })
        .await;
    assert!(
        !submits(&calls)
            .iter()
            .any(|input| input.text == "Steer lost"),
        "{calls:#?}"
    );
    let value = engine.fixture.find("s").await.unwrap();
    assert_eq!(
        value
            .session
            .blocks
            .iter()
            .filter(|block| uncertain(block))
            .count(),
        1
    );
    engine.stop().await;
}

async fn a_steer_answer_held(answer: Admission) -> (Engine, String, minicode_testkit::Gate) {
    let harness = ScriptedHarness::new(vec![submit(), ScriptStep::Steer(answer)]);
    let gate = harness.gate_controls();
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    engine
        .until(&id, "the turn runs on its conversation", |value| {
            value.status == SessionStatus::Running
                && value.session.provider_session_id.is_some()
                && matches!(&*value.session.blocks[0], Block::User(user)
                    if user.turn.as_ref().is_some_and(|turn| turn.accepted_at.is_some()))
        })
        .await;
    let params = json!({ "sessionId": id, "text": "Also this" });
    engine
        .command(
            minicode_protocol::sessions::SessionsSteer::NAME,
            "steer",
            params,
        )
        .await
        .unwrap();
    engine
        .calls_until("the steer is with the harness", |calls| {
            calls.iter().any(|call| matches!(call, Call::Steer { .. }))
        })
        .await;
    (engine, id, gate)
}

async fn stopped_after_the_answer(engine: Engine, gate: minicode_testkit::Gate) -> Fixture {
    let harness = engine.harness.clone();
    let stopping = tokio::spawn(engine.stop());
    let deadline = tokio::time::Instant::now() + crate::support::test_module::WAIT;
    while !harness
        .calls()
        .iter()
        .any(|call| matches!(call, Call::Park { .. } | Call::Close { .. }))
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the stop never began"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    gate.release();
    stopping.await.unwrap()
}

#[tokio::test]
async fn a_graceful_stop_waits_for_a_steers_answer() {
    let (engine, id, gate) = a_steer_answer_held(Admission::Accepted).await;
    let fixture = stopped_after_the_answer(engine, gate).await;
    let value = fixture.find(&id).await.unwrap();
    let steer = value
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::User(user) if user.text == "Also this" => Some(user.clone()),
            _ => None,
        })
        .unwrap();
    assert!(steer.accepted_at.is_some(), "{steer:#?}");
    assert!(!value.session.blocks.iter().any(|block| uncertain(block)));
}

#[tokio::test]
async fn an_uncertain_answer_during_a_stop_keeps_the_continue() {
    let (engine, id, gate) = a_steer_answer_held(Admission::Unknown {
        reason: "no answer".to_owned(),
    })
    .await;
    let fixture = stopped_after_the_answer(engine, gate).await;
    let value = fixture.find(&id).await.unwrap();
    let blocks = &value.session.blocks;
    let at = blocks.iter().position(|block| uncertain(block));
    assert!(at.is_some(), "{blocks:#?}");
    assert!(
        matches!(&**blocks.last().unwrap(), Block::System(system) if system.text == INTERRUPTED),
        "{blocks:#?}"
    );
    let engine = Engine::boot(
        fixture,
        ScriptedHarness::new(vec![submit(), completed()]),
        Clock::system(),
    )
    .await;
    let calls = engine
        .calls_until("the continue", |calls| !submits(calls).is_empty())
        .await;
    assert_eq!(submits(&calls)[0].text, CONTINUE);
    engine.stop().await;
}
