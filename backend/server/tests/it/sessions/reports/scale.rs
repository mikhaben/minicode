use super::backlog::taken;
use super::*;
use minicode_protocol::minibot::MINIBOT_APP;
use minicode_protocol::sessions::{Coordination, DeliveryPolicy, QueuedMessage};
use minicode_transcript::continuation::CONTINUE_PROMPT;

mod batches;

async fn seed_children(fixture: &Fixture, parent: &str, count: usize) {
    let parent = parent.to_owned();
    let project_id = fixture.project.id.clone();
    let cwd = fixture.project.cwd.clone();
    fixture
        .store
        .write(move |tx| {
            let mut insert_session = tx.prepare_cached(
                "INSERT INTO sessions(id, project_id, app, status, revision, created_at, \
                 updated_at, title, harness, archived, has_user_message, needs_input, \
                 turn_block_id, turn_run_id, turn_state, body) \
                 VALUES (?1, ?2, 'minicode', 'idle', 1, 1000, ?3, ?1, 'claude', 0, 1, 0, \
                 'u1', ?4, 'settled', ?5)",
            )?;
            let mut insert_creation = tx.prepare_cached(
                "INSERT INTO agent_creations(session_id, creator_id, creator_harness, parent_id, \
                 kind, depth, may_orchestrate, reports_at_creation) \
                 VALUES (?1, ?2, 'claude', ?2, 'attached', 1, 0, 1)",
            )?;
            let mut insert_watch = tx.prepare_cached(
                "INSERT INTO agent_watches(watcher_id, session_id, creation, revision) \
                 VALUES (?1, ?2, 1, 1)",
            )?;
            for i in 0..count {
                let cid = format!("child-{i:04}");
                let run_id = format!("run-{i:04}");
                let body = json!({
                    "projectId": project_id,
                    "app": "minicode",
                    "revision": 1,
                    "status": "idle",
                    "createdAt": 1000,
                    "updatedAt": 2000 + i as i64,
                    "session": {
                        "id": cid,
                        "parentSessionId": parent,
                        "harness": "claude",
                        "model": "claude:sonnet-5",
                        "modelSettings": {},
                        "runtimeMode": "supervised",
                        "title": cid,
                        "cwd": cwd,
                    }
                })
                .to_string();
                insert_session.execute(rusqlite::params![
                    cid,
                    project_id,
                    2000 + i as i64,
                    run_id,
                    body
                ])?;
                insert_creation.execute(rusqlite::params![cid, parent])?;
                insert_watch.execute(rusqlite::params![parent, cid])?;
            }
            Ok(())
        })
        .await
        .unwrap();
}

async fn seed_pending_outcomes(fixture: &Fixture, parent: &str, count: usize, body_text: &str) {
    let parent = parent.to_owned();
    let body_text = body_text.to_owned();
    fixture
        .store
        .write(move |tx| {
            let mut insert_batch = tx.prepare_cached(
                "INSERT INTO agent_batches(delivery_id, watcher_id, target_id, anchor_id, kind, \
                 messages, state, wake, policy, route, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, 'u1', 'outcome', ?4, 'pending', 0, 'wake', 'watch', 2000, 2000)",
            )?;
            for i in 0..count {
                let cid = format!("child-{i:04}");
                let did = format!("d-{i:04}");
                let msg = json!([{
                    "version": 1,
                    "kind": "outcome",
                    "from": cid,
                    "to": parent,
                    "deliveryId": did,
                    "attemptId": format!("run-{i:04}"),
                    "status": "settled",
                    "policy": "wake",
                    "body": body_text,
                }]);
                insert_batch.execute(rusqlite::params![did, parent, cid, msg.to_string()])?;
            }
            Ok(())
        })
        .await
        .unwrap();
}

fn delivered_ids(value: &HostSession) -> Vec<String> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) => Some(&user.agent_messages),
            _ => None,
        })
        .flatten()
        .filter_map(|message| message.delivery_id.clone())
        .collect()
}

