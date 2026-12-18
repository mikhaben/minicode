use super::*;
use minicode_protocol::sessions::{TurnQuota, TurnQuotaReason};

pub(super) async fn publish_findings(
    engine: &Engine,
    parent: &str,
    findings: &[(&str, &str, &str)],
) {
    let to = parent.to_owned();
    let messages: Vec<_> = findings
        .iter()
        .map(|(from, attempt, id)| {
            json!({"version":1,"kind":"message","from":from,"to":to,"deliveryId":id,
            "attemptId":attempt,"body":id,"policy":"wake"})
        })
        .collect();
    engine.fixture.store.write(move |tx| {
        for message in messages {
            tx.execute(
                "INSERT INTO agent_batches(delivery_id,watcher_id,target_id,kind,messages,state,policy,route)
                 VALUES (?1,?2,?3,'coordination',?4,'pending','wake','linked')",
                rusqlite::params![message["deliveryId"].as_str(), to, message["from"].as_str(),
                    json!([message]).to_string()],
            )?;
        }
        Ok(())
    }).await.unwrap();
    engine.module.api().reports_ready().await;
}

#[tokio::test]
async fn a_stopped_outcome_cannot_lead_its_already_queued_finding() {
    stopped_outcome_after_finding(false).await;
}

#[tokio::test]
async fn a_stopped_outcome_cannot_ride_owner_work_ahead_of_its_queued_finding() {
    stopped_outcome_after_finding(true).await;
}

async fn stopped_outcome_after_finding(owner_first: bool) {
    let settle = Gate::default();
    let mut parent_script = vec![
        submit(),
        ScriptStep::Emit(HarnessSignal::InputCapability { supported: false }),
        ScriptStep::Wait(settle.clone()),
        completed(),
        submit(),
        completed(),
    ];
    if owner_first {
        parent_script.extend([submit(), completed()]);
    }
    let harness = ScriptedHarness::new(Vec::new())
        .with_safe_input()
        .then(parent_script)
        .then(vec![
            submit(),
            delta("Worker was stopped"),
            ScriptStep::Interrupt,
            ScriptStep::Emit(HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Cancelled,
            }),
        ]);
    let engine = engine(Fixture::with_agents().await, harness).await;
    let parent = engine.create("parent").await;
    let worker = child(&engine, &parent).await;
    engine.send(&parent, "initial", "Coordinate").await.unwrap();
    if owner_first {
        engine
            .command(
                "sessions.queue",
                "owner",
                json!({
                    "sessionId":parent, "text":"Owner work", "followUp":"queue"
                }),
            )
            .await
            .unwrap();
    }
    delegate(&engine, &parent, &worker, "job", "Review").await;
    let active = engine
        .until(&worker, "worker running", |s| s.session.busy)
        .await;
    publish_findings(
        &engine,
        &parent,
        &[(&worker, active.run_id.as_deref().unwrap(), "first-finding")],
    )
    .await;
    engine
        .until(&parent, "finding queued behind the running parent", |s| {
            s.session.queued_messages.iter().any(|q| {
                q.follow_up == Some(FollowUpBehavior::Queue)
                    && q.agent_messages
                        .iter()
                        .any(|m| m.delivery_id.as_deref() == Some("first-finding"))
            })
        })
        .await;
    engine
        .command(
            "sessions.cancel",
            "user-stops-worker",
            json!({"sessionId":worker}),
        )
        .await
        .unwrap();
    until_outcomes(&engine, "stopped outcome stays pending", |rows| {
        rows.contains(&waiting_passive(&parent, &worker))
    })
    .await;
    settle.release();
    let calls = engine
        .calls_until("the parent's report turn is submitted", |calls| {
            submits(calls).len() == if owner_first { 4 } else { 3 }
        })
        .await;
    let inputs = submits(&calls);
    if owner_first {
        assert_eq!(inputs[2].text, "Owner work");
    }
    let text = &inputs.last().unwrap().text;
    assert!(
        text.find("deliveryId=\"first-finding\"").unwrap() < text.find("kind=\"outcome\"").unwrap(),
        "the harness must read the finding before the stopped outcome: {text}"
    );
    engine.stop().await;
}

