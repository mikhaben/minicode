use super::*;
use minicode_harness::api::HarnessEvent;
use minicode_protocol::sessions::{SessionsCancel, SessionsQueue, SessionsSteer};
use minicode_testkit::{Call, Gate, ScriptStep};

fn safe_ready() -> Vec<ScriptStep> {
    Handoff::SafeInput.ready()
}

fn moved_outcome(value: &HostSession) -> bool {
    value.session.blocks.iter().any(|block| {
        matches!(&**block,Block::User(user)
        if user.dispatched_at.is_some() && user.accepted_at.is_none()
        && user.agent_messages.iter().any(|m|m.kind==AgentMessageKind::Outcome))
    })
}

fn safe_input_calls(calls: &[Call], session: usize) -> usize {
    calls
        .iter()
        .filter(|call| matches!(call, Call::SafeInput { session: s, .. } if *s == session))
        .count()
}

#[tokio::test]
async fn exit_first_before_not_written_clears_uncertainty_and_drains_without_stale_pause() {
    let release_write = Gate::default();
    let mut first_process = safe_ready();
    first_process.extend([
        submit(),
        ScriptStep::SafeInputDelayed {
            gate: release_write.clone(),
            outcome: InputWrite::BoundaryClosed,
        },
        ScriptStep::Exit {
            code: Some(1),
            signal: None,
        },
    ]);
    let mut second_process = safe_ready();
    second_process.extend([submit(), delta("Recovered"), completed()]);
    let parent_harness = Handoff::SafeInput
        .harness()
        .then(first_process)
        .then(second_process);
    let child_harness = codex(vec![submit(), delta("Child done"), completed()]);
    let engine = engine_with(
        Fixture::with_agents().await,
        parent_harness,
        vec![child_harness],
    )
    .await;

    let parent = engine.create("create-parent").await;
    let worker = child_on(&engine, &parent, "codex:test").await;
    engine
        .send(&parent, "parent-1", "Coordinate")
        .await
        .unwrap();
    engine
        .until(&parent, "parent running", |value| value.session.busy)
        .await;

    delegate(&engine, &parent, &worker, "exit-first-work", "Work").await;
    let uncertain = engine
        .until(
            &parent,
            "gone moved the uncertain outcome out of the queue",
            |value| {
                !value.session.busy
                    && value.status == SessionStatus::Idle
                    && value.session.uncertain_queue_ids.is_empty()
                    && moved_outcome(value)
            },
        )
        .await;
    assert_eq!(uncertain.session.queue_pause, None);

    release_write.release();
    let done = engine
        .until(
            &parent,
            "not-written answer cleared uncertainty and drained outcome",
            |value| {
                !value.session.busy
                    && value.status == SessionStatus::Idle
                    && value.session.queued_messages.is_empty()
                    && value.session.uncertain_queue_ids.is_empty()
                    && requests(value) == ["exit-first-work"]
            },
        )
        .await;
    assert_eq!(done.session.queue_pause, None);
    assert!(
        !system_error_texts(&done)
            .iter()
            .any(|text| text.contains("uncertain")),
        "stale uncertainty notice must be removed: {:?}",
        system_error_texts(&done)
    );
    engine.stop().await;
}

