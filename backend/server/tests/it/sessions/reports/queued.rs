use super::*;
use minicode_protocol::sessions::{Coordination, DeliveryPolicy};

#[tokio::test]
async fn pre_update_queued_findings_batch_after_restart_without_crossing_owner_input() {
    let first = engine(
        Fixture::with_agents().await,
        ScriptedHarness::new(Vec::new()),
    )
    .await;
    let parent = first.create("create-parent").await;
    let child = child(&first, &parent).await;
    let fixture = first.stop().await;
    let original = fixture.find(&parent).await.unwrap();
    let mut waiting = original.clone();
    waiting.session.queue_status = Some(QueueStatus::Active);
    for (id, body, outcome) in [
        ("before", "Finding before the owner", false),
        ("owner", "Owner input", false),
        ("first", "First legacy finding", false),
        ("second", "Second legacy finding", false),
        ("result", "Worker result", true),
    ] {
        let report = AgentMessage {
            version: 1,
            kind: if outcome {
                AgentMessageKind::Outcome
            } else {
                AgentMessageKind::Message
            },
            from: child.clone(),
            to: parent.clone(),
            delivery_id: Some(id.to_owned()),
            attempt_id: Some("legacy-run".into()),
            policy: Some(if id == "first" {
                DeliveryPolicy::Passive
            } else {
                DeliveryPolicy::Wake
            }),
            queue_after_turn: !outcome,
            body: body.to_owned(),
            ..AgentMessage::default()
        };
        waiting
            .session
            .queued_messages
            .push(minicode_protocol::sessions::QueuedMessage {
                id: format!("old-{id}"),
                text: if id == "owner" {
                    body.to_owned()
                } else {
                    minicode_transcript::agent_app::agent_turn_text(std::slice::from_ref(&report))
                },
                follow_up: Some(FollowUpBehavior::Queue),
                agent_messages: (id != "owner").then_some(report).into_iter().collect(),
                ..Default::default()
            });
    }
    fixture
        .save(
            &waiting,
            Some(&original),
            super::super::fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
    let resumed = engine(
        fixture,
        ScriptedHarness::new(vec![
            submit(),
            completed(),
            submit(),
            completed(),
            submit(),
            completed(),
        ]),
    )
    .await;
    let value = resumed
        .until(
            &parent,
            "legacy reports and owner input ran once",
            |value| {
                !value.session.busy
                    && value.session.queued_messages.is_empty()
                    && messages(value).len() == 4
            },
        )
        .await;
    let packets: Vec<Vec<&str>> = value
        .session
        .blocks
        .iter()
        .filter_map(|block| {
            let Block::User(user) = &**block else {
                return None;
            };
            user.turn.as_ref()?;
            Some(
                user.agent_messages
                    .iter()
                    .map(|message| message.delivery_id.as_deref().unwrap())
                    .collect(),
            )
        })
        .collect();
    assert_eq!(
        packets,
        [vec!["before"], vec![], vec!["first", "second", "result"]]
    );
    let calls = resumed.harness.calls();
    let inputs = submits(&calls);
    assert_eq!(inputs.len(), 3);
    assert_eq!(inputs[1].text, "Owner input");
    let (_, after_first) = inputs[2].text.split_once("First legacy finding").unwrap();
    let (_, after_second) = after_first.split_once("Second legacy finding").unwrap();
    assert!(after_second.contains("Worker result"));
    resumed.stop().await;
}

#[tokio::test]
async fn resuming_a_lone_deleted_workers_question_does_not_send_it() {
    resume_after_question_source_was_deleted(false).await;
}

#[tokio::test]
async fn resuming_mixed_questions_preserves_the_surviving_group_in_order() {
    resume_after_question_source_was_deleted(true).await;
}

async fn resume_after_question_source_was_deleted(mixed: bool) {
    let mut script = vec![
        submit(),
        ask_approval("hold"),
        ScriptStep::Interrupt,
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        }),
    ];
    for _ in 0..4 {
        script.extend([submit(), completed()]);
    }
    let engine = engine(
        Fixture::with_agents().await,
        ScriptedHarness::new(Vec::new()).then(script),
    )
    .await;
    let parent = engine.create("parent").await;
    let retired = child(&engine, &parent).await;
    let survivor = engine
        .core()
        .command(
            "sessions.create",
            json!({"projectId":engine.fixture.project.id,"harness":"claude","model":"claude:sonnet-5","runtimeMode":"supervised"}),
            CommandContext {
                creation: Some(NewCreation {
                    creator_id: parent.clone(),
                    creator_harness: minicode_integrations::claude::ID,
                    kind: CreationKind::Attached,
                    depth: 1,
                    may_orchestrate: false,
                    reports_at_creation: true,
                }),
                ..CommandContext::system(CommandId("create-survivor".into()), AppId::MINICODE)
            },
        )
        .await
        .unwrap()
        .session_id;
    engine.send(&parent, "initial", "Coordinate").await.unwrap();
    engine
        .until(&parent, "the owner can stop the captain", |v| {
            crate::support::pending_approval(v).is_some()
        })
        .await;
    engine
        .command(
            "sessions.queue",
            "owner-before",
            json!({"sessionId":parent,"text":"Keep paused","followUp":"queue"}),
        )
        .await
        .unwrap();
    engine
        .command("sessions.cancel", "stop", json!({"sessionId":parent}))
        .await
        .unwrap();
    let paused =
        |v: &HostSession| !v.session.busy && v.session.queue_status == Some(QueueStatus::Paused);
    engine
        .until(&parent, "the owner stopped the queue", paused)
        .await;
    engine
        .send(&parent, "independent", "One independent check")
        .await
        .unwrap();
    engine
        .until(
            &parent,
            "an independently settled captain with a paused queue",
            |v| {
                paused(v)
                    && v.session.blocks.iter().any(|b| {
                        matches!(&**b, Block::User(u)
                if u.id == "independent" && u.turn.as_ref().is_some_and(|t| t.ended_at.is_some()))
                    })
            },
        )
        .await;

    let deliveries = if mixed {
        vec![
            ("live-first", &survivor),
            ("expired", &retired),
            ("live-last", &survivor),
        ]
    } else {
        vec![("expired", &retired)]
    };
    let questions: Vec<_> = deliveries
        .iter()
        .map(|(id, worker)| AgentMessage {
            version: 1,
            kind: AgentMessageKind::Notice,
            from: (*worker).clone(),
            to: parent.clone(),
            delivery_id: Some((*id).into()),
            question_id: Some((*id).into()),
            request_id: Some(format!("request-{id}")),
            attempt_id: Some(format!("attempt-{id}")),
            body: format!("Question {id}"),
            policy: Some(DeliveryPolicy::Wake),
            coordination: Some(Coordination::Question),
            ..Default::default()
        })
        .collect();
    let pending = questions.clone();
    engine.fixture.store.write(move |tx| {
        for question in pending {
            tx.execute(
                "INSERT INTO agent_batches(delivery_id,watcher_id,target_id,kind,messages,state,policy,route)
                 VALUES (?1,?2,?3,'coordination',?4,'pending','wake','linked')",
                rusqlite::params![question.delivery_id, question.to, question.from,
                    json!([question]).to_string()],
            )?;
        }
        Ok(())
    }).await.unwrap();
    engine.module.api().reports_ready().await;
    engine
        .until(&parent, "the real report route queues all questions", |v| {
            paused(v)
                && v.session
                    .queued_messages
                    .iter()
                    .any(|q| q.agent_messages == questions)
        })
        .await;
    engine
        .core()
        .delete_session(&minicode_kernel::SessionId(retired.clone()))
        .await
        .unwrap();
    assert!(engine.fixture.find(&retired).await.is_none());
    assert_eq!(
        engine
            .fixture
            .rows("SELECT state FROM agent_batches WHERE delivery_id='expired'")
            .await,
        [[Some("closed".to_owned())]]
    );
    let still_paused = engine.fixture.find(&parent).await.unwrap();
    assert!(paused(&still_paused));
    assert_eq!(submits(&engine.harness.calls()).len(), 2);
    engine
        .command(
            "sessions.queue.remove",
            "remove-before",
            json!({"sessionId":parent,"queueId":"owner-before"}),
        )
        .await
        .unwrap();
    engine
        .command(
            "sessions.queue",
            "owner-after",
            json!({"sessionId":parent,"text":"Owner after reports","followUp":"queue"}),
        )
        .await
        .unwrap();
    engine
        .command(
            "sessions.queue.resume",
            "resume",
            json!({"sessionId":parent}),
        )
        .await
        .unwrap();
    let drained = engine
        .until(&parent, "the owner entry after the group settles", |v| {
            !v.session.busy && v.session.queued_messages.is_empty()
        })
        .await;
    let reports: Vec<_> = drained
        .session
        .blocks
        .iter()
        .flat_map(|block| match &**block {
            Block::User(user) => user.agent_messages.iter(),
            _ => [].iter(),
        })
        .collect();
    let delivered: Vec<_> = reports
        .iter()
        .copied()
        .filter(|message| message.coordination == Some(Coordination::Question))
        .cloned()
        .collect();
    let live: Vec<_> = questions
        .into_iter()
        .filter(|question| question.delivery_id.as_deref() != Some("expired"))
        .collect();
    assert_eq!(delivered, live);
    let calls = engine.harness.calls();
    let inputs = submits(&calls);
    assert_eq!(
        inputs.len(),
        if mixed { 5 } else { 4 },
        "one explicit Resume plus owner work and any live group"
    );
    assert!(
        !inputs
            .iter()
            .any(|input| input.text.contains("Question expired"))
    );
    assert!(
        reports.iter().any(|m| m.from == retired
            && m.action == Some(minicode_protocol::sessions::AgentAction::Delete))
    );
    if mixed {
        let (_, second) = inputs[3].text.split_once("Question live-first").unwrap();
        assert!(second.contains("Question live-last"));
    }
    assert_eq!(inputs.last().unwrap().text, "Owner after reports");
    engine.stop().await;
}