#[tokio::test]
async fn a_thousand_pending_reports_batch_into_one_turn_when_small_and_split_when_large() {
    let small_fixture = Fixture::with_agents().await;
    let small_engine = engine(
        small_fixture,
        ScriptedHarness::new(vec![submit(), completed()]),
    )
    .await;
    let parent = small_engine.create("create-parent").await;
    seed_children(&small_engine.fixture, &parent, 1_000).await;
    seed_pending_outcomes(&small_engine.fixture, &parent, 1_000, "ok").await;

    let started = std::time::Instant::now();
    small_engine.module.api().reports_ready().await;
    let done = small_engine
        .until(&parent, "1000 small pending reports delivered", |v| {
            !v.session.busy
                && v.session.queued_messages.is_empty()
                && delivered_ids(v).len() == 1_000
        })
        .await;
    let small_ms = started.elapsed().as_millis();
    let expected: Vec<String> = (0..1_000).map(|i| format!("d-{i:04}")).collect();
    assert_eq!(delivered_ids(&done), expected);
    let calls = small_engine.harness.calls();
    let small_submits = submits(&calls);
    assert_eq!(
        small_submits.len(),
        1,
        "1000 small outcomes should fit in one turn"
    );
    let small_chars = small_submits[0].text.chars().count();
    assert!(small_chars <= 256_000, "small_chars={small_chars}");
    assert!(!small_submits[0].text.contains("kind=\"batch\""));
    eprintln!(
        "scale_pending_small: reports=1000 turns={} chars={} elapsed_ms={}",
        small_submits.len(),
        small_chars,
        small_ms
    );
    small_engine.stop().await;

    let mut large_script = Vec::new();
    for _ in 0..20 {
        large_script.extend([submit(), completed()]);
    }
    let non_steerable = ScriptedHarness::new(large_script);
    let mut descriptor = non_steerable.descriptor().clone();
    descriptor.capabilities.steer = false;
    let large_fixture = Fixture::with_agents().await;
    let large_engine = engine(large_fixture, non_steerable.with_descriptor(descriptor)).await;
    let parent = large_engine.create("create-parent").await;
    seed_children(&large_engine.fixture, &parent, 1_000).await;
    let body = "x".repeat(2_000);
    seed_pending_outcomes(&large_engine.fixture, &parent, 1_000, &body).await;

    let started = std::time::Instant::now();
    large_engine.module.api().reports_ready().await;
    let done = large_engine
        .until(
            &parent,
            "1000 large pending reports delivered in order",
            |v| {
                !v.session.busy
                    && v.session.queued_messages.is_empty()
                    && delivered_ids(v).len() == 1_000
            },
        )
        .await;
    let large_ms = started.elapsed().as_millis();
    assert_eq!(delivered_ids(&done), expected);
    let calls = large_engine.harness.calls();
    let large_submits = submits(&calls);
    assert!(
        large_submits.len() > 1 && large_submits.len() <= 20,
        "expected bounded multi-turn split, got {} turns",
        large_submits.len()
    );
    let packets: Vec<_> = large_submits
        .iter()
        .map(|input| input.text.as_str())
        .collect();
    assert_batch_closed(&packets);
    let max_chars = large_submits
        .iter()
        .map(|input| input.text.chars().count())
        .max()
        .unwrap_or(0);
    assert!(max_chars <= 256_000, "max_chars={max_chars}");
    eprintln!(
        "scale_pending_large_turns: reports=1000 turns={} max_chars={} elapsed_ms={}",
        large_submits.len(),
        max_chars,
        large_ms
    );
    large_engine.stop().await;

    let mut steer_script = vec![submit()];
    steer_script.extend((0..8).map(|_| ScriptStep::Steer(Admission::Accepted)));
    steer_script.push(completed());
    let steer_fixture = Fixture::with_agents().await;
    let steer_engine = engine(steer_fixture, ScriptedHarness::new(steer_script)).await;
    let parent = steer_engine.create("create-parent").await;
    seed_children(&steer_engine.fixture, &parent, 1_000).await;
    seed_pending_outcomes(&steer_engine.fixture, &parent, 1_000, &body).await;

    let started = std::time::Instant::now();
    steer_engine.module.api().reports_ready().await;
    let done = steer_engine
        .until(
            &parent,
            "1000 large pending reports steered in order",
            |v| {
                !v.session.busy
                    && v.session.queued_messages.is_empty()
                    && delivered_ids(v).len() == 1_000
            },
        )
        .await;
    let steer_ms = started.elapsed().as_millis();
    assert_eq!(delivered_ids(&done), expected);
    let calls = steer_engine.harness.calls();
    let steer_inputs: Vec<_> = calls
        .iter()
        .filter_map(|call| match call {
            Call::Steer { input, .. } => Some(input.text.chars().count()),
            _ => None,
        })
        .collect();
    assert_eq!(submits(&calls).len(), 1);
    assert_eq!(steer_inputs.len(), 8);
    let mut packets = vec![submits(&calls)[0].text.as_str()];
    packets.extend(taken(&calls));
    assert_batch_closed(&packets);
    let steer_max_chars = steer_inputs
        .iter()
        .copied()
        .chain(submits(&calls).iter().map(|i| i.text.chars().count()))
        .max()
        .unwrap_or(0);
    assert!(
        steer_max_chars <= 256_000,
        "steer_max_chars={steer_max_chars}"
    );
    eprintln!(
        "scale_pending_large_steers: reports=1000 turns=1 steers={} max_chars={} elapsed_ms={}",
        steer_inputs.len(),
        steer_max_chars,
        steer_ms
    );
    steer_engine.stop().await;
}

