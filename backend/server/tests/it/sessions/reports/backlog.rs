use super::*;
use minicode_protocol::sessions::{AutomationSender, Coordination, DeliveryPolicy, QueuedMessage};
use minicode_transcript::continuation::CONTINUE_PROMPT;

mod late_boundary;
mod refusals;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Handoff {
    Steer,
    SafeInput,
}

impl Handoff {
    fn harness(self) -> ScriptedHarness {
        match self {
            Handoff::Steer => ScriptedHarness::new(Vec::new()),
            Handoff::SafeInput => ScriptedHarness::new(Vec::new()).with_safe_input(),
        }
    }

    fn ready(self) -> Vec<ScriptStep> {
        match self {
            Handoff::Steer => Vec::new(),
            Handoff::SafeInput => vec![ScriptStep::Emit(HarnessSignal::InputCapability {
                supported: true,
            })],
        }
    }

    fn takes(self) -> ScriptStep {
        match self {
            Handoff::Steer => ScriptStep::Steer(Admission::Accepted),
            Handoff::SafeInput => ScriptStep::SafeInput,
        }
    }
}

pub(super) fn taken(calls: &[Call]) -> Vec<&str> {
    calls
        .iter()
        .filter_map(|call| match call {
            Call::Steer { input, .. } | Call::SafeInput { input, .. } => Some(input.text.as_str()),
            _ => None,
        })
        .collect()
}

fn requests(value: &HostSession) -> Vec<&str> {
    messages(value)
        .into_iter()
        .filter_map(|message| message.request_id.as_deref())
        .collect()
}

async fn held_after_stop_all(engine: &Engine) -> (String, String) {
    let root = engine.create("create-root").await;
    let worker = attached(engine, &root, 1, "create-worker").await;
    delegate(engine, &root, &worker, "stopped", "Build").await;
    engine
        .until(&worker, "worker running", |value| value.session.busy)
        .await;
    engine
        .command(
            "sessions.cancel",
            "stop-all",
            json!({ "sessionId": root, "agents": true }),
        )
        .await
        .unwrap();
    until_outcomes(engine, "the stopped report waits", |rows| {
        rows.contains(&waiting_passive(&root, &worker))
    })
    .await;
    for (at, request) in ["first", "second"].into_iter().enumerate() {
        delegate(engine, &root, &worker, request, "Build again").await;
        engine
            .until(&root, "the report waits behind the user's stop", |value| {
                value.session.queue_status == Some(QueueStatus::Paused)
                    && value.session.queued_messages.len() == at + 1
            })
            .await;
    }
    (root, worker)
}

fn worker_script() -> Vec<ScriptStep> {
    let mut script = stopped_turn();
    for _ in 0..3 {
        script.extend([submit(), completed()]);
    }
    script
}

#[tokio::test]
async fn the_users_turn_after_stop_all_takes_the_held_reports_and_later_ones_while_it_runs() {
    for handoff in [Handoff::Steer, Handoff::SafeInput] {
        let done = Gate::default();
        let mut root_script = handoff.ready();
        root_script.push(submit());
        root_script.extend((0..2).map(|_| handoff.takes()));
        root_script.extend([ScriptStep::Wait(done.clone()), completed()]);
        let harness = handoff.harness().then(worker_script()).then(root_script);
        let engine = engine(Fixture::with_agents().await, harness).await;
        let (root, worker) = held_after_stop_all(&engine).await;

        engine.send(&root, "root-again", "Go on").await.unwrap();
        let running = engine
            .until(
                &root,
                "the held reports reached the running turn",
                |value| requests(value).len() == 3,
            )
            .await;
        assert!(running.session.busy);
        assert_eq!(requests(&running), ["stopped", "first", "second"]);

        delegate(&engine, &root, &worker, "later", "Once more").await;
        let running = engine
            .until(&root, "a later report reached the same turn", |value| {
                requests(value).len() == 4
            })
            .await;
        assert!(running.session.busy);
        assert_eq!(requests(&running)[3], "later");
        assert!(running.session.queued_messages.is_empty());

        done.release();
        let ended = engine
            .until(&root, "the turn ended", |value| !value.session.busy)
            .await;
        barrier(&engine).await;
        assert_eq!(requests(&ended).len(), 4);
        assert_eq!(taken(&engine.harness.calls()).len(), 2);
        engine.stop().await;
    }
}