#[tokio::test]
async fn later_finding_steers_after_a_mixed_native_packet_starts() {
    let first_start = Gate::default();
    let harness = ScriptedHarness::new(vec![
        submit(),
        ScriptStep::Emit(HarnessSignal::InputCapability { supported: true }),
        ask_approval("hold"),
        ScriptStep::Respond,
        ScriptStep::Wait(first_start.clone()),
        ScriptStep::SafeInput,
        ScriptStep::SafeInput,
        completed(),
    ])
    .with_safe_input();
    let engine = engine(Fixture::with_agents().await, harness).await;
    let parent = engine.create("parent").await;
    let first = attached(&engine, &parent, 1, "worker-one").await;
    let second = attached(&engine, &parent, 1, "worker-two").await;
    engine.send(&parent, "initial", "Coordinate").await.unwrap();
    let pending = engine
        .until(&parent, "approval", |v| {
            crate::support::pending_approval(v).is_some()
        })
        .await;
    publish_findings(
        &engine,
        &parent,
        &[
            (&first, "attempt-one", "one"),
            (&second, "attempt-two", "two"),
        ],
    )
    .await;
    engine
        .command(
            "sessions.approve",
            "approve",
            json!({"sessionId":parent,
        "runId":pending.run_id, "requestId":"hold", "decision":"allow"}),
        )
        .await
        .unwrap();
    engine
        .calls_until("first packet is written", |calls| {
            calls.iter().any(|c| matches!(c, Call::SafeInput { .. }))
        })
        .await;
    publish_findings(&engine, &parent, &[(&first, "attempt-one", "later")]).await;
    barrier(&engine).await;
    let waiting = engine.fixture.find(&parent).await.unwrap();
    assert!(
        !waiting.session.queued_messages.iter().any(|q| q.follow_up
            == Some(FollowUpBehavior::Queue)
            && q.agent_messages
                .iter()
                .any(|m| m.delivery_id.as_deref() == Some("later"))),
        "a packet already written to the harness must not send the later finding to another turn"
    );
    first_start.release();
    let calls = engine
        .calls_until("second steer in the original turn", |calls| {
            calls
                .iter()
                .filter(|c| matches!(c, Call::SafeInput { .. }))
                .count()
                == 2
        })
        .await;
    let inputs: Vec<_> = calls
        .iter()
        .filter_map(|c| match c {
            Call::SafeInput { input, .. } => Some(input.text.as_str()),
            _ => None,
        })
        .collect();
    assert!(inputs[0].contains("deliveryId=\"one\"") && inputs[0].contains("deliveryId=\"two\""));
    assert!(
        !inputs[0].contains("deliveryId=\"later\"") && inputs[1].contains("deliveryId=\"later\"")
    );
    assert_eq!(submits(&calls).len(), 1);
    engine.stop().await;
}

#[derive(Default)]
struct HoldFindingPreparation {
    started: Gate,
    finish: Gate,
    returned: Gate,
}

#[async_trait::async_trait]
impl minicode_sessions::ports::PromptPreparer for HoldFindingPreparation {
    async fn prepare(
        &self,
        _: &minicode_kernel::SessionId,
        text: &str,
        _: &minicode_sessions::ports::PromptContext,
    ) -> Result<String, BackendError> {
        if text.contains("deliveryId=\"held-finding\"") {
            self.started.release();
            self.finish.released().await;
            self.returned.release();
        }
        Ok(text.to_owned())
    }
}

#[tokio::test]
async fn prepared_native_report_waits_for_an_intervening_approval() {
    report_prepared_during_approval(true).await;
}

#[tokio::test]
async fn prepared_direct_report_waits_for_an_intervening_approval() {
    report_prepared_during_approval(false).await;
}

