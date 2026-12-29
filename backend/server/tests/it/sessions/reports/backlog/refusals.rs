use super::super::bounds;
use super::*;

async fn saved_backlog(ids: &[&str]) -> Fixture {
    let fixture = Fixture::with_agents().await;
    let queue = ids
        .iter()
        .map(|id| {
            let message = own_packet(report(id, AgentMessageKind::Message, false));
            queued(id, Some(message))
        })
        .collect();
    save_paused(&fixture, "root", Some(QueuePause::Stopped), queue, vec![]).await;
    fixture
}

async fn paused_backlog(harness: ScriptedHarness, ids: &[&str]) -> Engine {
    engine(saved_backlog(ids).await, harness).await
}

async fn first_report_offered(engine: &Engine) {
    engine
        .calls_until("the first report is offered", |calls| {
            !taken(calls).is_empty()
        })
        .await;
}

fn offered(calls: &[Call], ids: &[&str]) -> Vec<(&'static str, String)> {
    calls
        .iter()
        .filter_map(|call| match call {
            Call::Steer { input, .. } => Some(("steer", &input.text)),
            Call::Submit { input, .. } => Some(("turn", &input.text)),
            _ => None,
        })
        .flat_map(|(how, text)| {
            ids.iter()
                .filter(|id| text.contains(&format!("deliveryId=\"{id}\"")))
                .map(move |id| (how, (*id).to_owned()))
                .collect::<Vec<_>>()
        })
        .collect()
}

fn order(expected: &[(&'static str, &str)]) -> Vec<(&'static str, String)> {
    expected
        .iter()
        .map(|(how, id)| (*how, (*id).to_owned()))
        .collect()
}

#[tokio::test]
async fn reports_stay_behind_one_the_running_turn_refused() {
    let end = Gate::default();
    let mut script = vec![
        submit(),
        ScriptStep::Steer(Admission::rejected("busy")),
        ScriptStep::Wait(end.clone()),
        completed(),
    ];
    script.extend((0..4).flat_map(|_| [submit(), completed()]));
    let harness = Handoff::Steer.harness().then(script);
    let engine = paused_backlog(harness, &["finding", "outcome", "third"]).await;
    let worker = attached(&engine, "root", 1, "create-worker").await;
    engine.send("root", "go-on", "Go on").await.unwrap();
    first_report_offered(&engine).await;
    bounds::publish_findings(&engine, "root", &[(&worker, "attempt", "later")]).await;
    engine
        .until(
            "root",
            "a later report queues behind the refusal",
            |value| {
                value
                    .session
                    .queued_messages
                    .iter()
                    .any(|entry| entry.agent_messages[0].delivery_id.as_deref() == Some("later"))
            },
        )
        .await;
    end.release();
    engine
        .until("root", "every report went", |value| {
            !value.session.busy && value.session.queued_messages.is_empty()
        })
        .await;
    assert_eq!(
        offered(
            &engine.harness.calls(),
            &["finding", "outcome", "third", "later"]
        ),
        order(&[
            ("steer", "finding"),
            ("turn", "finding"),
            ("turn", "outcome"),
            ("turn", "third"),
            ("turn", "later"),
        ])
    );
    engine.stop().await;
}

#[tokio::test]
async fn reports_wait_for_the_answer_to_one_the_ended_turn_was_offered() {
    let answers = [
        (
            Admission::rejected("the turn is over"),
            order(&[
                ("steer", "finding"),
                ("turn", "finding"),
                ("turn", "outcome"),
                ("turn", "third"),
            ]),
        ),
        (
            Admission::Accepted,
            order(&[("steer", "finding"), ("turn", "outcome"), ("turn", "third")]),
        ),
        (
            Admission::Unknown {
                reason: "no answer".to_owned(),
            },
            order(&[("steer", "finding"), ("turn", "outcome"), ("turn", "third")]),
        ),
    ];
    for (answer, expected) in answers {
        let mut script = vec![submit(), ScriptStep::Steer(answer), completed()];
        script.extend((0..3).flat_map(|_| [submit(), completed()]));
        let harness = Handoff::Steer.harness().then(script);
        let engine = paused_backlog(harness, &["finding", "outcome", "third"]).await;
        let answered = engine.harness.gate_controls();
        engine.send("root", "go-on", "Go on").await.unwrap();
        first_report_offered(&engine).await;
        engine
            .until("root", "the turn ended first", |value| {
                value.session.blocks.iter().any(|block| {
                    matches!(&**block, Block::User(user) if user.id == "go-on"
                        && user.turn.as_ref().is_some_and(|turn| turn.ended_at.is_some()))
                })
            })
            .await;
        barrier(&engine).await;
        assert_eq!(submits(&engine.harness.calls()).len(), 1);
        answered.release();
        engine
            .until("root", "every report went", |value| {
                !value.session.busy && value.session.queued_messages.is_empty()
            })
            .await;
        assert_eq!(
            offered(&engine.harness.calls(), &["finding", "outcome", "third"]),
            expected
        );
        engine.stop().await;
    }
}

fn stopped_before_the_answer() -> Vec<ScriptStep> {
    vec![
        submit(),
        ScriptStep::Steer(Admission::rejected("the turn is over")),
        ScriptStep::Interrupt,
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        }),
    ]
}