#[tokio::test]
async fn queued_reports_across_children_coalesce_on_resume_without_crossing_barriers() {
    let mut script = Vec::new();
    for _ in 0..10 {
        script.extend([submit(), completed()]);
    }
    let fixture = Fixture::with_agents().await;
    let mut parent = fixture.session("parent", Vec::new());
    parent.agent_mode = Some(minicode_protocol::sessions::AgentModeSetting::Orchestrate);
    parent.session.queue_status = Some(QueueStatus::Paused);
    parent.session.queue_pause = Some(QueuePause::Refused);
    fixture
        .save(
            &parent,
            None,
            super::super::fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
    seed_children(&fixture, "parent", 1_000).await;

    fixture
        .sql(
            "INSERT INTO session_blocks(session_id, block_id, ord, revision, body) \
             VALUES ('child-0005', 'u2', 2, 2, \
             '{\"role\":\"user\",\"id\":\"u2\",\"text\":\"Retry\",\"turn\":{\"runId\":\"run-newer-5\",\"state\":\"settled\"}}'); \
             UPDATE sessions SET turn_block_id='u2', turn_run_id='run-newer-5', turn_state='settled' \
             WHERE id='child-0005'",
        )
        .await;
    fixture
        .sql(
            "INSERT INTO agent_batches(delivery_id, watcher_id, target_id, anchor_id, kind, \
             messages, state, wake, policy, route, created_at, updated_at) \
             VALUES ('q-expired', 'parent', 'child-0600', 'u1', 'coordination', \
             '[{\"version\":1,\"kind\":\"notice\",\"coordination\":\"question\",\"questionId\":\"q-expired\",\"from\":\"child-0600\",\"to\":\"parent\",\"deliveryId\":\"q-expired\",\"body\":\"Expired question\",\"policy\":\"wake\"}]', \
             'closed', 0, 'wake', 'linked', 2000, 2000)",
        )
        .await;

    let mut queue = Vec::with_capacity(1_003);
    let mut expected_ids = Vec::with_capacity(1_000);
    for i in 0..1_000 {
        if i == 500 {
            queue.push(QueuedMessage {
                id: "owner-barrier".to_owned(),
                text: "Owner barrier prompt".to_owned(),
                follow_up: Some(FollowUpBehavior::Queue),
                ..Default::default()
            });
        }
        if i == 600 {
            let expired = AgentMessage {
                version: 1,
                kind: AgentMessageKind::Notice,
                coordination: Some(Coordination::Question),
                question_id: Some("q-expired".to_owned()),
                from: "child-0600".to_owned(),
                to: "parent".to_owned(),
                delivery_id: Some("q-expired".to_owned()),
                attempt_id: Some("run-0600".to_owned()),
                policy: Some(DeliveryPolicy::Wake),
                body: "Expired question".to_owned(),
                ..Default::default()
            };
            queue.push(QueuedMessage {
                id: "q-expired-entry".to_owned(),
                text: minicode_transcript::agent_app::agent_turn_text(std::slice::from_ref(
                    &expired,
                )),
                follow_up: Some(FollowUpBehavior::Queue),
                agent_messages: vec![expired],
                ..Default::default()
            });
            continue;
        }
        if i == 750 {
            let task = AgentMessage {
                version: 1,
                kind: AgentMessageKind::Task,
                from: "operator".to_owned(),
                to: "parent".to_owned(),
                delivery_id: Some("explicit-task".to_owned()),
                request_id: Some("op-task".to_owned()),
                policy: Some(DeliveryPolicy::Wake),
                body: "Explicit operator task".to_owned(),
                ..Default::default()
            };
            queue.push(QueuedMessage {
                id: "task-barrier".to_owned(),
                text: minicode_transcript::agent_app::agent_turn_text(std::slice::from_ref(&task)),
                follow_up: Some(FollowUpBehavior::Queue),
                agent_messages: vec![task],
                ..Default::default()
            });
            expected_ids.push("explicit-task".to_owned());
        }
        let cid = format!("child-{i:04}");
        let did = format!("qd-{i:04}");
        let msg = if i == 0 {
            AgentMessage {
                version: 1,
                kind: AgentMessageKind::Notice,
                coordination: Some(Coordination::Finding),
                from: cid,
                to: "parent".to_owned(),
                delivery_id: Some(did.clone()),
                attempt_id: Some(format!("run-{i:04}")),
                policy: Some(DeliveryPolicy::Passive),
                body: "fyi".to_owned(),
                ..Default::default()
            }
        } else {
            AgentMessage {
                version: 1,
                kind: AgentMessageKind::Outcome,
                from: cid,
                to: "parent".to_owned(),
                delivery_id: Some(did.clone()),
                attempt_id: Some(format!("run-{i:04}")),
                status: Some(AgentMessageStatus::Settled),
                policy: Some(DeliveryPolicy::Wake),
                body: "ok".to_owned(),
                ..Default::default()
            }
        };
        expected_ids.push(did);
        queue.push(QueuedMessage {
            id: format!("q-{i:04}"),
            text: minicode_transcript::agent_app::agent_turn_text(std::slice::from_ref(&msg)),
            follow_up: Some(FollowUpBehavior::Queue),
            agent_messages: vec![msg],
            ..Default::default()
        });
    }
    let saved_parent = fixture.find("parent").await.unwrap();
    let mut with_queue = saved_parent.clone();
    with_queue.session.queued_messages = queue;
    fixture
        .save(
            &with_queue,
            Some(&saved_parent),
            super::super::fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;

    let eng = engine(fixture, ScriptedHarness::new(script)).await;
    let started = std::time::Instant::now();
    eng.command(
        "sessions.queue.resume",
        "resume-burst",
        json!({ "sessionId": "parent" }),
    )
    .await
    .unwrap();
    let done = eng
        .until(
            "parent",
            "coalesced queued burst and barriers settled",
            |v| !v.session.busy && v.session.queued_messages.is_empty(),
        )
        .await;
    let elapsed_ms = started.elapsed().as_millis();
    assert_eq!(delivered_ids(&done), expected_ids);
    let refreshed = done
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) => Some(&user.agent_messages),
            _ => None,
        })
        .flatten()
        .find(|m| m.delivery_id.as_deref() == Some("qd-0005"))
        .expect("qd-0005 delivered");
    assert_eq!(refreshed.newer_attempt_id.as_deref(), Some("run-newer-5"));

    let calls = eng.harness.calls();
    let inputs = submits(&calls);
    assert_eq!(
        inputs.len(),
        6,
        "expected CONTINUE + 3 coalesced report groups + user barrier + task barrier"
    );
    assert_eq!(inputs[0].text, CONTINUE_PROMPT);
    assert!(
        inputs
            .iter()
            .all(|input| !input.text.contains("kind=\"batch\""))
    );
    assert!(inputs[1].text.contains("deliveryId=\"qd-0000\""));
    assert!(inputs[1].text.contains("deliveryId=\"qd-0499\""));
    assert!(inputs[1].text.contains("newerAttemptId=\"run-newer-5\""));
    assert_eq!(inputs[2].text, "Owner barrier prompt");
    assert!(inputs[3].text.contains("deliveryId=\"qd-0500\""));
    assert!(!inputs[3].text.contains("q-expired"));
    assert!(inputs[3].text.contains("deliveryId=\"qd-0749\""));
    assert!(inputs[4].text.contains("deliveryId=\"explicit-task\""));
    assert!(inputs[5].text.contains("deliveryId=\"qd-0750\""));
    assert!(inputs[5].text.contains("deliveryId=\"qd-0999\""));
    let max_chars = inputs
        .iter()
        .map(|input| input.text.chars().count())
        .max()
        .unwrap_or(0);
    assert!(max_chars <= 256_000, "max_chars={max_chars}");
    eprintln!(
        "scale_queued_mixed: entries=1002 turns={} max_chars={} elapsed_ms={}",
        inputs.len(),
        max_chars,
        elapsed_ms
    );
    eng.stop().await;
}