#[tokio::test]
async fn a_pause_during_native_preparation_preserves_the_report_until_resume() {
    let prep = Arc::new(HoldFindingPreparation::default());
    let settle = Gate::default();
    let harness = ScriptedHarness::new(vec![
        submit(),
        ScriptStep::Emit(HarnessSignal::InputCapability { supported: true }),
        ScriptStep::Wait(settle.clone()),
        completed(),
        submit(),
        completed(),
        submit(),
        completed(),
        submit(),
        completed(),
    ])
    .with_safe_input();
    let engine = Engine::wired(
        Fixture::with_agents().await,
        harness,
        Clock::system(),
        Wiring {
            agents: Some(Arc::new(Ledger::new())),
            preparer: Some(prep.clone()),
            ..Default::default()
        },
    )
    .await;
    let parent = engine.create("parent").await;
    let worker = child(&engine, &parent).await;
    engine.send(&parent, "initial", "Coordinate").await.unwrap();
    publish_findings(&engine, &parent, &[(&worker, "attempt", "held-finding")]).await;
    tokio::time::timeout(crate::support::test_module::WAIT, prep.started.released())
        .await
        .unwrap();
    engine
        .core()
        .command(
            "sessions.queue",
            json!({
                "sessionId":parent, "text":"Owner work", "followUp":"queue"
            }),
            CommandContext {
                pause_queue: true,
                ..CommandContext::system(CommandId("pause".into()), AppId::MINICODE)
            },
        )
        .await
        .unwrap();
    prep.finish.release();
    prep.returned.released().await;
    barrier(&engine).await;
    settle.release();
    let paused = engine
        .until(
            &parent,
            "turn settles without taking the paused report",
            |value| !value.session.busy && value.session.queue_status == Some(QueueStatus::Paused),
        )
        .await;
    assert!(messages(&paused).is_empty());
    engine
        .command(
            "sessions.queue.resume",
            "resume",
            json!({"sessionId":parent}),
        )
        .await
        .unwrap();
    engine
        .until(&parent, "the report and owner work finish once", |value| {
            !value.session.busy
                && value.session.queued_messages.is_empty()
                && messages(value).len() == 1
        })
        .await;
    let calls = engine.harness.calls();
    assert!(
        !calls
            .iter()
            .any(|call| matches!(call, Call::SafeInput { .. }))
    );
    let inputs = submits(&calls);
    assert_eq!(
        inputs[1].text,
        minicode_transcript::continuation::CONTINUE_PROMPT
    );
    assert!(inputs[2].text.contains("deliveryId=\"held-finding\""));
    assert_eq!(inputs[3].text, "Owner work");
    engine.stop().await;
}

async fn report_prepared_during_approval(native: bool) {
    let prep = Arc::new(HoldFindingPreparation::default());
    let approval = Gate::default();
    let mut script = vec![submit()];
    if native {
        script.push(ScriptStep::Emit(HarnessSignal::InputCapability {
            supported: true,
        }));
    }
    script.extend([
        ScriptStep::Wait(approval.clone()),
        ask_approval("hold"),
        ScriptStep::Respond,
        if native {
            ScriptStep::SafeInput
        } else {
            ScriptStep::Steer(Admission::Accepted)
        },
        completed(),
    ]);
    let harness = if native {
        ScriptedHarness::new(script).with_safe_input()
    } else {
        codex(script)
    };
    let (primary, also) = if native {
        (harness.clone(), Vec::new())
    } else {
        (ScriptedHarness::new(Vec::new()), vec![harness.clone()])
    };
    let engine = Engine::wired(
        Fixture::with_agents().await,
        primary,
        Clock::system(),
        Wiring {
            agents: Some(Arc::new(Ledger::new())),
            also,
            preparer: Some(prep.clone()),
            ..Default::default()
        },
    )
    .await;
    let parent = engine.create("parent").await;
    let worker = child(&engine, &parent).await;
    if !native {
        engine.command("sessions.configure","codex",json!({"sessionId":parent,"harness":"codex","model":"codex:gpt-5","runtimeMode":"supervised"})).await.unwrap();
    }
    engine.send(&parent, "initial", "Coordinate").await.unwrap();
    publish_findings(&engine, &parent, &[(&worker, "attempt", "held-finding")]).await;
    tokio::time::timeout(crate::support::test_module::WAIT, prep.started.released())
        .await
        .unwrap();
    approval.release();
    let pending = engine
        .until(&parent, "approval arrives during preparation", |v| {
            crate::support::pending_approval(v).is_some()
        })
        .await;
    prep.finish.release();
    prep.returned.released().await;
    barrier(&engine).await;
    engine
        .command(
            "sessions.approve",
            "approve",
            json!({"sessionId":parent,
        "runId":pending.run_id, "requestId":"hold", "decision":"allow"}),
        )
        .await
        .unwrap();
    engine
        .until(&parent, "report reaches the original turn once", |v| {
            !v.session.busy
                && messages(v)
                    .iter()
                    .any(|m| m.delivery_id.as_deref() == Some("held-finding"))
        })
        .await;
    let calls = harness.calls();
    let relevant: Vec<_> = calls
        .iter()
        .filter_map(|call| match call {
            Call::Respond { .. } => Some("approval response"),
            Call::SafeInput { input, .. } | Call::Steer { input, .. }
                if input.text.contains("held-finding") =>
            {
                Some("report")
            }
            _ => None,
        })
        .collect();
    assert_eq!(relevant, ["approval response", "report"]);
    assert_eq!(submits(&calls).len(), 1);
    engine.stop().await;
}