#[tokio::test]
async fn a_queued_report_survives_restart_once_and_keeps_its_paused_place() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![
            submit(),
            ask_approval("hold"),
            ScriptStep::Interrupt,
            ScriptStep::Emit(HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Cancelled,
            }),
        ])
        .then(vec![submit(), completed()]);
    let first = engine(Fixture::with_agents().await, harness).await;
    let parent = first.create("create-parent").await;
    let child = child(&first, &parent).await;
    first.send(&parent, "parent-turn", "Working").await.unwrap();
    first
        .until(&parent, "approval", |value| {
            crate::support::pending_approval(value).is_some()
        })
        .await;
    first
        .command(
            "sessions.queue",
            "owner-before",
            json!({
                "sessionId": parent, "text": "Owner first", "followUp": "queue"
            }),
        )
        .await
        .unwrap();
    let waiting = first.fixture.find(&parent).await.unwrap();
    first
        .command(
            "sessions.cancel",
            "stop",
            json!({ "sessionId": parent, "runId": waiting.run_id }),
        )
        .await
        .unwrap();
    first
        .until(&parent, "the user stops the parent", |value| {
            !value.session.busy
        })
        .await;
    first.fixture.sql("CREATE TRIGGER refuse_report BEFORE UPDATE OF state ON agent_batches WHEN NEW.state = 'accepted' BEGIN SELECT RAISE(ABORT, 'report admission refused'); END").await;
    let captured = crate::support::logs::Captured::install();
    first.send(&child, "child-turn", "Check").await.unwrap();
    captured.wait_for("agents.report", |_| true).await;
    first
        .command(
            "sessions.queue",
            "owner-before",
            json!({ "sessionId": parent, "text": "Owner first", "followUp": "queue" }),
        )
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + crate::support::test_module::WAIT;
    loop {
        let state = first
            .fixture
            .rows("SELECT state FROM agent_batches WHERE kind = 'outcome'")
            .await;
        if state == vec![vec![Some("pending".to_owned())]] {
            break;
        }
        assert!(
            state == vec![vec![Some("claimed".to_owned())]]
                && tokio::time::Instant::now() < deadline,
            "the refused report doesn't wait: {state:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        first
            .fixture
            .find(&parent)
            .await
            .unwrap()
            .session
            .queued_messages
            .len(),
        1
    );
    first.fixture.sql("DROP TRIGGER refuse_report").await;
    first
        .command(
            "sessions.queue",
            "owner-before",
            json!({ "sessionId": parent, "text": "Owner first", "followUp": "queue" }),
        )
        .await
        .unwrap();
    first
        .until(&parent, "report retries into the queue", |value| {
            value.session.queued_messages.len() == 2
        })
        .await;
    let queued = first
        .fixture
        .find(&parent)
        .await
        .unwrap()
        .session
        .queued_messages;
    assert_eq!(queued[1].follow_up, Some(FollowUpBehavior::Queue));
    assert_eq!(
        first
            .fixture
            .rows("SELECT state FROM agent_batches WHERE kind = 'outcome'")
            .await,
        vec![vec![Some("accepted".to_owned())]]
    );
    let fixture = first.stop().await;
    fixture.sql(&format!("INSERT INTO session_blocks(session_id,block_id,ord,revision,body) VALUES ('{child}','later',1000,1,'{{\"role\":\"user\",\"id\":\"later\",\"text\":\"Continue\",\"turn\":{{\"runId\":\"recovered-worker\",\"state\":\"settled\"}}}}'); UPDATE sessions SET turn_block_id='later', turn_state='settled', turn_run_id='recovered-worker' WHERE id='{child}'")).await;
    fixture
        .sql("UPDATE agent_batches SET state = 'claimed' WHERE kind = 'outcome'")
        .await;
    let again = engine(
        fixture,
        ScriptedHarness::new(vec![
            submit(),
            completed(),
            submit(),
            completed(),
            submit(),
            completed(),
        ]),
    )
    .await;
    assert_eq!(
        again
            .fixture
            .find(&parent)
            .await
            .unwrap()
            .session
            .queued_messages,
        queued
    );
    assert!(submits(&again.harness.calls()).is_empty());
    assert_eq!(
        again
            .fixture
            .rows("SELECT state FROM agent_batches WHERE kind = 'outcome'")
            .await,
        vec![vec![Some("accepted".to_owned())]]
    );
    again
        .command(
            "sessions.queue.resume",
            "resume",
            json!({ "sessionId": parent }),
        )
        .await
        .unwrap();
    again
        .until(&parent, "report consumed once after restart", |value| {
            !value.session.busy
                && value.session.queued_messages.is_empty()
                && messages(value).len() == 1
        })
        .await;
    let restored = again.fixture.find(&parent).await.unwrap();
    let outcome = messages(&restored)[0];
    assert_eq!(
        outcome.newer_attempt_id.as_deref(),
        Some("recovered-worker")
    );
    let mut refreshed = queued[1].agent_messages.clone();
    for message in &mut refreshed {
        if message.attempt_id.is_some() {
            message.newer_attempt_id = Some("recovered-worker".into());
            message.newer_attempt_state = Some(minicode_protocol::sessions::TurnState::Settled);
        }
    }
    assert_eq!(
        Some(outcome),
        refreshed
            .iter()
            .find(|m| m.kind == AgentMessageKind::Outcome)
    );
    let refreshed_text = minicode_transcript::agent_app::agent_turn_text(&refreshed);
    assert_eq!(
        submits(&again.harness.calls())
            .iter()
            .map(|input| input.text.as_str())
            .collect::<Vec<_>>(),
        [
            minicode_transcript::continuation::CONTINUE_PROMPT,
            "Owner first",
            &refreshed_text
        ]
    );
    again.stop().await;
}

