use super::*;

#[tokio::test]
async fn a_session_whose_folder_is_gone_is_never_compacted() {
    let clock = ManualClock::new(START);
    let (engine, _id, _observed) = started(ScriptedHarness::new(first_turn()), &clock).await;
    std::fs::remove_dir_all(&engine.fixture.project.cwd).unwrap();
    tokio::time::pause();
    fire(&engine, &clock, START + FIFTY_MINUTES).await;
    assert_eq!(compact_count(&engine.harness), 0);
    engine.stop().await;
}

#[tokio::test]
async fn a_finished_attached_child_is_never_compacted() {
    use minicode_sessions::agents::{CreationKind, NewCreation};
    use minicode_sessions::decide::CommandContext;
    let clock = ManualClock::new(START);
    let mut parent_script = first_turn();
    parent_script.extend(first_turn());
    let harness = ScriptedHarness::new(parent_script).then(first_turn());
    let engine = Engine::wired(
        Fixture::with_agents().await,
        harness,
        clock.clock(),
        Wiring {
            agents: Some(Arc::new(minicode_agents::ledger::Ledger::new())),
            ..Wiring::default()
        },
    )
    .await;
    let parent = engine.create("parent").await;
    engine
        .send(&parent, "parent-turn", "Delegate")
        .await
        .unwrap();
    engine
        .until(&parent, "parent settled", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    let child = engine
        .core()
        .command(
            SessionsCreate::NAME,
            json!({"projectId": engine.fixture.project.id, "harness": "claude",
                "model": "claude:sonnet-5", "runtimeMode": "supervised"}),
            CommandContext {
                creation: Some(NewCreation {
                    creator_id: parent.clone(),
                    creator_harness: minicode_integrations::claude::ID,
                    kind: CreationKind::Attached,
                    depth: 1,
                    may_orchestrate: false,
                    reports_at_creation: true,
                }),
                ..CommandContext::system(
                    minicode_kernel::CommandId("child".into()),
                    AppId::MINICODE,
                )
            },
        )
        .await
        .unwrap()
        .session_id;
    engine.send(&child, "child-turn", "Work").await.unwrap();
    engine
        .until(&parent, "the parent took the child's outcome", |value| {
            value.status == SessionStatus::Idle
                && value.session.blocks.iter().any(|block| {
                    matches!(&**block, Block::User(user) if !user.agent_messages.is_empty())
                })
        })
        .await;
    barrier(&engine).await;
    tokio::time::pause();
    fire(&engine, &clock, START + FIFTY_MINUTES).await;
    assert!(
        !compacted(&engine.harness, 1),
        "the finished child was compacted"
    );
    engine.stop().await;
}

fn settled_session(fixture: &Fixture, id: &str) -> minicode_protocol::sessions::HostSession {
    use minicode_protocol::sessions::{LatestTurn, TurnState, UserBlock};
    let mut value = fixture.session(
        id,
        vec![Block::User(UserBlock {
            id: format!("{id}-user"),
            text: "Work".to_owned(),
            started_at: Some(START),
            duration_ms: Some(0),
            turn: Some(LatestTurn {
                run_id: format!("{id}-run"),
                state: TurnState::Settled,
                dispatched_at: Some(START),
                accepted_at: Some(START),
                ..LatestTurn::default()
            }),
            ..UserBlock::default()
        })],
    );
    value.run_id = Some(format!("{id}-run"));
    value.session.provider_session_id = Some(format!("{id}-conversation"));
    value
}

async fn saved(fixture: &Fixture, value: &minicode_protocol::sessions::HostSession) {
    fixture
        .save(
            value,
            None,
            super::super::fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
}

async fn sessions_that_cannot_compact(fixture: &Fixture, count: usize) {
    use minicode_protocol::sessions::{QueueStatus, QueuedMessage, UserBlock};
    for n in 0..count {
        let id = format!("ineligible-{n}");
        let mut value = settled_session(fixture, &id);
        match n % 3 {
            0 => {
                value.session.queued_messages.push(QueuedMessage {
                    id: format!("{id}-queued"),
                    text: "Later".to_owned(),
                    ..QueuedMessage::default()
                });
                value.session.queue_status = Some(QueueStatus::Paused);
            }
            1 => value.session.blocks.push(Arc::new(Block::User(UserBlock {
                id: format!("{id}-draft"),
                text: "Draft".to_owned(),
                draft: true,
                ..UserBlock::default()
            }))),
            _ => value.session.worktree_removed = true,
        }
        saved(fixture, &value).await;
    }
}

#[tokio::test]
async fn a_disabled_setting_arms_no_timer_and_loads_nothing() {
    let clock = ManualClock::new(START);
    let fixture = Fixture::new().await;
    let settings = fixture.settings();
    let engine = Engine::wired(
        fixture,
        ScriptedHarness::new(first_turn()),
        clock.clock(),
        Wiring {
            settings: Some(settings.clone()),
            ..Wiring::default()
        },
    )
    .await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First turn").await.unwrap();
    engine
        .until(&id, "first turn settled", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    barrier(&engine).await;
    settings
        .set(SettingChange::SessionsIdleCompaction(false))
        .await
        .unwrap();
    tokio::time::pause();
    tokio::time::sleep(HARNESS_IDLE_PARK + Duration::from_millis(1)).await;
    engine
        .calls_until("process park", |calls| {
            calls.iter().any(|call| matches!(call, Call::Park { .. }))
        })
        .await;
    barrier(&engine).await;
    let before = minicode_sessions::core::full_loads();
    for minute in 1..=5 {
        fire(&engine, &clock, START + FIFTY_MINUTES + minute).await;
    }
    assert_eq!(minicode_sessions::core::full_loads(), before);
    assert_eq!(compact_count(&engine.harness), 0);
    engine.stop().await;
}

#[tokio::test]
async fn a_harness_the_host_does_not_own_arms_no_timer_and_loads_nothing() {
    let clock = ManualClock::new(START);
    let (engine, _, mut observed) = started(
        ScriptedHarness::new(first_turn())
            .with_idle_compaction_owner(minicode_harness::api::IdleCompactionOwner::Native),
        &clock,
    )
    .await;
    tokio::time::pause();
    tokio::time::sleep(HARNESS_IDLE_PARK + Duration::from_millis(1)).await;
    signaled_calls(&engine, &mut observed, "process park", |calls| {
        calls.iter().any(|call| matches!(call, Call::Park { .. }))
    })
    .await;
    barrier(&engine).await;
    let before = minicode_sessions::core::full_loads();
    for minute in 1..=5 {
        fire(&engine, &clock, START + FIFTY_MINUTES + minute).await;
    }
    assert_eq!(minicode_sessions::core::full_loads(), before);
    assert_eq!(compact_count(&engine.harness), 0);
    engine.stop().await;
}

#[tokio::test]
async fn a_boot_reads_no_session_that_cannot_compact() {
    let fixture = Fixture::new().await;
    sessions_that_cannot_compact(&fixture, 12).await;
    saved(&fixture, &settled_session(&fixture, "eligible")).await;
    let clock = ManualClock::new(START);
    let engine = Engine::boot(fixture, ScriptedHarness::new(Vec::new()), clock.clock()).await;
    barrier(&engine).await;
    assert_eq!(minicode_sessions::core::full_loads(), 1);
    engine.stop().await;
}

#[tokio::test]
async fn a_boot_reads_no_session_of_a_harness_the_host_does_not_own() {
    let fixture = Fixture::new().await;
    saved(&fixture, &settled_session(&fixture, "native-owned")).await;
    let clock = ManualClock::new(START);
    let engine = Engine::boot(
        fixture,
        ScriptedHarness::new(Vec::new())
            .with_idle_compaction_owner(minicode_harness::api::IdleCompactionOwner::Native),
        clock.clock(),
    )
    .await;
    barrier(&engine).await;
    assert_eq!(minicode_sessions::core::full_loads(), 0);
    engine.stop().await;
}

#[tokio::test]
async fn turning_the_setting_on_arms_sessions_a_disabled_boot_skipped() {
    let clock = ManualClock::new(START);
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Control(Ok(ControlOutcome::Compaction(Admission::Accepted))),
        completed(),
        quiescent(),
    ])
    .then(first_turn());
    let (engine, id, _) = started(harness.clone(), &clock).await;
    let fixture = engine.stop().await;
    let settings = fixture.settings();
    settings
        .set(SettingChange::SessionsIdleCompaction(false))
        .await
        .unwrap();
    let before = minicode_sessions::core::full_loads();
    let engine = Engine::wired(
        fixture,
        harness,
        clock.clock(),
        Wiring {
            settings: Some(settings.clone()),
            ..Wiring::default()
        },
    )
    .await;
    barrier(&engine).await;
    assert_eq!(minicode_sessions::core::full_loads(), before);
    tokio::time::pause();
    fire(&engine, &clock, START + FIFTY_MINUTES).await;
    assert_eq!(compact_count(&engine.harness), 0);
    settings
        .set(SettingChange::SessionsIdleCompaction(true))
        .await
        .unwrap();
    fire(&engine, &clock, START + FIFTY_MINUTES).await;
    fire(&engine, &clock, START + FIFTY_MINUTES).await;
    compact_settled(&engine, &id).await;
    engine.stop().await;
}

#[tokio::test]
async fn a_machines_sleep_still_fires_within_a_recheck() {
    let clock = ManualClock::new(START);
    let mut script = first_turn();
    script.extend([
        ScriptStep::Control(Ok(ControlOutcome::Compaction(Admission::Accepted))),
        completed(),
        quiescent(),
    ]);
    let (engine, id, _) = started(ScriptedHarness::new(script), &clock).await;
    tokio::time::pause();
    fire(&engine, &clock, START + 8 * 60 * 60 * 1000).await;
    compact_settled(&engine, &id).await;
    let fixture = engine.stop().await;
    let before = minicode_sessions::core::full_loads();
    let engine = Engine::boot(fixture, ScriptedHarness::new(Vec::new()), clock.clock()).await;
    barrier(&engine).await;
    assert_eq!(minicode_sessions::core::full_loads(), before);
    engine.stop().await;
}

#[tokio::test]
async fn a_due_session_that_stays_unsafe_is_rechecked_without_a_load() {
    use minicode_protocol::sessions::SessionsRemoveDraft;
    let clock = ManualClock::new(START);
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Control(Ok(ControlOutcome::Compaction(Admission::Accepted))),
        completed(),
        quiescent(),
    ])
    .then(first_turn());
    let (engine, id, mut observed) = started(harness, &clock).await;
    run::<SessionsDraft>(&engine, "draft", &id, json!({"text":"Keep this draft"}))
        .await
        .unwrap();
    tokio::time::pause();
    clock.set_ms(START + 15 * 60 * 1000);
    tokio::time::sleep(HARNESS_IDLE_PARK + Duration::from_millis(1)).await;
    signaled_calls(&engine, &mut observed, "process park", |calls| {
        calls.iter().any(|call| matches!(call, Call::Park { .. }))
    })
    .await;
    barrier(&engine).await;
    fire(&engine, &clock, START + FIFTY_MINUTES).await;
    let before = minicode_sessions::core::full_loads();
    for minute in 1..=5 {
        fire(&engine, &clock, START + FIFTY_MINUTES + minute).await;
    }
    assert_eq!(minicode_sessions::core::full_loads(), before);
    assert_eq!(compact_count(&engine.harness), 0);
    let value = engine.fixture.find(&id).await.unwrap();
    let block = value
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::User(user) if user.draft => Some(user.id.clone()),
            _ => None,
        })
        .unwrap();
    run::<SessionsRemoveDraft>(&engine, "remove", &id, json!({"draftBlockId":block}))
        .await
        .unwrap();
    fire(&engine, &clock, START + FIFTY_MINUTES + 10).await;
    compact_settled(&engine, &id).await;
    engine.stop().await;
}