#[tokio::test]
async fn a_thousand_queued_large_reports_across_children_split_at_prompt_limit() {
    let mut script = Vec::new();
    for _ in 0..25 {
        script.extend([submit(), completed()]);
    }
    let fixture = Fixture::with_agents().await;
    let mut parent = fixture.session("parent", Vec::new());
    parent.agent_mode = Some(minicode_protocol::sessions::AgentModeSetting::Orchestrate);
    parent.session.queue_status = Some(QueueStatus::Paused);
    parent.session.queue_pause = Some(QueuePause::Refused);
    let body = "y".repeat(2_000);
    parent.session.queued_messages = (0..1_000)
        .map(|i| {
            let msg = AgentMessage {
                version: 1,
                kind: AgentMessageKind::Outcome,
                from: format!("child-{i:04}"),
                to: "parent".to_owned(),
                delivery_id: Some(format!("ql-{i:04}")),
                attempt_id: Some(format!("run-{i:04}")),
                status: Some(AgentMessageStatus::Settled),
                policy: Some(DeliveryPolicy::Wake),
                body: body.clone(),
                ..Default::default()
            };
            QueuedMessage {
                id: format!("ql-q-{i:04}"),
                text: minicode_transcript::agent_app::agent_turn_text(std::slice::from_ref(&msg)),
                follow_up: Some(FollowUpBehavior::Queue),
                agent_messages: vec![msg],
                ..Default::default()
            }
        })
        .collect();
    fixture
        .save(
            &parent,
            None,
            super::super::fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
    seed_children(&fixture, "parent", 1_000).await;

    let eng = engine(fixture, ScriptedHarness::new(script)).await;
    let started = std::time::Instant::now();
    eng.command(
        "sessions.queue.resume",
        "resume-large",
        json!({ "sessionId": "parent" }),
    )
    .await
    .unwrap();
    let done = eng
        .until(
            "parent",
            "1000 large queued reports split and settled",
            |v| !v.session.busy && v.session.queued_messages.is_empty(),
        )
        .await;
    let elapsed_ms = started.elapsed().as_millis();
    let expected: Vec<String> = (0..1_000).map(|i| format!("ql-{i:04}")).collect();
    assert_eq!(delivered_ids(&done), expected);
    let calls = eng.harness.calls();
    let inputs = submits(&calls);
    assert_eq!(inputs[0].text, CONTINUE_PROMPT);
    let packets: Vec<_> = inputs[1..]
        .iter()
        .map(|input| input.text.as_str())
        .collect();
    assert_batch_closed(&packets);
    let report_turns = inputs.len() - 1;
    assert!(
        report_turns > 1 && report_turns <= 20,
        "expected bounded split turns, got {report_turns}"
    );
    let max_chars = inputs
        .iter()
        .map(|input| input.text.chars().count())
        .max()
        .unwrap_or(0);
    assert!(max_chars <= 256_000, "max_chars={max_chars}");
    eprintln!(
        "scale_queued_large: reports=1000 report_turns={} max_chars={} elapsed_ms={}",
        report_turns, max_chars, elapsed_ms
    );
    eng.stop().await;
}

#[tokio::test]
async fn minibot_queued_reports_preserve_per_entry_dispatch() {
    let mut script = Vec::new();
    for _ in 0..5 {
        script.extend([submit(), completed()]);
    }
    let fixture = Fixture::with_agents().await;
    let mut parent = fixture.session("bot-parent", Vec::new());
    parent.app = MINIBOT_APP;
    parent.agent_mode = Some(minicode_protocol::sessions::AgentModeSetting::Orchestrate);
    parent.session.queue_status = Some(QueueStatus::Paused);
    parent.session.queue_pause = Some(QueuePause::Refused);
    parent.session.queued_messages = (0..3)
        .map(|i| {
            let msg = AgentMessage {
                version: 1,
                kind: AgentMessageKind::Outcome,
                from: format!("bot-child-{i}"),
                to: "bot-parent".to_owned(),
                delivery_id: Some(format!("bot-d-{i}")),
                attempt_id: Some(format!("bot-run-{i}")),
                status: Some(AgentMessageStatus::Settled),
                policy: Some(DeliveryPolicy::Wake),
                body: "ok".to_owned(),
                ..Default::default()
            };
            QueuedMessage {
                id: format!("bot-q-{i}"),
                text: minicode_transcript::agent_app::agent_turn_text(std::slice::from_ref(&msg)),
                follow_up: Some(FollowUpBehavior::Queue),
                agent_messages: vec![msg],
                ..Default::default()
            }
        })
        .collect();
    fixture
        .save(
            &parent,
            None,
            super::super::fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;

    let eng = engine(fixture, ScriptedHarness::new(script)).await;
    eng.core()
        .command(
            "sessions.queue.resume",
            json!({ "sessionId": "bot-parent" }),
            CommandContext::system(CommandId("resume-bot".to_owned()), MINIBOT_APP),
        )
        .await
        .unwrap();
    let done = eng
        .until("bot-parent", "minibot queue settled", |v| {
            !v.session.busy && v.session.queued_messages.is_empty()
        })
        .await;
    assert_eq!(delivered_ids(&done), ["bot-d-0", "bot-d-1", "bot-d-2"]);
    let calls = eng.harness.calls();
    assert_eq!(
        submits(&calls).len(),
        4,
        "MiniBot must keep per-entry dispatch (CONTINUE + 3 turns)"
    );
    eng.stop().await;
}