#[tokio::test]
async fn exit_first_after_user_stop_clears_uncertainty_but_keeps_stopped_pause() {
    let release_write = Gate::default();
    let exit_gate = Gate::default();
    let mut first_process = safe_ready();
    first_process.extend([
        submit(),
        ScriptStep::SafeInputDelayed {
            gate: release_write.clone(),
            outcome: InputWrite::BoundaryClosed,
        },
        ScriptStep::Interrupt,
        ScriptStep::Wait(exit_gate.clone()),
        ScriptStep::Exit {
            code: Some(1),
            signal: None,
        },
    ]);
    let parent_harness = Handoff::SafeInput.harness().then(first_process);
    let child_harness = codex(vec![submit(), delta("Child done"), completed()]);
    let engine = engine_with(
        Fixture::with_agents().await,
        parent_harness,
        vec![child_harness],
    )
    .await;

    let parent = engine.create("create-parent").await;
    let worker = child_on(&engine, &parent, "codex:test").await;
    engine
        .send(&parent, "parent-1", "Coordinate")
        .await
        .unwrap();
    engine
        .until(&parent, "parent running", |value| value.session.busy)
        .await;

    delegate(&engine, &parent, &worker, "stop-exit-work", "Work").await;
    engine
        .calls_until("safe_input entered", |calls| {
            safe_input_calls(calls, 0) == 1
        })
        .await;

    engine
        .command(
            SessionsCancel::NAME,
            "user-stop",
            json!({ "sessionId": parent }),
        )
        .await
        .unwrap();
    exit_gate.release();

    let stopped = engine
        .until(
            &parent,
            "stopped and exited with uncertain write",
            |value| {
                !value.session.busy
                    && value.status == SessionStatus::Idle
                    && value.session.queue_pause == Some(QueuePause::Stopped)
                    && value.session.uncertain_queue_ids.is_empty()
                    && moved_outcome(value)
            },
        )
        .await;
    assert_eq!(stopped.session.queue_status, Some(QueueStatus::Paused));

    release_write.release();
    let resolved = engine
        .until(
            &parent,
            "the outcome returned to the stopped queue",
            |value| {
                value.session.uncertain_queue_ids.is_empty()
                    && !moved_outcome(value)
                    && value.session.queued_messages.iter().any(|q| {
                        q.agent_messages
                            .iter()
                            .any(|m| m.kind == AgentMessageKind::Outcome)
                    })
            },
        )
        .await;
    barrier(&engine).await;
    assert_eq!(resolved.session.queue_status, Some(QueueStatus::Paused));
    assert_eq!(resolved.session.queue_pause, Some(QueuePause::Stopped));
    assert_eq!(resolved.session.queued_messages.len(), 1);
    assert!(
        !system_error_texts(&resolved)
            .iter()
            .any(|text| text.contains("uncertain")),
        "{:?}",
        system_error_texts(&resolved)
    );
    engine.stop().await;
}

#[tokio::test]
async fn passive_report_missing_boundary_returns_without_waking_or_looping() {
    let end_turn = Gate::default();
    let mut parent_script = safe_ready();
    parent_script.extend([
        submit(),
        ScriptStep::SafeInputReply(InputWrite::BoundaryClosed),
        ScriptStep::Wait(end_turn.clone()),
        completed(),
        submit(),
        delta("With passive context"),
        completed(),
    ]);
    let parent_harness = Handoff::SafeInput.harness().then(parent_script);
    let child_harness = codex(vec![submit(), delta("Child running")]);
    let engine = engine_with(
        Fixture::with_agents().await,
        parent_harness,
        vec![child_harness],
    )
    .await;

    let parent = engine.create("create-parent").await;
    let worker = child_on(&engine, &parent, "codex:test").await;
    engine
        .send(&parent, "parent-1", "Coordinate")
        .await
        .unwrap();
    engine
        .until(&parent, "parent running", |value| value.session.busy)
        .await;

    engine
        .send(&worker, "user-into-child", "User nudged child")
        .await
        .unwrap();
    engine
        .calls_until("passive notice attempted once", |calls| {
            safe_input_calls(calls, 0) == 1
        })
        .await;
    barrier(&engine).await;
    assert_eq!(
        safe_input_calls(&engine.harness.calls(), 0),
        1,
        "passive report must not resend-loop on the closed turn"
    );

    end_turn.release();
    let idle_parent = engine
        .until(&parent, "parent idled without waking on passive", |value| {
            !value.session.busy && value.status == SessionStatus::Idle
        })
        .await;
    barrier(&engine).await;
    assert!(idle_parent.session.queued_messages.is_empty());
    assert_eq!(idle_parent.session.queue_pause, None);
    assert!(system_error_texts(&idle_parent).is_empty());
    assert_eq!(submits(&engine.harness.calls()).len(), 1);

    let pending = engine
        .fixture
        .rows("SELECT policy, state FROM agent_batches WHERE kind = 'notice'")
        .await;
    assert_eq!(
        pending,
        vec![vec![Some("passive".into()), Some("pending".into())]]
    );

    engine
        .send(&parent, "parent-2", "Next user turn")
        .await
        .unwrap();
    let second = engine
        .until(&parent, "second turn completed", |value| {
            !value.session.busy
                && value
                    .session
                    .blocks
                    .iter()
                    .any(|b| matches!(&**b, Block::Assistant(a) if a.text.contains("With passive context")))
        })
        .await;
    assert_eq!(second.session.queue_pause, None);
    let calls = engine.harness.calls();
    let submitted = submits(&calls);
    assert_eq!(submitted.len(), 2);
    assert!(
        submitted[1]
            .text
            .contains("It started a turn of the user's there."),
        "passive notice must ride the next independent turn: {}",
        submitted[1].text
    );
    assert!(
        engine
            .fixture
            .rows("SELECT state FROM agent_batches WHERE kind = 'notice' AND state != 'accepted'")
            .await
            .is_empty()
    );
    engine.stop().await;
}