#[tokio::test]
async fn reports_a_second_stop_held_back_reach_the_next_turn_once() {
    for resumes in [false, true] {
        let done = Gate::default();
        let mut root_script = stopped_turn();
        root_script.extend([
            submit(),
            Handoff::Steer.takes(),
            ScriptStep::Wait(done.clone()),
            completed(),
        ]);
        let harness = Handoff::Steer
            .harness()
            .then(worker_script())
            .then(root_script);
        let engine = engine(Fixture::with_agents().await, harness).await;
        let (root, _worker) = held_after_stop_all(&engine).await;

        let accept = engine.harness.gate_submits();
        engine.send(&root, "root-again", "Go on").await.unwrap();
        engine
            .calls_until("the user's turn reached the harness", |calls| {
                submits(calls).iter().any(|input| input.text == "Go on")
            })
            .await;
        engine
            .command(
                "sessions.cancel",
                "stop-again",
                json!({ "sessionId": root }),
            )
            .await
            .unwrap();
        accept.release();
        let stopped = engine
            .until(&root, "the second stop", |value| !value.session.busy)
            .await;
        barrier(&engine).await;
        assert_eq!(stopped.session.queue_status, Some(QueueStatus::Paused));
        assert_eq!(stopped.session.queue_pause, Some(QueuePause::Stopped));
        let held: Vec<_> = stopped
            .session
            .queued_messages
            .iter()
            .flat_map(|entry| &entry.agent_messages)
            .filter_map(|message| message.request_id.as_deref())
            .collect();
        assert_eq!(held, ["stopped", "first", "second"]);
        assert!(requests(&stopped).is_empty());
        assert!(taken(&engine.harness.calls()).is_empty());

        if resumes {
            engine
                .command(
                    "sessions.queue.resume",
                    "next",
                    json!({ "sessionId": root }),
                )
                .await
                .unwrap();
        } else {
            engine.send(&root, "next", "Now go").await.unwrap();
        }
        let running = engine
            .until(&root, "the next turn took the reports", |value| {
                requests(value).len() == 3
            })
            .await;
        assert!(running.session.busy);
        assert_eq!(requests(&running), ["stopped", "first", "second"]);
        assert!(running.session.queued_messages.is_empty());
        done.release();
        engine
            .until(&root, "the next turn ended", |value| !value.session.busy)
            .await;
        barrier(&engine).await;
        let calls = engine.harness.calls();
        assert_eq!(taken(&calls).len(), 1);
        let last = if resumes { CONTINUE_PROMPT } else { "Now go" };
        assert_eq!(submits(&calls).last().unwrap().text, last);
        engine.stop().await;
    }
}

#[tokio::test]
async fn a_stop_between_two_reports_keeps_the_second_for_the_next_turn() {
    let settle = Gate::default();
    let harness = Handoff::Steer.harness().then(vec![
        submit(),
        Handoff::Steer.takes(),
        ScriptStep::Interrupt,
        ScriptStep::Wait(settle.clone()),
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        }),
        submit(),
        Handoff::Steer.takes(),
        completed(),
    ]);
    let fixture = Fixture::with_agents().await;
    let queue = ["first", "second"].map(|id| {
        queued(
            id,
            Some(own_packet(report(id, AgentMessageKind::Message, false))),
        )
    });
    save_paused(
        &fixture,
        "root",
        Some(QueuePause::Stopped),
        queue.to_vec(),
        vec![],
    )
    .await;
    let engine = engine(fixture, harness).await;
    let answer = engine.harness.gate_controls();
    engine.send("root", "go-on", "Go on").await.unwrap();
    engine
        .calls_until("the first report is being taken", |calls| {
            taken(calls).len() == 1
        })
        .await;
    engine
        .command("sessions.cancel", "stop", json!({ "sessionId": "root" }))
        .await
        .unwrap();
    answer.release();
    engine
        .until("root", "the first report was accepted", |value| {
            value.session.blocks.iter().any(|block| {
                matches!(&**block, Block::User(user)
                    if user.accepted_at.is_some() && !user.agent_messages.is_empty())
            })
        })
        .await;
    barrier(&engine).await;
    assert_eq!(taken(&engine.harness.calls()).len(), 1);
    settle.release();
    let stopped = engine
        .until("root", "the stop", |value| !value.session.busy)
        .await;
    assert_eq!(stopped.session.queue_pause, Some(QueuePause::Stopped));
    assert_eq!(stopped.session.queued_messages.len(), 1);
    engine.send("root", "next", "Now go").await.unwrap();
    let ended = engine
        .until("root", "the second report reached the next turn", |value| {
            !value.session.busy && value.session.queued_messages.is_empty()
        })
        .await;
    let delivered: Vec<_> = messages(&ended)
        .into_iter()
        .filter_map(|message| message.delivery_id.as_deref())
        .collect();
    assert_eq!(delivered, ["first", "second"]);
    let calls = engine.harness.calls();
    let given = taken(&calls);
    assert_eq!(given.len(), 2);
    assert!(given[1].contains("deliveryId=\"second\""));
    assert!(given[0].ends_with(MORE_PENDING), "{}", tail(given[0]));
    assert!(given[1].ends_with(BATCH_ENDS), "{}", tail(given[1]));
    engine.stop().await;
}