#[tokio::test]
async fn reports_stay_pending_when_the_parents_checkout_is_removed() {
    let fixture = Fixture::with_agents().await;
    let mut parent = fixture.session("removed-parent", Vec::new());
    parent.agent_mode = Some(minicode_protocol::sessions::AgentModeSetting::Orchestrate);
    parent.session.worktree_removed = true;
    fixture
        .save(
            &parent,
            None,
            super::super::fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
    let engine = engine(fixture, ScriptedHarness::new(vec![submit(), completed()])).await;
    let child = child(&engine, &parent.session.id).await;
    engine.send(&child, "child-turn", "Check").await.unwrap();
    engine
        .until(&child, "child settled", |value| !value.session.busy)
        .await;
    engine
        .command(
            "sessions.draft",
            "barrier",
            json!({ "sessionId": child, "text": "Later" }),
        )
        .await
        .unwrap();
    assert!(
        engine
            .fixture
            .find(&parent.session.id)
            .await
            .unwrap()
            .session
            .queued_messages
            .is_empty()
    );
    assert_eq!(
        engine
            .fixture
            .rows("SELECT state FROM agent_batches WHERE kind = 'outcome'")
            .await,
        vec![vec![Some("pending".to_owned())]]
    );
    assert_eq!(submits(&engine.harness.calls()).len(), 1);
    engine.stop().await;
}

#[tokio::test]
async fn a_report_is_queued_without_consuming_the_owners_draft() {
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![submit(), completed()])
        .then(vec![submit(), completed()]);
    let engine = engine(Fixture::with_agents().await, harness).await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent).await;
    engine
        .command(
            "sessions.draft",
            "draft",
            json!({ "sessionId": parent, "text": "Owner draft" }),
        )
        .await
        .unwrap();
    engine.send(&child, "child-turn", "Check").await.unwrap();
    engine
        .until(&parent, "report queued behind the draft", |value| {
            value.session.queued_messages.len() == 1
        })
        .await;
    let waiting = engine.fixture.find(&parent).await.unwrap();
    let draft = waiting
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::User(user) if user.draft && user.text == "Owner draft" => Some(user.id.clone()),
            _ => None,
        })
        .unwrap();
    assert!(messages(&waiting).is_empty());
    assert_eq!(submits(&engine.harness.calls()).len(), 1);
    engine
        .command(
            "sessions.removeDraft",
            "remove",
            json!({ "sessionId": parent, "draftBlockId": draft }),
        )
        .await
        .unwrap();
    engine
        .until(
            &parent,
            "the report runs after the owner removes the draft",
            |value| !value.session.busy && messages(value).len() == 1,
        )
        .await;
    assert_eq!(submits(&engine.harness.calls()).len(), 2);
    engine.stop().await;
}