#[tokio::test]
async fn a_downgrade_after_an_uncertain_passive_steer_cannot_requeue_its_body() {
    let mut script = safe_ready();
    script.extend([
        submit(),
        ScriptStep::SafeInputLifecycle {
            first: "completed".into(),
            gate: None,
            then: None,
        },
        ScriptStep::Emit(HarnessSignal::InputCapability { supported: false }),
        completed(),
        submit(),
        completed(),
    ]);
    let engine = engine_with(
        Fixture::with_agents().await,
        Handoff::SafeInput.harness().then(script),
        vec![codex(vec![submit(), delta("Child running")])],
    )
    .await;
    let parent = engine.create("parent").await;
    let child = child_on(&engine, &parent, "codex:test").await;
    engine.send(&parent, "first", "Coordinate").await.unwrap();
    engine.until(&parent, "running", |s| s.session.busy).await;
    engine
        .send(&child, "nudge", "User nudged child")
        .await
        .unwrap();
    let idle = engine
        .until(&parent, "settled after downgrade", |s| !s.session.busy)
        .await;
    assert!(idle.session.queued_messages.is_empty());
    assert_eq!(idle.session.queue_pause, None);
    let states=engine.fixture.rows("SELECT state FROM agent_batches WHERE kind='notice' AND policy='passive' ORDER BY state").await;
    assert_eq!(
        states,
        vec![vec![Some("pending".into())], vec![Some("uncertain".into())]]
    );
    engine.send(&parent, "second", "Next").await.unwrap();
    let calls = engine
        .calls_until("independent turn", |calls| submits(calls).len() == 2)
        .await;
    let input = &submits(&calls)[1].text;
    assert!(input.contains("minicode-cli sessions read"), "{input}");
    assert!(
        !input.contains("It started a turn of the user's there."),
        "{input}"
    );
    assert_eq!(safe_input_calls(&calls, 0), 1);
    engine.stop().await;
}

#[tokio::test]
async fn explicit_stop_preserved_when_safe_input_hits_boundary_closed() {
    let settle_stop = Gate::default();
    let mut parent_script = safe_ready();
    parent_script.extend([
        submit(),
        ScriptStep::SafeInputReply(InputWrite::BoundaryClosed),
        ScriptStep::Interrupt,
        ScriptStep::Wait(settle_stop.clone()),
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        }),
    ]);
    let parent_harness = Handoff::SafeInput.harness().then(parent_script);
    let child_harness = codex(vec![submit(), delta("Child done"), completed()]);
    let engine = engine_with(
        Fixture::with_agents().await,
        parent_harness,
        vec![child_harness],
    )
    .await;

    let parent = engine.create("create-parent").await;
    let worker = child_on(&engine, &parent, "codex:test").await;
    engine
        .send(&parent, "parent-1", "Coordinate")
        .await
        .unwrap();
    engine
        .until(&parent, "parent running", |value| value.session.busy)
        .await;

    delegate(&engine, &parent, &worker, "stop-preserved", "Work").await;
    engine
        .calls_until("missed boundary", |calls| safe_input_calls(calls, 0) == 1)
        .await;
    engine
        .command(
            SessionsCancel::NAME,
            "user-stop",
            json!({ "sessionId": parent }),
        )
        .await
        .unwrap();
    settle_stop.release();

    let stopped = engine
        .until(&parent, "stopped queue paused", |value| {
            !value.session.busy
                && value.status == SessionStatus::Idle
                && value.session.queue_status == Some(QueueStatus::Paused)
        })
        .await;
    barrier(&engine).await;
    assert_eq!(stopped.session.queue_pause, Some(QueuePause::Stopped));
    assert!(system_error_texts(&stopped).is_empty());
    assert_eq!(stopped.session.queued_messages.len(), 1);
    assert_eq!(
        submits(&engine.harness.calls()).len(),
        1,
        "stopped parent must not auto-drain"
    );
    engine.stop().await;
}