#[tokio::test]
async fn held_reports_reach_the_users_first_turn_after_a_restart() {
    let first = engine(
        Fixture::with_agents().await,
        Handoff::Steer.harness().then(worker_script()),
    )
    .await;
    let (root, _worker) = held_after_stop_all(&first).await;
    let fixture = first.stop().await;
    let done = Gate::default();
    let again = engine(
        fixture,
        Handoff::Steer.harness().then(vec![
            submit(),
            Handoff::Steer.takes(),
            ScriptStep::Wait(done.clone()),
            completed(),
        ]),
    )
    .await;
    barrier(&again).await;
    assert!(submits(&again.harness.calls()).is_empty());
    again.send(&root, "root-again", "Go on").await.unwrap();
    let running = again
        .until(&root, "the held reports reached the turn", |value| {
            requests(value).len() == 3
        })
        .await;
    assert!(running.session.busy);
    assert!(running.session.queued_messages.is_empty());
    again
        .calls_until("the harness was handed both reports", |calls| {
            taken(calls).len() == 1
        })
        .await;
    done.release();
    again
        .until(&root, "the turn ended", |value| !value.session.busy)
        .await;
    assert_eq!(taken(&again.harness.calls()).len(), 1);
    again.stop().await;
}

fn queued(id: &str, message: Option<AgentMessage>) -> QueuedMessage {
    QueuedMessage {
        id: id.to_owned(),
        text: id.to_owned(),
        follow_up: Some(FollowUpBehavior::Queue),
        agent_messages: message.into_iter().collect(),
        ..Default::default()
    }
}

fn report(id: &str, kind: AgentMessageKind, passive: bool) -> AgentMessage {
    AgentMessage {
        version: 1,
        kind,
        from: "worker".to_owned(),
        delivery_id: Some(id.to_owned()),
        attempt_id: Some(format!("{id}-attempt")),
        status: (kind == AgentMessageKind::Outcome).then_some(if passive {
            AgentMessageStatus::Stopped
        } else {
            AgentMessageStatus::Settled
        }),
        policy: Some(if passive {
            DeliveryPolicy::Passive
        } else {
            DeliveryPolicy::Wake
        }),
        body: format!("Body of {id}."),
        ..AgentMessage::default()
    }
}

fn own_packet(message: AgentMessage) -> AgentMessage {
    AgentMessage {
        body: format!("{}{}", message.body, "x".repeat(130_000)),
        ..message
    }
}

fn from_automation(message: AgentMessage) -> AgentMessage {
    AgentMessage {
        automation: Some(AutomationSender {
            id: "nightly".to_owned(),
            name: "Nightly".to_owned(),
        }),
        ..message
    }
}