#[tokio::test]
async fn passive_context_fits_with_the_actual_independent_prompt() {
    let harness =
        ScriptedHarness::new(Vec::new()).then(vec![submit(), completed(), submit(), completed()]);
    let engine = engine(Fixture::with_agents().await, harness).await;
    let parent = engine.create("parent").await;
    let child = child(&engine, &parent).await;
    let (to, from) = (parent.clone(), child.clone());
    engine.fixture.store.write(move|tx|{
        for id in ["first","second"] {
            let m=json!([{"version":1,"kind":"notice","from":from,"to":to,"deliveryId":id,"body":"é".repeat(80_000),"policy":"passive","coordination":"finding"}]);
            tx.execute("INSERT INTO agent_batches(delivery_id,watcher_id,target_id,kind,messages,state,policy,route) VALUES (?1,?2,?3,'coordination',?4,'pending','passive','linked')",rusqlite::params![id,to,from,m.to_string()])?;
        }
        Ok(())
    }).await.unwrap();
    engine
        .send(&parent, "first-turn", &"x".repeat(150_000))
        .await
        .unwrap();
    let first = engine
        .until(&parent, "one report fit the first prompt", |v| {
            !v.session.busy
                && v.session
                    .blocks
                    .iter()
                    .any(|b| matches!(&**b,Block::User(u) if !u.agent_messages.is_empty()))
        })
        .await;
    let ids = |v: &HostSession| {
        v.session
            .blocks
            .iter()
            .filter_map(|b| match &**b {
                Block::User(u) => Some(&u.agent_messages),
                _ => None,
            })
            .flatten()
            .filter_map(|m| m.delivery_id.clone())
            .collect::<Vec<_>>()
    };
    let calls = engine.harness.calls();
    let first_submit = &submits(&calls)[0].text;
    assert!(
        first_submit.contains("deliveryId=\"first\"")
            && !first_submit.contains("deliveryId=\"second\"")
    );
    assert_eq!(ids(&first).first().map(String::as_str), Some("first"));
    engine
        .send(&parent, "second-turn", "Continue")
        .await
        .unwrap();
    let second = engine
        .until(&parent, "remaining report fit the second prompt", |v| {
            !v.session.busy && ids(v).len() == 2
        })
        .await;
    assert_eq!(ids(&second), ["first", "second"]);
    assert!(
        submits(&engine.harness.calls())
            .iter()
            .all(|i| i.text.chars().count() <= 256_000)
    );
    engine.stop().await;
}

#[tokio::test]
async fn an_urgent_question_releases_a_large_earlier_finding_in_order() {
    let harness =
        ScriptedHarness::new(Vec::new()).then(vec![submit(), completed(), submit(), completed()]);
    let engine = engine(Fixture::with_agents().await, harness).await;
    let parent = engine.create("parent").await;
    let child = child(&engine, &parent).await;
    publish_large_reports(&engine, &parent, &child).await;
    let ids = |v: &HostSession| {
        v.session
            .blocks
            .iter()
            .filter_map(|b| match &**b {
                Block::User(u) => Some(&u.agent_messages),
                _ => None,
            })
            .flatten()
            .filter_map(|m| m.delivery_id.clone())
            .collect::<Vec<_>>()
    };
    let heard = engine
        .until(&parent, "the bounded groups reach the idle captain", |v| {
            !v.session.busy && ids(v).len() == 2
        })
        .await;
    assert_eq!(ids(&heard), ["finding", "question"]);
    assert!(
        submits(&engine.harness.calls())
            .iter()
            .all(|i| i.text.chars().count() <= 256000)
    );
    engine.stop().await;
}