async fn stop_with_a_report_offered(engine: &Engine) {
    engine.send("root", "go-on", "Go on").await.unwrap();
    first_report_offered(engine).await;
    engine
        .command("sessions.cancel", "stop", json!({ "sessionId": "root" }))
        .await
        .unwrap();
    engine
        .until("root", "the stop", |value| !value.session.busy)
        .await;
}

#[tokio::test]
async fn a_refusal_that_arrives_in_the_next_turn_keeps_the_reports_in_order() {
    let end = Gate::default();
    let mut script = stopped_before_the_answer();
    script.push(submit());
    script.extend((0..2).map(|_| Handoff::Steer.takes()));
    script.extend([ScriptStep::Wait(end.clone()), completed()]);
    let harness = Handoff::Steer.harness().then(script);
    let engine = paused_backlog(harness, &["finding", "outcome"]).await;
    let answered = engine.harness.gate_controls();
    stop_with_a_report_offered(&engine).await;
    engine.send("root", "next", "Now go").await.unwrap();
    engine
        .calls_until("the next turn started", |calls| submits(calls).len() == 2)
        .await;
    barrier(&engine).await;
    assert_eq!(taken(&engine.harness.calls()).len(), 1);
    answered.release();
    engine
        .calls_until("both reports reached the next turn", |calls| {
            taken(calls).len() == 3
        })
        .await;
    end.release();
    let ended = engine
        .until("root", "the next turn ended", |value| !value.session.busy)
        .await;
    assert!(ended.session.queued_messages.is_empty());
    assert_eq!(
        offered(&engine.harness.calls(), &["finding", "outcome"]),
        order(&[
            ("steer", "finding"),
            ("steer", "finding"),
            ("steer", "outcome"),
        ])
    );
    let shown: Vec<_> = messages(&ended)
        .into_iter()
        .filter_map(|message| message.delivery_id.as_deref())
        .collect();
    assert_eq!(shown, ["finding", "outcome"]);
    engine.stop().await;
}

async fn queued_again(engine: &Engine) -> Option<QueueStatus> {
    let waiting = engine
        .until("root", "the refused report is queued again", |value| {
            !value.session.queued_messages.is_empty()
        })
        .await;
    barrier(engine).await;
    waiting.session.queue_status
}

async fn next_prompt_takes_it(engine: &Engine, how: &'static str) {
    engine.send("root", "next", "Now go").await.unwrap();
    engine
        .until("root", "the report went", |value| {
            !value.session.busy && value.session.queued_messages.is_empty()
        })
        .await;
    assert_eq!(
        offered(&engine.harness.calls(), &["finding"]),
        order(&[("steer", "finding"), (how, "finding")])
    );
}

