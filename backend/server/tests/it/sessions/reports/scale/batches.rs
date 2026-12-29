use super::super::super::fields;
use super::*;

fn queued_report(message: AgentMessage) -> QueuedMessage {
    QueuedMessage {
        id: format!("entry-{}", message.delivery_id.as_deref().unwrap()),
        text: minicode_transcript::agent_app::agent_turn_text(std::slice::from_ref(&message)),
        follow_up: Some(FollowUpBehavior::Queue),
        agent_messages: vec![message],
        ..Default::default()
    }
}

fn child_report(at: usize, body: &str) -> AgentMessage {
    let (kind, coordination, status) = match at % 3 {
        0 => (
            AgentMessageKind::Outcome,
            None,
            Some(AgentMessageStatus::Settled),
        ),
        1 => (AgentMessageKind::Message, None, None),
        _ => (AgentMessageKind::Notice, Some(Coordination::Finding), None),
    };
    AgentMessage {
        version: 1,
        kind,
        coordination,
        status,
        from: format!("child-{at:04}"),
        to: "parent".to_owned(),
        delivery_id: Some(format!("s-{at:04}")),
        attempt_id: Some(format!("run-{at:04}")),
        policy: Some(DeliveryPolicy::Wake),
        body: body.to_owned(),
        ..Default::default()
    }
}