async fn save_paused(
    fixture: &Fixture,
    id: &str,
    pause: Option<QueuePause>,
    queue: Vec<QueuedMessage>,
    uncertain: Vec<String>,
) {
    let mut value = fixture.session(id, Vec::new());
    value.session.queue_status = Some(QueueStatus::Paused);
    value.session.queue_pause = pause;
    value.session.queued_messages = queue;
    value.session.uncertain_queue_ids = uncertain;
    fixture
        .save(
            &value,
            None,
            super::super::fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
}

#[tokio::test]
async fn a_send_after_its_undo_window_takes_a_mixed_backlog_in_order() {
    use AgentMessageKind::{Message, Outcome};
    for handoff in [Handoff::Steer, Handoff::SafeInput] {
        let mut queue = vec![QueuedMessage {
            agent_messages: vec![
                report("stopped-1", Outcome, true),
                from_automation(report("automation-1", Outcome, false)),
            ],
            ..queued("entry-0", None)
        }];
        let rest = [
            report("m1", Message, false),
            report("m2", Message, false),
            from_automation(report("automation-2", Outcome, false)),
            report("m3", Message, false),
            report("m4", Message, false),
            report("m5", Message, false),
            report("stopped-2", Outcome, true),
        ];
        for message in rest {
            let id = format!("entry-{}", queue.len());
            queue.push(queued(&id, Some(message)));
        }
        let order: Vec<String> = queue
            .iter()
            .flat_map(|entry| &entry.agent_messages)
            .filter_map(|message| message.delivery_id.clone())
            .collect();
        let steers = 4;
        let fixture = Fixture::with_agents().await;
        save_paused(&fixture, "root", Some(QueuePause::Stopped), queue, vec![]).await;
        let done = Gate::default();
        let mut script = handoff.ready();
        script.push(submit());
        script.extend((0..steers).map(|_| handoff.takes()));
        script.extend([ScriptStep::Wait(done.clone()), completed()]);
        let engine = engine(fixture, handoff.harness().then(script)).await;
        engine
            .command(
                "sessions.send",
                "go-on",
                json!({ "sessionId": "root", "text": "Go on", "undoMs": 50 }),
            )
            .await
            .unwrap();
        let running = engine
            .until("root", "the whole backlog reached the turn", |value| {
                messages(value).len() == order.len()
            })
            .await;
        assert!(running.session.busy);
        assert!(running.session.queued_messages.is_empty());
        let shown: Vec<_> = messages(&running)
            .into_iter()
            .filter_map(|message| message.delivery_id.clone())
            .collect();
        assert_eq!(shown, order);
        let calls = engine
            .calls_until("the harness was handed every group", |calls| {
                taken(calls).len() >= steers
            })
            .await;
        let given = taken(&calls);
        assert_eq!(given.len(), steers);
        assert!(given.iter().all(|text| !text.contains(PARTIAL)));
        let given = given.join("\n");
        let mut rest = given.as_str();
        for id in &order {
            let marker = format!("Body of {id}.");
            assert_eq!(given.matches(&marker).count(), 1, "{id}");
            rest = rest.split_once(&marker).expect("out of order").1;
        }
        done.release();
        engine
            .until("root", "the turn ended", |value| !value.session.busy)
            .await;
        barrier(&engine).await;
        assert_eq!(submits(&engine.harness.calls()).len(), 1);
        engine.stop().await;
    }
}

#[tokio::test]
async fn a_users_turn_releases_no_pause_that_covers_more_than_a_stop_over_reports() {
    use AgentMessageKind::{Message, Notice, Outcome, Task};
    let outcome = || queued("report", Some(report("report", Outcome, false)));
    let waits = |message| vec![outcome(), queued("other", Some(message))];
    let followup = AgentMessage {
        coordination: Some(Coordination::Followup),
        ..report("followup", Notice, false)
    };
    let after_turn = AgentMessage {
        queue_after_turn: true,
        ..report("after-turn", Message, false)
    };
    let automation = from_automation(report("automation", Message, false));
    let automation_task = from_automation(report("automation-task", Task, false));
    let stopped = Some(QueuePause::Stopped);
    let cases = [
        (
            "users",
            stopped,
            vec![outcome(), queued("mine", None)],
            vec![],
        ),
        ("task", stopped, waits(report("task", Task, false)), vec![]),
        ("followup", stopped, waits(followup), vec![]),
        ("after-turn", stopped, waits(after_turn), vec![]),
        ("automation", stopped, waits(automation), vec![]),
        ("automation-task", stopped, waits(automation_task), vec![]),
        (
            "refused",
            Some(QueuePause::Refused),
            vec![outcome()],
            vec![],
        ),
        ("edit", Some(QueuePause::Edit), vec![outcome()], vec![]),
        ("unnamed", None, vec![outcome()], vec![]),
        ("uncertain", stopped, vec![outcome()], vec!["report"]),
    ];
    let fixture = Fixture::with_agents().await;
    for (name, pause, queue, uncertain) in &cases {
        let uncertain = uncertain.iter().map(|id: &&str| (*id).to_owned()).collect();
        save_paused(&fixture, name, *pause, queue.clone(), uncertain).await;
    }
    let harness = cases
        .iter()
        .fold(ScriptedHarness::new(Vec::new()), |harness, _| {
            harness.then(vec![submit(), completed()])
        });
    let engine = engine(fixture, harness).await;
    for (name, pause, queue, _) in &cases {
        engine
            .send(name, &format!("{name}-turn"), "Go on")
            .await
            .unwrap();
        let ended = engine
            .until(name, "the user's own turn ended", |value| {
                !value.session.busy && !value.session.blocks.is_empty()
            })
            .await;
        barrier(&engine).await;
        assert_eq!(
            ended.session.queue_status,
            Some(QueueStatus::Paused),
            "{name}"
        );
        assert_eq!(ended.session.queue_pause, *pause, "{name}");
        assert_eq!(&ended.session.queued_messages, queue, "{name}");
    }
    assert_eq!(submits(&engine.harness.calls()).len(), cases.len());
    assert!(taken(&engine.harness.calls()).is_empty());
    engine.stop().await;
}

#[tokio::test]
async fn only_the_users_own_turn_releases_reports() {
    let fixture = Fixture::with_agents().await;
    let queue = vec![queued(
        "report",
        Some(report("report", AgentMessageKind::Outcome, false)),
    )];
    save_paused(
        &fixture,
        "root",
        Some(QueuePause::Stopped),
        queue.clone(),
        vec![],
    )
    .await;
    let harness = ScriptedHarness::new(vec![submit(), completed()]);
    let engine = engine(fixture, harness).await;
    engine
        .core()
        .command(
            "sessions.send",
            json!({ "sessionId": "root", "text": "Nightly check" }),
            CommandContext {
                user_origin: true,
                messages: vec![from_automation(AgentMessage {
                    version: 1,
                    kind: AgentMessageKind::Message,
                    from: "root".to_owned(),
                    body: "Nightly check".to_owned(),
                    ..AgentMessage::default()
                })],
                ..CommandContext::system(CommandId("nightly".to_owned()), AppId::MINICODE)
            },
        )
        .await
        .unwrap();
    let ended = engine
        .until("root", "the automation's turn ended", |value| {
            !value.session.busy && !value.session.blocks.is_empty()
        })
        .await;
    barrier(&engine).await;
    assert_eq!(ended.session.queue_status, Some(QueueStatus::Paused));
    assert_eq!(ended.session.queued_messages, queue);
    assert!(taken(&engine.harness.calls()).is_empty());
    engine.stop().await;
}

#[tokio::test]
async fn a_stop_leaves_a_refused_queue_refused() {
    let fixture = Fixture::with_agents().await;
    let queue = vec![queued("mine", None)];
    save_paused(
        &fixture,
        "refused",
        Some(QueuePause::Refused),
        queue,
        vec![],
    )
    .await;
    let engine = engine(fixture, ScriptedHarness::new(stopped_turn())).await;
    engine.send("refused", "turn", "Go on").await.unwrap();
    engine
        .command("sessions.cancel", "stop", json!({ "sessionId": "refused" }))
        .await
        .unwrap();
    let stopped = engine
        .until("refused", "the stop", |value| {
            !value.session.busy && !value.session.blocks.is_empty()
        })
        .await;
    assert_eq!(stopped.session.queue_pause, Some(QueuePause::Refused));
    engine.stop().await;
}