#[tokio::test]
async fn another_sessions_queued_message_cannot_be_steered_removed_or_held() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        ask_approval("hold"),
        ScriptStep::Steer(Admission::Accepted),
        ScriptStep::Respond,
        completed(),
        submit(),
        completed(),
        submit(),
        completed(),
    ]);
    let engine = engine(Fixture::with_agents().await, harness).await;
    let parent = engine.create("create-parent").await;
    engine
        .send(&parent, "parent-turn", "Working")
        .await
        .unwrap();
    engine
        .until(&parent, "approval", |value| {
            crate::support::pending_approval(value).is_some()
        })
        .await;
    let agent = |id: &str, kind: AgentMessageKind, from: &str, body: &str| AgentMessage {
        version: 1,
        kind,
        from: from.to_owned(),
        to: parent.clone(),
        generation: None,
        request_id: None,
        delivery_id: Some(format!("{id}:{}", parent)),
        status: (kind == AgentMessageKind::Outcome).then_some(AgentMessageStatus::Settled),
        truncated: false,
        body: body.to_owned(),
        ..AgentMessage::default()
    };
    let incoming = [
        (
            "report",
            agent("report", AgentMessageKind::Outcome, "worker", "Done"),
        ),
        (
            "operator",
            agent(
                "operator",
                AgentMessageKind::Message,
                "operator",
                "Also check",
            ),
        ),
    ];
    for (id, message) in &incoming {
        let queued = engine.core().command(
            "sessions.queue",
            json!({ "sessionId": parent, "text": message.body, "followUp": "queue" }),
            CommandContext {
                messages: vec![message.clone()],
                ..CommandContext::system(CommandId((*id).to_owned()), AppId::MINICODE)
            },
        );
        queued.await.unwrap();
    }
    for own in ["own-steered", "own-removed"] {
        let params = json!({ "sessionId": parent, "text": own, "followUp": "queue" });
        engine.command("sessions.queue", own, params).await.unwrap();
    }
    for (queue_id, _) in &incoming {
        for method in [
            SessionsQueueUpdate::NAME,
            SessionsQueueSteer::NAME,
            SessionsQueueRemove::NAME,
            SessionsQueueHold::NAME,
        ] {
            let params = json!({ "sessionId": parent, "queueId": queue_id, "text": "Edited", "attachments": [] });
            let refused = engine
                .core()
                .command(
                    method,
                    params,
                    from_desktop(&format!("{method}-{queue_id}")),
                )
                .await;
            assert_eq!(
                refusal(refused),
                (ErrorCode::Unsupported, Some("agent_message".to_owned())),
                "{method} {queue_id}"
            );
        }
    }
    let held = engine.fixture.find(&parent).await.unwrap();
    assert_eq!(held.session.editing_queued_message_id, None);
    let queued_ids = |value: &HostSession| -> Vec<String> {
        value
            .session
            .queued_messages
            .iter()
            .map(|item| item.id.clone())
            .collect()
    };
    assert_eq!(
        queued_ids(&held),
        ["report", "operator", "own-steered", "own-removed"]
    );

    let own = |id: &str| json!({ "sessionId": parent, "queueId": id });
    let core = engine.core();
    core.command(
        SessionsQueueHold::NAME,
        own("own-steered"),
        from_desktop("hold-own"),
    )
    .await
    .unwrap();
    core.command(
        SessionsQueueRelease::NAME,
        own("own-steered"),
        from_desktop("release-own"),
    )
    .await
    .unwrap();
    core.command(
        SessionsQueueSteer::NAME,
        own("own-steered"),
        from_desktop("steer-own"),
    )
    .await
    .unwrap();
    core.command(
        SessionsQueueRemove::NAME,
        own("own-removed"),
        from_desktop("remove-own"),
    )
    .await
    .unwrap();
    engine
        .calls_until("the user's steer", |calls| {
            calls.iter().any(
                |call| matches!(call, Call::Steer { input, .. } if input.text == "own-steered"),
            )
        })
        .await;
    let left = engine.fixture.find(&parent).await.unwrap();
    assert_eq!(queued_ids(&left), ["report", "operator"]);

    engine
        .command(
            "sessions.approve",
            "approve",
            json!({
                "sessionId": parent, "runId": left.run_id, "requestId": "hold", "decision": "allow"
            }),
        )
        .await
        .unwrap();
    let done = engine
        .until(
            &parent,
            "both incoming messages ran as their own turns",
            |value| !value.session.busy && messages(value).len() == 2,
        )
        .await;
    assert_eq!(messages(&done), vec![&incoming[0].1, &incoming[1].1]);
    assert!(done.session.queued_messages.is_empty());
    let texts: Vec<String> = submits(&engine.harness.calls())
        .iter()
        .map(|input| input.text.clone())
        .collect();
    assert_eq!(texts, ["Working", "Done", "Also check"]);
    engine.stop().await;
}