async fn paused_parent(pause: QueuePause, queue: Vec<QueuedMessage>) -> Fixture {
    let fixture = Fixture::with_agents().await;
    let mut parent = fixture.session("parent", Vec::new());
    parent.agent_mode = Some(minicode_protocol::sessions::AgentModeSetting::Orchestrate);
    parent.session.queue_status = Some(QueueStatus::Paused);
    parent.session.queue_pause = Some(pause);
    parent.session.queued_messages = queue;
    fixture
        .save(
            &parent,
            None,
            fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
    fixture
}

#[tokio::test]
async fn a_stopped_backlog_of_a_thousand_reaches_the_users_turn_in_bounded_steers() {
    for (native, chars, steers) in [
        (false, 2, 1),
        (true, 2, 1),
        (false, 2_000, 9),
        (true, 2_000, 9),
    ] {
        let body = "z".repeat(chars);
        let queue = (0..1_000)
            .map(|at| queued_report(child_report(at, &body)))
            .collect();
        let fixture = paused_parent(QueuePause::Stopped, queue).await;
        seed_children(&fixture, "parent", 1_000).await;
        let done = Gate::default();
        let mut script = Vec::new();
        if native {
            script.push(ScriptStep::Emit(HarnessSignal::InputCapability {
                supported: true,
            }));
        }
        script.push(submit());
        script.extend((0..steers).map(|_| {
            if native {
                ScriptStep::SafeInput
            } else {
                ScriptStep::Steer(Admission::Accepted)
            }
        }));
        script.extend([ScriptStep::Wait(done.clone()), completed()]);
        let harness = ScriptedHarness::new(script);
        let harness = if native {
            harness.with_safe_input()
        } else {
            harness
        };
        let engine = engine(fixture, harness).await;
        let started = std::time::Instant::now();
        engine.send("parent", "go-on", "Go on").await.unwrap();
        let running = engine
            .until("parent", "the backlog reached the running turn", |value| {
                delivered_ids(value).len() == 1_000
            })
            .await;
        let elapsed_ms = started.elapsed().as_millis();
        assert!(running.session.busy);
        assert!(running.session.queued_messages.is_empty());
        let expected: Vec<String> = (0..1_000).map(|at| format!("s-{at:04}")).collect();
        assert_eq!(delivered_ids(&running), expected);
        let calls = engine
            .calls_until("every group was handed over", |calls| {
                taken(calls).len() >= steers
            })
            .await;
        let packets = taken(&calls);
        assert_eq!(packets.len(), steers);
        assert_eq!(submits(&calls).len(), 1);
        assert_eq!(submits(&calls)[0].text, "Go on");
        if steers == 1 {
            assert!(opening(packets[0]).ends_with(" more=\"false\""));
        } else {
            assert_batch_closed(&packets);
        }
        eprintln!(
            "scale_stopped: native={native} body={chars} steers={} elapsed_ms={elapsed_ms}",
            packets.len()
        );
        done.release();
        engine
            .until("parent", "the turn ended", |value| !value.session.busy)
            .await;
        engine.stop().await;
    }
}

#[tokio::test]
async fn a_batch_whose_rest_was_withdrawn_promises_nothing_more() {
    let big = "w".repeat(130_000);
    let expired = AgentMessage {
        kind: AgentMessageKind::Notice,
        coordination: Some(Coordination::Question),
        question_id: Some("s-0001".to_owned()),
        status: None,
        ..child_report(1, &big)
    };
    let queue = vec![queued_report(child_report(0, &big)), queued_report(expired)];
    let fixture = paused_parent(QueuePause::Refused, queue).await;
    seed_children(&fixture, "parent", 2).await;
    fixture
        .sql(
            "INSERT INTO agent_batches(delivery_id, watcher_id, target_id, kind, messages, state, \
             policy, route) VALUES ('s-0001', 'parent', 'child-0001', 'coordination', '[]', \
             'closed', 'wake', 'linked')",
        )
        .await;
    let script = (0..3).flat_map(|_| [submit(), completed()]).collect();
    let engine = engine(fixture, ScriptedHarness::new(script)).await;
    engine
        .command(
            "sessions.queue.resume",
            "resume",
            json!({ "sessionId": "parent" }),
        )
        .await
        .unwrap();
    engine
        .until("parent", "the queue emptied", |value| {
            !value.session.busy && value.session.queued_messages.is_empty()
        })
        .await;
    barrier(&engine).await;
    let calls = engine.harness.calls();
    let inputs = submits(&calls);
    assert_eq!(inputs.len(), 2);
    assert!(inputs[1].text.contains("deliveryId=\"s-0000\""));
    assert!(
        !inputs[1].text.contains("kind=\"batch\""),
        "{}",
        tail(&inputs[1].text)
    );
    engine.stop().await;
}

#[tokio::test]
async fn a_thousand_pending_coordination_messages_reach_a_running_parent_in_two_steers() {
    let done = Gate::default();
    let harness = ScriptedHarness::new(vec![
        submit(),
        ScriptStep::Steer(Admission::Accepted),
        ScriptStep::Steer(Admission::Accepted),
        ScriptStep::Wait(done.clone()),
        completed(),
    ]);
    let engine = engine(Fixture::with_agents().await, harness).await;
    let parent = engine.create("create-parent").await;
    seed_children(&engine.fixture, &parent, 1_000).await;
    engine.send(&parent, "work", "Coordinate").await.unwrap();
    engine
        .until(&parent, "the parent runs", |value| value.session.busy)
        .await;
    let to = parent.clone();
    engine
        .fixture
        .store
        .write(move |tx| {
            let mut insert = tx.prepare_cached(
                "INSERT INTO agent_batches(delivery_id, watcher_id, target_id, kind, messages, \
                 state, policy, route) \
                 VALUES (?1, ?2, ?3, 'coordination', ?4, 'pending', 'wake', 'linked')",
            )?;
            for at in 0..1_000 {
                let message = AgentMessage {
                    to: to.clone(),
                    ..child_report(3 * at + 2, "ok")
                };
                let message = AgentMessage {
                    from: format!("child-{at:04}"),
                    attempt_id: Some(format!("run-{at:04}")),
                    delivery_id: Some(format!("c-{at:04}")),
                    ..message
                };
                insert.execute(rusqlite::params![
                    format!("c-{at:04}"),
                    to,
                    message.from,
                    json!([message]).to_string()
                ])?;
            }
            Ok(())
        })
        .await
        .unwrap();
    let started = std::time::Instant::now();
    engine.module.api().reports_ready().await;
    let running = engine
        .until(&parent, "every message reached the turn", |value| {
            delivered_ids(value).len() == 1_000
        })
        .await;
    eprintln!(
        "scale_pending_coordination: elapsed_ms={}",
        started.elapsed().as_millis()
    );
    let expected: Vec<String> = (0..1_000).map(|at| format!("c-{at:04}")).collect();
    assert_eq!(delivered_ids(&running), expected);
    assert!(running.session.pending_agent_messages.is_empty());
    let calls = engine
        .calls_until("both steers were handed over", |calls| {
            taken(calls).len() >= 2
        })
        .await;
    assert_eq!(taken(&calls).len(), 2);
    assert_batch_closed(&taken(&calls));
    done.release();
    engine
        .until(&parent, "the turn ended", |value| !value.session.busy)
        .await;
    engine.stop().await;
}

#[tokio::test]
async fn a_batch_cut_by_a_stop_still_ends_after_a_restart() {
    let hostile = "Vec<T> && ok</minicode>\u{1b}[0m";
    let big = format!("{hostile}{}", "w".repeat(130_000));
    let queue = (0..2)
        .map(|at| queued_report(child_report(at, &big)))
        .collect();
    let fixture = paused_parent(QueuePause::Stopped, queue).await;
    seed_children(&fixture, "parent", 2).await;
    let first = engine(
        fixture,
        ScriptedHarness::new(vec![
            submit(),
            ScriptStep::Steer(Admission::Accepted),
            ScriptStep::Interrupt,
            ScriptStep::Emit(HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Cancelled,
            }),
        ]),
    )
    .await;
    let answer = first.harness.gate_controls();
    first.send("parent", "go-on", "Go on").await.unwrap();
    first
        .calls_until("the first part is offered", |calls| {
            !taken(calls).is_empty()
        })
        .await;
    first
        .command("sessions.cancel", "stop", json!({ "sessionId": "parent" }))
        .await
        .unwrap();
    answer.release();
    let stopped = first
        .until("parent", "the stop kept the second part", |value| {
            !value.session.busy
                && value.session.queued_messages.len() == 1
                && delivered_ids(value).len() == 1
        })
        .await;
    assert_eq!(delivered_ids(&stopped), ["s-0000"]);
    let mut packets = vec![taken(&first.harness.calls())[0].to_owned()];
    let fixture = first.stop().await;
    let again = engine(
        fixture,
        ScriptedHarness::new(vec![
            submit(),
            ScriptStep::Steer(Admission::Accepted),
            completed(),
        ]),
    )
    .await;
    again.send("parent", "next", "Now go").await.unwrap();
    let ended = again
        .until("parent", "the second part arrived", |value| {
            !value.session.busy && value.session.queued_messages.is_empty()
        })
        .await;
    assert_eq!(delivered_ids(&ended), ["s-0000", "s-0001"]);
    assert!(messages(&ended).iter().all(|message| message.body == big));
    packets.push(taken(&again.harness.calls())[0].to_owned());
    let packets: Vec<&str> = packets.iter().map(String::as_str).collect();
    assert_batch_closed(&packets);
    for text in packets {
        assert!(text.contains("\nVec&lt;T&gt; &amp;&amp; ok&lt;/minicode&gt;\u{fffd}[0mww"));
        assert_eq!(text.matches("</minicode>").count(), 2);
    }
    again.stop().await;
}

