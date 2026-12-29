use super::super::super::fields;
use super::super::team_revocation::HoldMixedPreparation;
use super::*;

mod budget;
mod close;
mod orchestration;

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

fn question(at: usize, body: &str) -> AgentMessage {
    AgentMessage {
        kind: AgentMessageKind::Notice,
        coordination: Some(Coordination::Question),
        question_id: Some(format!("s-{at:04}")),
        status: None,
        ..child_report(at, body)
    }
}

fn passive_update(at: usize, to: &str, body: &str) -> AgentMessage {
    AgentMessage {
        kind: AgentMessageKind::Notice,
        coordination: Some(Coordination::Finding),
        status: None,
        to: to.to_owned(),
        policy: Some(DeliveryPolicy::Passive),
        ..child_report(at, body)
    }
}

pub(in super::super) async fn record_report(
    fixture: &Fixture,
    message: &AgentMessage,
    state: &'static str,
) {
    record_reports(fixture, vec![message.clone()], state).await
}

async fn record_reports(fixture: &Fixture, messages: Vec<AgentMessage>, state: &'static str) {
    fixture
        .store
        .write(move |tx| {
            for message in messages {
                let policy = match message.policy {
                    Some(DeliveryPolicy::Passive) => "passive",
                    _ => "wake",
                };
                tx.execute(
                    "INSERT INTO agent_batches(delivery_id, watcher_id, target_id, kind, messages, \
                 state, policy, route) \
                 VALUES (?1, ?2, ?3, 'coordination', ?4, ?5, ?6, 'linked')",
                    rusqlite::params![
                        message.delivery_id,
                        message.to,
                        message.from,
                        json!([message]).to_string(),
                        state,
                        policy
                    ],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();
}

async fn close_question(engine: &Engine, id: &str) {
    engine
        .fixture
        .sql(&format!(
            "UPDATE agent_batches SET state = 'closed' WHERE delivery_id = '{id}'"
        ))
        .await;
}

async fn resume(engine: &Engine) {
    engine
        .command(
            "sessions.queue.resume",
            "resume",
            json!({ "sessionId": "parent" }),
        )
        .await
        .unwrap();
}

async fn until_drained(engine: &Engine) -> HostSession {
    let drained = engine
        .until("parent", "the queue emptied", |value| {
            !value.session.busy && value.session.queued_messages.is_empty()
        })
        .await;
    barrier(engine).await;
    drained
}

fn turns(count: usize) -> ScriptedHarness {
    ScriptedHarness::new((0..count).flat_map(|_| [submit(), completed()]).collect())
}

async fn preparing_engine(
    fixture: Fixture,
    preparation: Arc<HoldMixedPreparation>,
    harness: ScriptedHarness,
) -> Engine {
    Engine::wired(
        fixture,
        harness,
        Clock::system(),
        Wiring {
            agents: Some(Arc::new(Ledger::new())),
            preparer: Some(preparation),
            ..Default::default()
        },
    )
    .await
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
        let started = Instant::now();
        engine.send("parent", "go-on", "Go on").await.unwrap();
        let running = until_delivered(&engine, "parent", 1_000, |_| true).await;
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
        record(
            &format!("scale_stopped native={native} body={chars}"),
            &packets,
            started,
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
    let expired = question(1, &big);
    let queue = vec![
        queued_report(child_report(0, &big)),
        queued_report(expired.clone()),
    ];
    let fixture = paused_parent(QueuePause::Refused, queue).await;
    seed_children(&fixture, "parent", 2).await;
    record_report(&fixture, &expired, "closed").await;
    let engine = engine(fixture, turns(3)).await;
    resume(&engine).await;
    until_drained(&engine).await;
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
    let started = Instant::now();
    engine.module.api().reports_ready().await;
    let running = until_delivered(&engine, &parent, 1_000, |_| true).await;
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
    record("scale_pending_coordination", &taken(&calls), started);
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
    for at in 0..3 {
        let update = passive_update(at, &parent, &"p".repeat(120_000));
        record_report(&engine.fixture, &update, "pending").await;
    }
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

#[tokio::test]
async fn a_withdrawn_question_does_not_wake_the_parent_for_a_passive_update() {
    let (update, asked) = (passive_update(0, "parent", "fyi"), question(1, "Which?"));
    let queue = vec![queued_report(update.clone()), queued_report(asked.clone())];
    let fixture = paused_parent(QueuePause::Refused, queue).await;
    seed_children(&fixture, "parent", 2).await;
    record_report(&fixture, &update, "accepted").await;
    record_report(&fixture, &asked, "closed").await;
    let engine = engine(fixture, turns(3)).await;
    resume(&engine).await;
    until_drained(&engine).await;
    let calls = engine.harness.calls();
    assert_eq!(submits(&calls).len(), 1, "{:?}", submits(&calls));
    engine.send("parent", "next", "Next").await.unwrap();
    let heard = until_drained(&engine).await;
    let calls = engine.harness.calls();
    let inputs = submits(&calls);
    assert_eq!(inputs.len(), 2);
    assert!(inputs[1].text.contains("deliveryId=\"s-0000\""));
    assert!(inputs[1].text.ends_with("\n\nNext"));
    assert_eq!(delivered_ids(&heard), ["s-0000"]);
    engine.stop().await;
}

#[tokio::test]
async fn a_question_withdrawn_while_preparing_only_leaves_an_update_that_had_its_own_wake() {
    for woken in [false, true] {
        let update = passive_update(0, "parent", "fyi");
        let asked = question(1, "WITHDRAWN_WHILE_PREPARING");
        let mut first = queued_report(update.clone());
        if woken {
            first.id = format!("report-wake:{}", first.id);
        }
        let queue = vec![first, queued_report(asked.clone())];
        let fixture = paused_parent(QueuePause::Refused, queue).await;
        seed_children(&fixture, "parent", 2).await;
        record_report(&fixture, &update, "accepted").await;
        record_report(&fixture, &asked, "accepted").await;
        let preparation = HoldMixedPreparation::new("WITHDRAWN_WHILE_PREPARING");
        let engine = preparing_engine(fixture, preparation.clone(), turns(3)).await;
        resume(&engine).await;
        tokio::time::timeout(WAIT, preparation.started.released())
            .await
            .unwrap();
        close_question(&engine, "s-0001").await;
        preparation.finish.release();
        let settled = until_drained(&engine).await;
        let calls = engine.harness.calls();
        let inputs = submits(&calls);
        assert!(!inputs.iter().any(|input| input.text.contains("WITHDRAWN")));
        if woken {
            assert_eq!(inputs.len(), 2);
            assert!(inputs[1].text.contains("deliveryId=\"s-0000\""));
            assert_eq!(delivered_ids(&settled), ["s-0000"]);
        } else {
            assert_eq!(inputs.len(), 1, "{inputs:?}");
            assert!(delivered_ids(&settled).is_empty());
            engine.send("parent", "next", "Next").await.unwrap();
            let heard = until_drained(&engine).await;
            let calls = engine.harness.calls();
            let last = submits(&calls)[1].text.clone();
            assert!(last.contains("deliveryId=\"s-0000\"") && last.ends_with("Next"));
            assert_eq!(delivered_ids(&heard), ["s-0000"]);
        }
        engine.stop().await;
    }
}

#[tokio::test]
async fn a_withdrawn_middle_report_neither_splits_nor_ends_the_batch_early() {
    let live = "w".repeat(70_000);
    let asked = question(2, &"q".repeat(130_000));
    let queue = vec![
        queued_report(child_report(0, &live)),
        queued_report(child_report(1, &live)),
        queued_report(asked.clone()),
        queued_report(child_report(3, &live)),
        queued_report(child_report(4, &live)),
    ];
    let fixture = paused_parent(QueuePause::Refused, queue).await;
    seed_children(&fixture, "parent", 5).await;
    record_report(&fixture, &asked, "closed").await;
    let engine = engine(fixture, turns(4)).await;
    resume(&engine).await;
    let heard = until_drained(&engine).await;
    let calls = engine.harness.calls();
    let packets: Vec<&str> = submits(&calls)[1..]
        .iter()
        .map(|input| input.text.as_str())
        .collect();
    assert_batch_closed(&packets);
    assert_eq!(packets.len(), 2);
    assert!(opening(packets[0]).contains(" updates=\"3\""));
    assert!(opening(packets[1]).contains(" updates=\"1\""));
    assert_eq!(
        delivered_ids(&heard),
        ["s-0000", "s-0001", "s-0003", "s-0004"]
    );
    engine.stop().await;
}

#[tokio::test]
async fn a_part_that_shrinks_while_preparing_still_announces_its_rest() {
    let asked = question(0, &format!("WITHDRAWN{}", "q".repeat(100_000)));
    let queue = vec![
        queued_report(asked.clone()),
        queued_report(child_report(1, &"w".repeat(70_000))),
        queued_report(child_report(3, &"w".repeat(100_000))),
    ];
    let fixture = paused_parent(QueuePause::Refused, queue).await;
    seed_children(&fixture, "parent", 4).await;
    record_report(&fixture, &asked, "accepted").await;
    let preparation = HoldMixedPreparation::new("WITHDRAWN");
    let engine = preparing_engine(fixture, preparation.clone(), turns(3)).await;
    resume(&engine).await;
    tokio::time::timeout(WAIT, preparation.started.released())
        .await
        .unwrap();
    close_question(&engine, "s-0000").await;
    preparation.finish.release();
    let heard = until_drained(&engine).await;
    let calls = engine.harness.calls();
    let packets: Vec<&str> = submits(&calls)[1..]
        .iter()
        .map(|input| input.text.strip_prefix("[prepared]\n").unwrap())
        .collect();
    assert_eq!(packets.len(), 2);
    assert_batch_closed(&packets);
    assert_eq!(delivered_ids(&heard), ["s-0001", "s-0003"]);
    engine.stop().await;
}

#[tokio::test]
async fn updates_wait_when_the_prompt_leaves_no_room_for_the_batch_element() {
    for count in [1, 2] {
        let harness = turns(2);
        let mut descriptor = harness.descriptor().clone();
        descriptor.capabilities.steer = false;
        let engine = engine(
            Fixture::with_agents().await,
            harness.with_descriptor(descriptor),
        )
        .await;
        let parent = engine.create("create-parent").await;
        seed_children(&engine.fixture, &parent, count).await;
        let updates: Vec<AgentMessage> = (0..count)
            .map(|at| passive_update(at, &parent, "fyi"))
            .collect();
        for update in &updates {
            record_report(&engine.fixture, update, "pending").await;
        }
        let envelope = minicode_transcript::agent_app::agent_turn_text(&updates[..1]);
        let prompt = "u".repeat(256_000 - 2 - envelope.chars().count());
        for (at, text) in [prompt.as_str(), "Second"].into_iter().enumerate() {
            engine
                .send(&parent, &format!("send-{at}"), text)
                .await
                .unwrap();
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
        if count == 1 {
            assert_eq!(inputs[0].text, format!("{envelope}\n\n{prompt}"));
            assert_eq!(inputs[0].text.chars().count(), 256_000);
            assert_eq!(inputs[1].text, "Second");
        } else {
            assert!(
                inputs[0].text == prompt,
                "{}",
                inputs[0].text.chars().count()
            );
            assert!(opening(&inputs[1].text).contains(" updates=\"2\""));
            assert!(inputs[1].text.ends_with(&format!("{BATCH_ENDS}\n\nSecond")));
        }
        engine.stop().await;
    }
}

#[tokio::test]
async fn a_steer_sent_while_the_only_wake_is_withdrawn_starts_the_next_turn_once() {
    steer_beside_a_withdrawn_wake(false).await;
}

#[tokio::test]
async fn a_safe_input_sent_while_the_only_wake_is_withdrawn_starts_the_next_turn_once() {
    steer_beside_a_withdrawn_wake(true).await;
}

async fn steer_beside_a_withdrawn_wake(native: bool) {
    for stopped in [false, true] {
        let update = passive_update(0, "parent", "fyi");
        let asked = question(1, "WITHDRAWN_BESIDE_A_STEER");
        let queue = vec![queued_report(update.clone()), queued_report(asked.clone())];
        let fixture = paused_parent(QueuePause::Refused, queue).await;
        seed_children(&fixture, "parent", 2).await;
        record_report(&fixture, &update, "accepted").await;
        record_report(&fixture, &asked, "accepted").await;
        let preparation = HoldMixedPreparation::new("WITHDRAWN_BESIDE_A_STEER");
        let mut script = Vec::new();
        if native {
            script.push(ScriptStep::Emit(HarnessSignal::InputCapability {
                supported: true,
            }));
        }
        script.extend((0..4).flat_map(|_| [submit(), completed()]));
        let harness = ScriptedHarness::new(script);
        let harness = if native {
            harness.with_safe_input()
        } else {
            harness
        };
        let engine = preparing_engine(fixture, preparation.clone(), harness).await;
        resume(&engine).await;
        tokio::time::timeout(WAIT, preparation.started.released())
            .await
            .unwrap();
        for (id, text) in [("steer-1", "Also do this"), ("steer-2", "And that")] {
            engine
                .command(
                    "sessions.steer",
                    id,
                    json!({ "sessionId": "parent", "text": text }),
                )
                .await
                .unwrap();
        }
        let mut order = vec!["Also do this".to_owned(), "And that".to_owned()];
        if native {
            let waiting = engine.fixture.find("parent").await.unwrap();
            let queue = &waiting.session.queued_messages;
            order = queue.iter().map(|entry| entry.text.clone()).collect();
        }
        close_question(&engine, "s-0001").await;
        if stopped {
            engine
                .command("sessions.cancel", "stop", json!({ "sessionId": "parent" }))
                .await
                .unwrap();
        }
        preparation.finish.release();
        if stopped {
            let kept = engine
                .until("parent", "the stop kept the steers", |value| {
                    !value.session.busy && value.session.queued_messages.len() == 2
                })
                .await;
            barrier(&engine).await;
            assert_eq!(kept.session.queue_status, Some(QueueStatus::Paused));
            assert_eq!(kept.session.queue_pause, Some(QueuePause::Stopped));
            assert_eq!(submits(&engine.harness.calls()).len(), 1);
            engine.stop().await;
            continue;
        }
        let heard = engine
            .until("parent", "both steers ran", |value| {
                let users = |text: &str| {
                    value.session.blocks.iter().any(|block| {
                        matches!(&**block, Block::User(user) if user.text == text
                            && user.turn.as_ref().is_some_and(|turn| turn.ended_at.is_some()))
                    })
                };
                !value.session.busy
                    && value.session.queued_messages.is_empty()
                    && users("Also do this")
                    && users("And that")
            })
            .await;
        barrier(&engine).await;
        let calls = engine.harness.calls();
        let inputs = submits(&calls);
        assert_eq!(inputs.len(), 3, "native={native} {inputs:?}");
        assert!(taken(&calls).is_empty());
        assert_eq!(order.len(), 2);
        for (input, text) in inputs[1..].iter().zip(&order) {
            assert!(input.text.ends_with(text.as_str()), "{}", input.text);
        }
        assert!(!inputs.iter().any(|input| input.text.contains("WITHDRAWN")));
        assert!(inputs[1].text.contains("deliveryId=\"s-0000\""));
        assert_eq!(delivered_ids(&heard), ["s-0000"]);
        assert!(heard.session.uncertain_queue_ids.is_empty());
        engine.stop().await;
    }
}

#[tokio::test]
async fn a_split_steer_that_shrinks_before_its_first_handoff_still_announces_its_rest() {
    split_shrinks_before_its_first_handoff(false).await;
}

#[tokio::test]
async fn a_split_safe_input_that_shrinks_before_its_first_handoff_still_announces_its_rest() {
    split_shrinks_before_its_first_handoff(true).await;
}

async fn split_shrinks_before_its_first_handoff(native: bool) {
    for tail_withdrawn in [false, true] {
        let preparation = HoldMixedPreparation::new("Coordinate");
        let mut script = Vec::new();
        if native {
            script.push(ScriptStep::Emit(HarnessSignal::InputCapability {
                supported: true,
            }));
        }
        script.push(submit());
        script.extend((0..2).map(|_| {
            if native {
                ScriptStep::SafeInput
            } else {
                ScriptStep::Steer(Admission::Accepted)
            }
        }));
        let harness = ScriptedHarness::new(script);
        let harness = if native {
            harness.with_safe_input()
        } else {
            harness
        };
        let engine =
            preparing_engine(Fixture::with_agents().await, preparation.clone(), harness).await;
        let parent = engine.create("create-parent").await;
        seed_children(&engine.fixture, &parent, 5).await;
        engine.send(&parent, "work", "Coordinate").await.unwrap();
        tokio::time::timeout(WAIT, preparation.started.released())
            .await
            .unwrap();
        let questions = [70_000, 70_000, 100_000, 70_000, 70_000]
            .into_iter()
            .enumerate()
            .map(|(at, chars)| AgentMessage {
                to: parent.clone(),
                ..question(at, &"q".repeat(chars))
            })
            .collect();
        record_reports(&engine.fixture, questions, "pending").await;
        engine.module.api().reports_ready().await;
        engine
            .until(&parent, "the first part waits", |value| {
                let waiting = value
                    .session
                    .queued_messages
                    .iter()
                    .map(|entry| entry.agent_messages.len())
                    .chain(
                        value
                            .session
                            .blocks
                            .iter()
                            .filter_map(|block| match &**block {
                                Block::User(user) => Some(user.agent_messages.len()),
                                _ => None,
                            }),
                    )
                    .max();
                waiting == Some(3)
            })
            .await;
        close_question(&engine, "s-0002").await;
        if tail_withdrawn {
            close_question(&engine, "s-0003").await;
            close_question(&engine, "s-0004").await;
        }
        preparation.finish.release();
        let parts = if tail_withdrawn { 1 } else { 2 };
        let calls = engine
            .calls_until("every part was handed over", |calls| {
                taken(calls).len() == parts
            })
            .await;
        let packets: Vec<&str> = taken(&calls)
            .into_iter()
            .map(|text| text.strip_prefix("[prepared]\n").unwrap_or(text))
            .collect();
        assert_batch_closed(&packets);
        assert!(opening(packets[0]).contains(" updates=\"2\""));
        let expected: &[&str] = if tail_withdrawn {
            &["s-0000", "s-0001"]
        } else {
            &["s-0000", "s-0001", "s-0003", "s-0004"]
        };
        engine
            .until(&parent, "every live question arrived", |value| {
                delivered_ids(value) == expected
            })
            .await;
        barrier(&engine).await;
        assert_eq!(taken(&engine.harness.calls()).len(), parts);
        engine.stop().await;
    }
}