async fn publish_large_reports(engine: &Engine, parent: &str, child: &str) {
    let (to, from) = (parent.to_owned(), child.to_owned());
    engine.fixture.store.write(move |tx| {
        for (id, policy, kind) in [("finding", "passive", "finding"), ("question", "wake", "question")] {
            let message = json!([{"version":1,"kind":"notice","from":from,"to":to,"deliveryId":id,"body":"x".repeat(140_000),"policy":policy,"coordination":kind}]);
            tx.execute("INSERT INTO agent_batches(delivery_id,watcher_id,target_id,kind,messages,state,policy,route) VALUES (?1,?2,?3,'coordination',?4,'pending',?5,'linked')", rusqlite::params![id,to,from,message.to_string(),policy])?;
        }
        Ok(())
    }).await.unwrap();
    engine.module.api().reports_ready().await;
}

async fn split_reports_on_running_captain(refuse_first: bool) {
    let end = Gate::default();
    let mut script = vec![submit()];
    if refuse_first {
        script.extend([
            ScriptStep::Steer(Admission::rejected("busy")),
            ScriptStep::Wait(end.clone()),
            completed(),
            submit(),
            completed(),
            submit(),
            completed(),
        ]);
    } else {
        script.extend([
            ScriptStep::Steer(Admission::Accepted),
            ScriptStep::Steer(Admission::Accepted),
            completed(),
        ]);
    }
    let engine = engine(Fixture::with_agents().await, ScriptedHarness::new(script)).await;
    let parent = engine.create("parent").await;
    let child = child(&engine, &parent).await;
    engine.send(&parent, "initial", "Coordinate").await.unwrap();
    publish_large_reports(&engine, &parent, &child).await;
    let calls = engine
        .calls_until("first report offered as a steer", |calls| {
            calls.iter().any(|c| matches!(c, Call::Steer { .. }))
        })
        .await;
    let first = calls
        .iter()
        .find_map(|c| match c {
            Call::Steer { input, .. } => Some(&input.text),
            _ => None,
        })
        .unwrap();
    assert!(
        first.contains("deliveryId=\"finding\""),
        "the question overtook its finding"
    );
    if refuse_first {
        engine
            .until(
                &parent,
                "next report queued behind the refused finding",
                |s| {
                    s.session.queued_messages.iter().any(|q| {
                        q.agent_messages
                            .iter()
                            .any(|m| m.delivery_id.as_deref() == Some("question"))
                    })
                },
            )
            .await;
        end.release();
    }
    let ids = |s: &HostSession| {
        s.session
            .blocks
            .iter()
            .filter_map(|b| match &**b {
                Block::User(u) => Some(&u.agent_messages),
                _ => None,
            })
            .flatten()
            .filter_map(|m| m.delivery_id.clone())
            .collect::<Vec<_>>()
    };
    let done = engine
        .until(&parent, "both reports delivered", |s| {
            !s.session.busy && ids(s).len() == 2 && s.session.queued_messages.is_empty()
        })
        .await;
    assert_eq!(ids(&done), ["finding", "question"]);
    let calls = engine.harness.calls();
    let offered = calls
        .iter()
        .filter_map(|c| match c {
            Call::Steer { input, .. } => Some(("steer", &input.text)),
            Call::Submit { input, .. } => Some(("submit", &input.text)),
            _ => None,
        })
        .filter_map(|(how, text)| {
            ["finding", "question"]
                .into_iter()
                .find(|id| text.contains(&format!("deliveryId=\"{id}\"")))
                .map(|id| (how, id))
        })
        .collect::<Vec<_>>();
    if refuse_first {
        assert_eq!(
            offered,
            [
                ("steer", "finding"),
                ("submit", "finding"),
                ("submit", "question")
            ]
        );
    } else {
        assert_eq!(offered, [("steer", "finding"), ("steer", "question")]);
    }
    engine.stop().await;
}