#[tokio::test]
async fn a_report_refused_after_the_users_stop_starts_no_turn() {
    let mut script = stopped_before_the_answer();
    script.extend([submit(), Handoff::Steer.takes(), completed()]);
    let harness = Handoff::Steer.harness().then(script);
    let engine = paused_backlog(harness, &["finding"]).await;
    let answered = engine.harness.gate_controls();
    stop_with_a_report_offered(&engine).await;
    answered.release();
    assert_eq!(queued_again(&engine).await, Some(QueueStatus::Paused));
    assert_eq!(submits(&engine.harness.calls()).len(), 1);
    next_prompt_takes_it(&engine, "steer").await;
    engine.stop().await;
}

async fn stop_all_before_report_answer(engine: &Engine) -> Gate {
    let answered = engine.harness.gate_controls();
    engine.send("root", "go-on", "Go on").await.unwrap();
    first_report_offered(engine).await;
    engine
        .until("root", "the turn ended", |value| !value.session.busy)
        .await;
    let worker = attached(engine, "root", 1, "create-worker").await;
    engine.send(&worker, "work", "Build").await.unwrap();
    engine
        .until(&worker, "worker running", |value| value.session.busy)
        .await;
    engine
        .command(
            "sessions.cancel",
            "stop-all",
            json!({ "sessionId": "root", "agents": true }),
        )
        .await
        .unwrap();
    answered
}

#[tokio::test]
async fn an_idle_stop_all_holds_the_backlog_before_a_late_answer_can_drain_it() {
    for answer in [Admission::Accepted, Admission::rejected("turn ended")] {
        let accepted = matches!(answer, Admission::Accepted);
        let mut script = vec![submit(), ScriptStep::Steer(answer), completed(), submit()];
        if !accepted {
            script.push(Handoff::Steer.takes());
        }
        script.push(Handoff::Steer.takes());
        script.push(completed());
        let harness = Handoff::Steer.harness().then(script).then(stopped_turn());
        let engine = paused_backlog(harness, &["finding", "outcome"]).await;
        let answered = stop_all_before_report_answer(&engine).await;
        let held = engine.fixture.find("root").await.unwrap();
        assert_eq!(held.session.queue_pause, Some(QueuePause::Stopped));
        answered.release();
        engine
            .until("root", "the answer settled under the hold", |value| {
                if accepted {
                    value.session.blocks.iter().any(|block| {
                        matches!(&**block, Block::User(user)
                            if user.accepted_at.is_some() && !user.agent_messages.is_empty())
                    })
                } else {
                    value.session.queued_messages.len() == 2
                }
            })
            .await;
        barrier(&engine).await;
        assert_eq!(submits(&engine.harness.calls()).len(), 2);
        engine.send("root", "next", "Now go").await.unwrap();
        let done = engine
            .until("root", "the next prompt took the backlog", |value| {
                !value.session.busy && value.session.queued_messages.is_empty()
            })
            .await;
        let ids: Vec<_> = messages(&done)
            .into_iter()
            .filter_map(|m| m.delivery_id.as_deref())
            .filter(|id| matches!(*id, "finding" | "outcome"))
            .collect();
        assert_eq!(ids, ["finding", "outcome"]);
        engine.stop().await;
    }
}

#[tokio::test]
async fn a_report_refused_after_an_idle_stop_all_starts_no_turn() {
    let script = vec![
        submit(),
        ScriptStep::Steer(Admission::rejected("the turn is over")),
        completed(),
        submit(),
        Handoff::Steer.takes(),
        completed(),
    ];
    let harness = Handoff::Steer.harness().then(script).then(stopped_turn());
    let engine = paused_backlog(harness, &["finding"]).await;
    let answered = stop_all_before_report_answer(&engine).await;
    answered.release();
    assert_eq!(queued_again(&engine).await, Some(QueueStatus::Paused));
    let prompts: Vec<_> = submits(&engine.harness.calls())
        .into_iter()
        .map(|input| input.text.clone())
        .collect();
    assert_eq!(prompts, ["Go on", "Build"]);
    next_prompt_takes_it(&engine, "steer").await;
    engine.stop().await;
}