#[tokio::test]
async fn usage_limit_preserved_when_safe_input_hits_boundary_closed() {
    let mut parent_script = safe_ready();
    parent_script.extend([
        submit(),
        ScriptStep::SafeInputReply(InputWrite::BoundaryClosed),
        ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::UsageLimited {
            resets_at: Some(9_999_999_999_000),
            window: None,
        })),
        completed(),
    ]);
    let parent_harness = Handoff::SafeInput.harness().then(parent_script);
    let child_harness = codex(vec![submit(), delta("Child done"), completed()]);
    let engine = engine_with(
        Fixture::with_agents().await,
        parent_harness,
        vec![child_harness],
    )
    .await;

    let parent = engine.create("create-parent").await;
    let worker = child_on(&engine, &parent, "codex:test").await;
    engine
        .send(&parent, "parent-1", "Coordinate")
        .await
        .unwrap();
    engine
        .until(&parent, "parent running", |value| value.session.busy)
        .await;

    delegate(&engine, &parent, &worker, "quota-held", "Work").await;
    let limited = engine
        .until(&parent, "settled under usage limit", |value| {
            !value.session.busy
                && value.status == SessionStatus::Idle
                && value.session.usage_limit.is_some()
        })
        .await;
    barrier(&engine).await;
    assert!(system_error_texts(&limited).is_empty());
    assert_eq!(limited.session.queue_pause, None);
    assert_eq!(limited.session.queued_messages.len(), 1);
    assert_eq!(
        submits(&engine.harness.calls()).len(),
        1,
        "quota-limited parent must not auto-drain"
    );
    engine.stop().await;
}

#[tokio::test]
async fn late_boundary_closed_from_prior_run_does_not_close_newer_run() {
    let release_prior = Gate::default();
    let end_second = Gate::default();
    let mut parent_script = safe_ready();
    parent_script.extend([
        submit(),
        ScriptStep::SafeInputDelayed {
            gate: release_prior.clone(),
            outcome: InputWrite::BoundaryClosed,
        },
        completed(),
        submit(),
        ScriptStep::SafeInput,
        ScriptStep::Wait(end_second.clone()),
        completed(),
        submit(),
        completed(),
    ]);
    let parent_harness = Handoff::SafeInput.harness().then(parent_script);
    let child_harness = codex(vec![submit(), delta("Child done"), completed()]);
    let engine = engine_with(
        Fixture::with_agents().await,
        parent_harness,
        vec![child_harness],
    )
    .await;

    let parent = engine.create("create-parent").await;
    let worker = child_on(&engine, &parent, "codex:test").await;
    engine
        .send(&parent, "parent-1", "First turn")
        .await
        .unwrap();
    engine
        .until(&parent, "first turn running", |value| value.session.busy)
        .await;

    delegate(&engine, &parent, &worker, "prior-run-work", "Work").await;
    engine
        .until(
            &parent,
            "first turn settled while write in flight",
            |value| {
                !value.session.busy
                    && value.status == SessionStatus::Idle
                    && value.session.queued_messages.len() == 1
            },
        )
        .await;

    engine
        .send(&parent, "parent-2", "Second user turn")
        .await
        .unwrap();
    engine
        .until(&parent, "second turn running", |value| value.session.busy)
        .await;

    release_prior.release();
    barrier(&engine).await;

    engine
        .command(
            SessionsSteer::NAME,
            "fresh-steer",
            json!({ "sessionId": parent, "text": "Fresh steer on run 2" }),
        )
        .await
        .unwrap();
    engine
        .until(&parent, "newer run accepted its own safe input", |value| {
            value
                .session
                .blocks
                .iter()
                .any(|b| matches!(&**b, Block::User(u) if u.text == "Fresh steer on run 2"))
        })
        .await;

    end_second.release();
    let done = engine
        .until(
            &parent,
            "prior outcome delivered after run 2 without error",
            |value| {
                !value.session.busy
                    && value.status == SessionStatus::Idle
                    && value.session.queued_messages.is_empty()
                    && requests(value) == ["prior-run-work"]
            },
        )
        .await;
    assert!(system_error_texts(&done).is_empty());
    assert_eq!(done.session.queue_pause, None);
    engine.stop().await;
}