#[tokio::test]
async fn split_reports_steer_into_a_running_captain_in_order() {
    split_reports_on_running_captain(false).await;
}

#[tokio::test]
async fn split_reports_stay_in_order_after_the_first_steer_is_refused() {
    split_reports_on_running_captain(true).await;
}

#[tokio::test]
async fn split_reports_reach_a_running_native_captain_at_consecutive_safe_inputs() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        ScriptStep::Emit(HarnessSignal::InputCapability { supported: true }),
        ScriptStep::SafeInput,
        ScriptStep::SafeInput,
        completed(),
    ])
    .with_safe_input();
    let engine = engine(Fixture::with_agents().await, harness).await;
    let parent = engine.create("parent").await;
    let child = child(&engine, &parent).await;
    engine.send(&parent, "initial", "Coordinate").await.unwrap();
    publish_large_reports(&engine, &parent, &child).await;
    let calls = engine
        .calls_until("both reports offered natively", |calls| {
            calls
                .iter()
                .filter(|c| matches!(c, Call::SafeInput { .. }))
                .count()
                == 2
        })
        .await;
    let offered: Vec<_> = calls
        .iter()
        .filter_map(|c| match c {
            Call::SafeInput { input, .. } => ["finding", "question"]
                .into_iter()
                .find(|id| input.text.contains(&format!("deliveryId=\"{id}\""))),
            _ => None,
        })
        .collect();
    assert_eq!(offered, ["finding", "question"]);
    assert_eq!(submits(&calls).len(), 1);
    engine
        .until(
            &parent,
            "the native turn settled with both reports accepted",
            |s| !s.session.busy && s.session.queued_messages.is_empty(),
        )
        .await;
    engine.stop().await;
}

#[tokio::test]
async fn ordinary_codex_report_steer_refreshes_at_handoff_after_admission_wait() {
    let codex = codex(vec![
        submit(),
        ScriptStep::Steer(Admission::Accepted),
        completed(),
    ]);
    let accept = codex.gate_submits();
    let engine = engine_with(
        Fixture::with_agents().await,
        ScriptedHarness::new(Vec::new()),
        vec![codex.clone()],
    )
    .await;
    let parent = engine.create("parent").await;
    let child = child(&engine, &parent).await;
    engine.command("sessions.configure","codex",json!({"sessionId":parent,"harness":"codex","model":"codex:gpt-5","runtimeMode":"supervised"})).await.unwrap();
    engine.send(&parent, "first", "Observe").await.unwrap();
    let msg = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Outcome,
        from: child.clone(),
        to: parent.clone(),
        attempt_id: Some("old-run".into()),
        delivery_id: Some("quota-delivery".into()),
        request_id: Some("job".into()),
        quota: Some(TurnQuota {
            reason: TurnQuotaReason::UsageLimit,
            account_id: None,
            window: None,
            resets_at: None,
            resume_at_reset: Some(false),
            account_block: None,
        }),
        body: "Quota".into(),
        ..Default::default()
    };
    let text = minicode_transcript::agent_app::agent_turn_text(std::slice::from_ref(&msg));
    engine
        .core()
        .command(
            "sessions.steer",
            json!({"sessionId":parent,"text":text}),
            CommandContext {
                messages: vec![msg],
                ..CommandContext::system(CommandId("report-steer".into()), AppId::MINICODE)
            },
        )
        .await
        .unwrap();
    assert!(
        !codex
            .calls()
            .iter()
            .any(|c| matches!(c, Call::Steer { .. }))
    );
    engine.fixture.sql(&format!("INSERT INTO session_blocks(session_id,block_id,ord,revision,body) VALUES ('{child}','later',1000,1,'{{\"role\":\"user\",\"id\":\"later\",\"text\":\"Continue\",\"turn\":{{\"runId\":\"new-run\",\"state\":\"settled\"}}}}'); UPDATE sessions SET turn_block_id='later', turn_state='settled', turn_run_id='new-run' WHERE id='{child}'")).await;
    accept.release();
    let end = engine.until(&parent,"the ordinary steer was accepted",|s| s.session.blocks.iter().any(|b| matches!(&**b, Block::User(u) if u.id=="report-steer" && u.accepted_at.is_some()))).await;
    let calls = codex.calls();
    let steers: Vec<_> = calls
        .iter()
        .filter_map(|c| match c {
            Call::Steer { input, .. } => Some(&input.text),
            _ => None,
        })
        .collect();
    assert_eq!(steers.len(), 1);
    assert!(steers[0].contains("newerAttemptId=\"new-run\""));
    let block = end
        .session
        .blocks
        .iter()
        .find_map(|b| match &**b {
            Block::User(u) if u.id == "report-steer" => Some(u),
            _ => None,
        })
        .unwrap();
    assert_eq!(&block.text, steers[0]);
    let [msg] = block.agent_messages.as_slice() else {
        panic!("expected one report")
    };
    assert_eq!(msg.newer_attempt_id.as_deref(), Some("new-run"));
    assert_eq!(msg.attempt_id.as_deref(), Some("old-run"));
    assert_eq!(msg.request_id.as_deref(), Some("job"));
    assert_eq!(msg.delivery_id.as_deref(), Some("quota-delivery"));
    assert_eq!(
        msg.quota.as_ref().unwrap().reason,
        TurnQuotaReason::UsageLimit
    );
    engine.stop().await;
}