#[tokio::test]
async fn a_report_refused_after_an_agents_stop_waits_for_the_next_turn() {
    let mut script = stopped_before_the_answer();
    script.extend([submit(), completed(), submit(), completed()]);
    let harness = Handoff::Steer.harness().then(script);
    let fixture = saved_backlog(&["finding"]).await;
    let endpoint = AgentEndpoint {
        socket: fixture.sandbox.root().join("agent.sock"),
        cli: AgentCli::link(
            fixture.sandbox.root().join("agent-bin"),
            PathBuf::from(crate::support::HOST),
        ),
    };
    let wiring = Wiring {
        agents: Some(Arc::new(Ledger::new())),
        agent_endpoint: Some(endpoint),
        ..Wiring::default()
    };
    let engine = Engine::wired(fixture, harness, Clock::system(), wiring).await;
    let answered = engine.harness.gate_controls();
    engine.send("root", "go-on", "Go on").await.unwrap();
    first_report_offered(&engine).await;
    let token = engine
        .harness
        .calls()
        .iter()
        .find_map(|call| match call {
            Call::Open(request) => request.grant.as_ref().map(|grant| grant.token.clone()),
            _ => None,
        })
        .unwrap();
    let core = engine.module.core();
    core.command(
        "sessions.cancel",
        json!({ "sessionId": "root" }),
        CommandContext {
            grant: core.grants().resolve(&token),
            ..CommandContext::system(CommandId("agent-stop".to_owned()), AppId::MINICODE)
        },
    )
    .await
    .unwrap();
    engine
        .until("root", "the stop", |value| !value.session.busy)
        .await;
    answered.release();
    assert_eq!(queued_again(&engine).await, Some(QueueStatus::Active));
    assert_eq!(submits(&engine.harness.calls()).len(), 1);
    next_prompt_takes_it(&engine, "turn").await;
    engine.stop().await;
}

#[tokio::test]
async fn a_users_steer_still_goes_past_a_refused_report() {
    let end = Gate::default();
    let mut script = vec![
        submit(),
        ScriptStep::Steer(Admission::rejected("busy")),
        Handoff::Steer.takes(),
        ScriptStep::Wait(end.clone()),
        completed(),
    ];
    script.extend((0..2).flat_map(|_| [submit(), completed()]));
    let harness = Handoff::Steer.harness().then(script);
    let engine = paused_backlog(harness, &["finding", "outcome"]).await;
    let answered = engine.harness.gate_controls();
    engine.send("root", "go-on", "Go on").await.unwrap();
    first_report_offered(&engine).await;
    engine
        .command(
            "sessions.steer",
            "aside",
            json!({ "sessionId": "root", "text": "Aside" }),
        )
        .await
        .unwrap();
    answered.release();
    let calls = engine
        .calls_until("the user's steer", |calls| taken(calls).len() == 2)
        .await;
    assert_eq!(taken(&calls)[1], "Aside");
    end.release();
    engine
        .until("root", "both reports went", |value| {
            !value.session.busy && value.session.queued_messages.is_empty()
        })
        .await;
    assert_eq!(
        offered(&engine.harness.calls(), &["finding", "outcome"]),
        order(&[
            ("steer", "finding"),
            ("turn", "finding"),
            ("turn", "outcome")
        ])
    );
    engine.stop().await;
}

#[tokio::test]
async fn reports_stay_behind_one_a_safe_input_harness_refused() {
    let mut script = Handoff::SafeInput.ready();
    script.push(submit());
    let harness = Handoff::SafeInput.harness().then(script);
    let engine = paused_backlog(harness, &["finding", "outcome"]).await;
    engine.send("root", "go-on", "Go on").await.unwrap();
    let refused = engine
        .until("root", "the refusal paused the queue", |value| {
            value.session.queue_pause == Some(QueuePause::Refused)
        })
        .await;
    barrier(&engine).await;
    assert_eq!(taken(&engine.harness.calls()).len(), 1);
    let waiting: Vec<_> = refused
        .session
        .queued_messages
        .iter()
        .filter_map(|entry| entry.agent_messages[0].delivery_id.as_deref())
        .collect();
    assert_eq!(waiting, ["finding", "outcome"]);
    engine.stop().await;
}