#[tokio::test]
async fn late_started_lifts_only_auto_created_uncertainty_pause() {
    for user_stopped in [false, true] {
        let late_started = Gate::default();
        let end_turn = Gate::default();
        let mut script = safe_ready();
        script.extend([
            submit(),
            ScriptStep::SafeInputLifecycle {
                first: "completed".into(),
                gate: Some(late_started.clone()),
                then: Some("started".into()),
            },
        ]);
        if user_stopped {
            script.push(ScriptStep::Interrupt);
        }
        script.push(ScriptStep::Wait(end_turn.clone()));
        script.push(if user_stopped {
            ScriptStep::Emit(HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Cancelled,
            })
        } else {
            completed()
        });
        script.extend([submit(), completed()]);

        let engine = engine(
            Fixture::with_agents().await,
            Handoff::SafeInput.harness().then(script),
        )
        .await;
        let id = engine.create("create").await;
        engine.send(&id, "turn-1", "First").await.unwrap();
        engine
            .until(&id, "running", |value| value.session.busy)
            .await;

        engine
            .command(
                SessionsQueue::NAME,
                "q1",
                json!({ "sessionId": id, "text": "Steered", "followUp": "steer" }),
            )
            .await
            .unwrap();
        engine
            .until(&id, "uncertain pause active", |value| {
                value.session.queue_status == Some(QueueStatus::Paused)
                    && value.session.uncertain_queue_ids == ["q1"]
            })
            .await;
        engine
            .command(
                SessionsQueue::NAME,
                "q2",
                json!({ "sessionId": id, "text": "Second", "followUp": "queue" }),
            )
            .await
            .unwrap();
        if user_stopped {
            engine
                .command(SessionsCancel::NAME, "stop", json!({ "sessionId": id }))
                .await
                .unwrap();
        }
        end_turn.release();
        engine
            .until(&id, "settled paused", |value| {
                !value.session.busy && value.status == SessionStatus::Idle
            })
            .await;

        late_started.release();
        if user_stopped {
            let kept = engine
                .until(&id, "q1 consumed while stop pause stays", |value| {
                    value.session.uncertain_queue_ids.is_empty()
                        && value.session.queued_messages.len() == 1
                })
                .await;
            barrier(&engine).await;
            assert_eq!(kept.session.queue_status, Some(QueueStatus::Paused));
            assert_eq!(kept.session.queue_pause, Some(QueuePause::Stopped));
            assert_eq!(kept.session.queued_messages[0].text, "Second");
            assert!(
                system_error_texts(&kept).is_empty(),
                "{:?}",
                system_error_texts(&kept)
            );
        } else {
            let drained = engine
                .until(&id, "auto pause lifted and q2 drained", |value| {
                    !value.session.busy
                        && value.status == SessionStatus::Idle
                        && value.session.queued_messages.is_empty()
                        && value
                            .session
                            .blocks
                            .iter()
                            .any(|b| matches!(&**b, Block::User(u) if u.text == "Second"))
                })
                .await;
            assert!(drained.session.uncertain_queue_ids.is_empty());
            assert_eq!(drained.session.queue_pause, None);
            assert!(
                system_error_texts(&drained).is_empty(),
                "{:?}",
                system_error_texts(&drained)
            );
        }
        engine.stop().await;
    }
}