#[derive(Default)]
struct HoldQuotaPreparation {
    started: Gate,
    finish: Gate,
}

#[async_trait::async_trait]
impl minicode_sessions::ports::PromptPreparer for HoldQuotaPreparation {
    async fn prepare(
        &self,
        _: &minicode_kernel::SessionId,
        text: &str,
        _: &minicode_sessions::ports::PromptContext,
    ) -> Result<String, BackendError> {
        if text.contains(" quota=") {
            self.started.release();
            self.finish.released().await;
            return Ok(format!("Prepared report\n{text}"));
        }
        Ok(text.to_owned())
    }
}

#[tokio::test]
async fn worker_recovery_during_report_preparation_reaches_the_ordinary_steer() {
    let prep = Arc::new(HoldQuotaPreparation::default());
    let recovering = Gate::default();
    let worker = ScriptedHarness::new(vec![
        submit(),
        ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::UsageLimited {
            resets_at: None,
            window: None,
        })),
        completed(),
        submit(),
        ScriptStep::Wait(recovering.clone()),
        completed(),
    ]);
    let parent_harness = codex(vec![
        submit(),
        ScriptStep::Steer(Admission::Unknown {
            reason: "lost response".into(),
        }),
        completed(),
    ]);
    let engine = Engine::wired(
        Fixture::with_agents().await,
        worker,
        Clock::system(),
        Wiring {
            agents: Some(Arc::new(Ledger::new())),
            also: vec![parent_harness.clone()],
            preparer: Some(prep.clone()),
            ..Default::default()
        },
    )
    .await;
    let parent = engine.create("parent").await;
    let child = child(&engine, &parent).await;
    engine.command("sessions.configure","codex",json!({"sessionId":parent,"harness":"codex","model":"codex:gpt-5","runtimeMode":"supervised"})).await.unwrap();
    engine.send(&parent, "initial", "Coordinate").await.unwrap();
    delegate(&engine, &parent, &child, "inspect", "Inspect").await;
    tokio::time::timeout(crate::support::test_module::WAIT, prep.started.released())
        .await
        .expect("quota report reached the preparer");
    let limited = engine.fixture.find(&parent).await.unwrap();
    let original = messages(&limited)[0].clone();
    assert_eq!(original.request_id.as_deref(), Some("inspect"));
    assert!(
        original.delivery_id.is_some()
            && original.attempt_id.is_some()
            && original.newer_attempt_id.is_none()
    );
    assert_eq!(
        original.quota.as_ref().unwrap().reason,
        TurnQuotaReason::UsageLimit
    );
    delegate(&engine, &parent, &child, "recover", "Continue").await;
    let newer = engine
        .until(&child, "worker recovered into another run", |v| {
            v.session.busy && v.run_id != original.attempt_id
        })
        .await
        .run_id
        .unwrap();
    prep.finish.release();
    let done = engine
        .until(&parent, "the uncertain dispatch was recorded", |s| {
            s.session
                .blocks
                .iter()
                .any(|b| matches!(&**b, Block::System(sys) if sys.text.contains("lost response")))
        })
        .await;
    let heard = messages(&done);
    assert_eq!(heard.len(), 1);
    assert_eq!(heard[0].newer_attempt_id.as_ref(), Some(&newer));
    assert_eq!(heard[0].attempt_id, original.attempt_id);
    assert_eq!(heard[0].delivery_id, original.delivery_id);
    assert_eq!(heard[0].request_id, original.request_id);
    assert_eq!(heard[0].quota, original.quota);
    let block = done
        .session
        .blocks
        .iter()
        .find_map(|b| match &**b {
            Block::User(u) if !u.agent_messages.is_empty() => Some(u),
            _ => None,
        })
        .unwrap();
    assert!(block.dispatched_at.is_some() && block.accepted_at.is_none());
    let calls = parent_harness.calls();
    let handoffs: Vec<_> = calls
        .iter()
        .filter_map(|c| match c {
            Call::Steer { input, .. } => Some(&input.text),
            _ => None,
        })
        .collect();
    assert_eq!(handoffs, [&format!("Prepared report\n{}", block.text)]);
    assert!(block.text.contains(&format!("newerAttemptId=\"{newer}\"")));
    assert_eq!(submits(&calls).len(), 1);
    recovering.release();
    engine.stop().await;
}