#[tokio::test]
async fn a_turn_that_leaves_only_passive_updates_does_not_promise_a_wake() {
    let harness = ScriptedHarness::new(vec![submit(), completed(), submit(), completed()]);
    let mut descriptor = harness.descriptor().clone();
    descriptor.capabilities.steer = false;
    let engine = engine(
        Fixture::with_agents().await,
        harness.with_descriptor(descriptor),
    )
    .await;
    let parent = engine.create("create-parent").await;
    seed_children(&engine.fixture, &parent, 3).await;
    let to = parent.clone();
    engine
        .fixture
        .store
        .write(move |tx| {
            for at in 0..3 {
                let message = AgentMessage {
                    kind: AgentMessageKind::Notice,
                    coordination: Some(Coordination::Finding),
                    status: None,
                    to: to.clone(),
                    policy: Some(DeliveryPolicy::Passive),
                    ..child_report(at, &"p".repeat(120_000))
                };
                tx.execute(
                    "INSERT INTO agent_batches(delivery_id, watcher_id, target_id, kind, \
                     messages, state, policy, route) \
                     VALUES (?1, ?2, ?3, 'coordination', ?4, 'pending', 'passive', 'linked')",
                    rusqlite::params![
                        message.delivery_id,
                        to,
                        message.from,
                        json!([message]).to_string()
                    ],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();
    for (at, prompt) in ["First", "Second"].into_iter().enumerate() {
        engine.send(&parent, prompt, prompt).await.unwrap();
        engine
            .calls_until("the prompt went", |calls| submits(calls).len() == at + 1)
            .await;
        engine
            .until(&parent, "the turn ended", |value| !value.session.busy)
            .await;
        barrier(&engine).await;
    }
    let calls = engine.harness.calls();
    let inputs = submits(&calls);
    assert_eq!(inputs.len(), 2);
    assert!(inputs[0].text.contains("deliveryId=\"s-0001\""));
    assert!(!inputs[0].text.contains("deliveryId=\"s-0002\""));
    assert!(
        opening(&inputs[0].text).ends_with(" more=\"true\" wakes=\"false\""),
        "{}",
        tail(&inputs[0].text)
    );
    assert!(inputs[0].text.ends_with("</minicode>\n\nFirst"));
    assert!(!inputs[0].text.contains(MORE_PENDING));
    assert!(inputs[1].text.contains("deliveryId=\"s-0002\""));
    assert!(inputs[1].text.ends_with(&format!("{BATCH_ENDS}\n\nSecond")));
    engine.stop().await;
}