#[tokio::test]
async fn terminal_lifecycle_marks_only_named_delivery_uncertain() {
    let first_completed = Gate::default();
    let second_started = Gate::default();
    let end_turn = Gate::default();
    let mut script = safe_ready();
    script.extend([
        submit(),
        ScriptStep::SafeInputLifecycle {
            first: "queued".into(),
            gate: Some(first_completed.clone()),
            then: Some("completed".into()),
        },
        ScriptStep::SafeInputLifecycle {
            first: "queued".into(),
            gate: Some(second_started.clone()),
            then: Some("started".into()),
        },
        ScriptStep::Wait(end_turn.clone()),
        completed(),
    ]);
    let engine = engine(
        Fixture::with_agents().await,
        Handoff::SafeInput.harness().then(script),
    )
    .await;
    let id = engine.create("create").await;
    engine.send(&id, "turn-1", "First").await.unwrap();
    engine
        .until(&id, "running", |value| value.session.busy)
        .await;

    engine
        .command(
            SessionsQueue::NAME,
            "q1",
            json!({ "sessionId": id, "text": "One", "followUp": "steer" }),
        )
        .await
        .unwrap();
    engine
        .calls_until("first queued", |calls| safe_input_calls(calls, 0) == 1)
        .await;
    engine
        .command(
            SessionsQueue::NAME,
            "q2",
            json!({ "sessionId": id, "text": "Two", "followUp": "steer" }),
        )
        .await
        .unwrap();
    engine
        .calls_until("second queued", |calls| safe_input_calls(calls, 0) == 2)
        .await;

    first_completed.release();
    let partial = engine
        .until(&id, "only q1 marked uncertain", |value| {
            value.session.uncertain_queue_ids == ["q1"]
                && value.session.queue_status == Some(QueueStatus::Paused)
        })
        .await;
    assert_eq!(partial.session.queued_messages.len(), 2);

    second_started.release();
    let consumed_second = engine
        .until(&id, "q2 still consumed while q1 stays uncertain", |value| {
            value
                .session
                .blocks
                .iter()
                .any(|b| matches!(&**b, Block::User(u) if u.text == "Two"))
        })
        .await;
    assert_eq!(consumed_second.session.uncertain_queue_ids, ["q1"]);
    assert_eq!(system_error_texts(&consumed_second).len(), 1);
    assert_eq!(
        consumed_second.session.queue_status,
        Some(QueueStatus::Paused)
    );
    end_turn.release();
    engine
        .until(&id, "turn ended", |value| !value.session.busy)
        .await;
    engine.stop().await;
}

#[tokio::test]
async fn unknown_write_still_pauses_as_uncertain_without_resending() {
    let mut script = safe_ready();
    script.extend([
        submit(),
        ScriptStep::SafeInputReply(InputWrite::Unknown {
            reason: "stdin write failed".into(),
        }),
        completed(),
    ]);
    let engine = engine(
        Fixture::with_agents().await,
        Handoff::SafeInput.harness().then(script),
    )
    .await;
    let id = engine.create("create").await;
    engine.send(&id, "turn-1", "First").await.unwrap();
    engine
        .until(&id, "running", |value| value.session.busy)
        .await;
    engine
        .command(
            SessionsQueue::NAME,
            "q1",
            json!({ "sessionId": id, "text": "Maybe sent", "followUp": "steer" }),
        )
        .await
        .unwrap();
    let settled = engine
        .until(&id, "settled paused with uncertain write", |value| {
            !value.session.busy
                && value.status == SessionStatus::Idle
                && value.session.queue_status == Some(QueueStatus::Paused)
        })
        .await;
    barrier(&engine).await;
    assert_eq!(settled.session.uncertain_queue_ids, ["q1"]);
    assert_eq!(settled.session.queued_messages.len(), 1);
    assert!(
        system_error_texts(&settled)
            .iter()
            .any(|text| text.contains("uncertain")),
        "{:?}",
        system_error_texts(&settled)
    );
    assert_eq!(submits(&engine.harness.calls()).len(), 1);
    assert_eq!(safe_input_calls(&engine.harness.calls(), 0), 1);
    engine.stop().await;
}