#[tokio::test]
async fn safe_steer_refreshes_an_old_quota_attempt_before_the_native_input_is_written() {
    let ready = Gate::default();
    let harness = ScriptedHarness::new(Vec::new())
        .with_safe_input()
        .then(vec![
            submit(),
            ScriptStep::Wait(ready.clone()),
            ScriptStep::Emit(HarnessSignal::InputCapability { supported: true }),
            ScriptStep::SafeInput,
            completed(),
        ]);
    let engine = engine(Fixture::with_agents().await, harness).await;
    let parent = engine.create("parent").await;
    let child = child(&engine, &parent).await;
    engine.send(&parent, "running", "Coordinate").await.unwrap();
    let msg = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Outcome,
        from: child.clone(),
        to: parent.clone(),
        attempt_id: Some("old-run".into()),
        quota: Some(TurnQuota {
            reason: TurnQuotaReason::UsageLimit,
            account_id: None,
            window: None,
            resets_at: None,
            resume_at_reset: Some(false),
            account_block: None,
        }),
        delivery_id: Some("original".into()),
        request_id: Some("review".into()),
        body: "Quota".into(),
        ..Default::default()
    };
    let text = minicode_transcript::agent_app::agent_turn_text(std::slice::from_ref(&msg));
    engine
        .module
        .core()
        .command(
            "sessions.queue",
            json!({"sessionId":parent,"text":text,"followUp":"steer"}),
            CommandContext {
                messages: vec![msg],
                ..CommandContext::system(CommandId("stale-report".into()), AppId::MINICODE)
            },
        )
        .await
        .unwrap();
    engine.fixture.sql(&format!("INSERT INTO session_blocks(session_id,block_id,ord,revision,body) VALUES ('{child}','later',1000,1,'{{\"role\":\"user\",\"id\":\"later\",\"text\":\"Continue\",\"turn\":{{\"runId\":\"new-run\",\"state\":\"settled\"}}}}'); UPDATE sessions SET turn_block_id='later', turn_state='settled', turn_run_id='new-run' WHERE id='{child}'")).await;
    ready.release();
    let got = engine
        .until(&parent, "consumed report", |v| !messages(v).is_empty())
        .await;
    let m = messages(&got)[0];
    assert_eq!(m.delivery_id.as_deref(), Some("original"));
    assert_eq!(m.newer_attempt_id.as_deref(), Some("new-run"));
    assert_eq!(m.attempt_id.as_deref(), Some("old-run"));
    assert_eq!(
        m.quota.as_ref().map(|q| q.reason),
        Some(TurnQuotaReason::UsageLimit)
    );
    assert!(engine.harness.calls().iter().any(|call|matches!(call,Call::SafeInput{input,..} if input.text.contains("newerAttemptId=\"new-run\""))));
    engine.stop().await;
}