#[tokio::test]
async fn overlapping_uncertain_deliveries_retire_each_warning_as_it_resolves() {
    for (reversed, stopped, discarded) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        let starts = [Gate::default(), Gate::default()];
        let end_turn = Gate::default();
        let mut script = safe_ready();
        script.push(submit());
        script.extend(starts.iter().map(|started| ScriptStep::SafeInputLifecycle {
            first: "completed".into(),
            gate: Some(started.clone()),
            then: Some("started".into()),
        }));
        if stopped {
            script.push(ScriptStep::Interrupt);
        }
        script.push(ScriptStep::Wait(end_turn.clone()));
        script.push(if stopped {
            ScriptStep::Emit(HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Cancelled,
            })
        } else {
            completed()
        });
        script.extend([submit(), completed()]);
        let engine = engine(
            Fixture::with_agents().await,
            Handoff::SafeInput.harness().then(script),
        )
        .await;
        let id = engine.create("create").await;
        engine.send(&id, "turn-1", "First").await.unwrap();
        engine
            .until(&id, "running", |value| value.session.busy)
            .await;
        for (at, input) in ["q1", "q2"].into_iter().enumerate() {
            engine
                .command(
                    SessionsSteer::NAME,
                    input,
                    json!({ "sessionId": id, "text": input }),
                )
                .await
                .unwrap();
            engine
                .until(&id, "the input became uncertain", |value| {
                    value.session.uncertain_queue_ids.len() == at + 1
                })
                .await;
        }
        engine
            .command(
                SessionsQueue::NAME,
                "q3",
                json!({ "sessionId": id, "text": "Three", "followUp": "queue" }),
            )
            .await
            .unwrap();
        if stopped {
            engine
                .command(SessionsCancel::NAME, "stop", json!({ "sessionId": id }))
                .await
                .unwrap();
        }
        end_turn.release();
        let settled = engine
            .until(&id, "settled paused", |value| {
                !value.session.busy && value.status == SessionStatus::Idle
            })
            .await;
        assert_eq!(system_error_texts(&settled).len(), 2);
        let order = if reversed { [1, 0] } else { [0, 1] };
        if discarded {
            engine
                .command(
                    "sessions.queue.remove",
                    "discard",
                    json!({ "sessionId": id, "queueId": "q1" }),
                )
                .await
                .unwrap();
        } else {
            starts[order[0]].release();
        }
        let partial = engine
            .until(&id, "one delivery left", |value| {
                value.session.uncertain_queue_ids.len() == 1
            })
            .await;
        barrier(&engine).await;
        assert_eq!(partial.session.queue_status, Some(QueueStatus::Paused));
        assert_eq!(
            system_error_texts(&partial).len(),
            if discarded { 2 } else { 1 }
        );
        assert_eq!(submits(&engine.harness.calls()).len(), 1);
        starts[order[1]].release();
        let resolved = engine
            .until(&id, "both deliveries resolved", |value| {
                value.session.uncertain_queue_ids.is_empty()
                    && !value.session.busy
                    && value.session.queued_messages.len() == usize::from(stopped)
            })
            .await;
        barrier(&engine).await;
        assert_eq!(
            system_error_texts(&resolved).len(),
            usize::from(discarded),
            "{:?}",
            system_error_texts(&resolved)
        );
        let calls = engine.harness.calls();
        assert_eq!(safe_input_calls(&calls, 0), 2);
        if stopped {
            assert_eq!(resolved.session.queue_status, Some(QueueStatus::Paused));
            assert_eq!(resolved.session.queue_pause, Some(QueuePause::Stopped));
            assert_eq!(resolved.session.queued_messages[0].text, "Three");
            assert_eq!(submits(&calls).len(), 1);
        } else {
            assert_eq!(resolved.session.queue_pause, None);
            assert_eq!(submits(&calls).len(), 2);
            assert_eq!(submits(&calls)[1].text, "Three");
        }
        engine.stop().await;
    }
}
