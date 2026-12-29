use super::*;

#[tokio::test]
async fn pause_release_by_steer_before_cancel_retains_the_child_drain() {
    release_child(None, None, false).await;
}

#[tokio::test]
async fn pause_release_respects_worker_stop_before_and_after_release_over_restart() {
    for after in [false, true] {
        release_child(Some(after), None, false).await;
    }
}

#[tokio::test]
async fn pause_release_retries_after_a_late_accepted_steer() {
    for settled in [false, true] {
        release_child(None, Some(Admission::Accepted), settled).await;
    }
}

#[tokio::test]
async fn pause_release_retries_after_a_late_rejected_steer() {
    for settled in [false, true] {
        release_child(None, Some(Admission::rejected("turn closed")), settled).await;
    }
}

async fn release_child(stop_after: Option<bool>, answer: Option<Admission>, settled: bool) {
    let done = Gate::default();
    let cancel = Gate::default();
    let mut worker = vec![submit()];
    let delayed = answer.is_some();
    if let Some(answer) = answer {
        worker.push(ScriptStep::Steer(answer));
    }
    worker.extend([
        ScriptStep::Interrupt,
        ScriptStep::Wait(cancel.clone()),
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        }),
        submit(),
        completed(),
        submit(),
        completed(),
    ]);
    let harness = ScriptedHarness::new(vec![])
        .then(vec![
            submit(),
            ScriptStep::Steer(Admission::Accepted),
            ScriptStep::Wait(done.clone()),
            completed(),
        ])
        .then(worker);
    let engine = wired(harness).await;
    let parent = engine.create("parent").await;
    let child = attached(&engine, &parent, 1, "child").await;
    let grant = start(&engine, &parent, 1).await;
    delegate(&engine, &parent, &child, "first", "First").await;
    engine
        .calls_until("child running", |calls| submits(calls).len() == 2)
        .await;
    let second = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Task,
        from: parent.clone(),
        to: child.clone(),
        request_id: Some("second".into()),
        delivery_id: Some("second".into()),
        queue_after_turn: true,
        policy: Some(minicode_protocol::sessions::DeliveryPolicy::Wake),
        body: "Second".into(),
        ..Default::default()
    };
    scale::batches::record_report(&engine.fixture, &second, "pending").await;
    engine.module.api().reports_ready().await;
    engine
        .until(&child, "assignment queued", |v| {
            !v.session.queued_messages.is_empty()
        })
        .await;
    let controls = engine.harness.gate_controls();
    if delayed {
        let update = AgentMessage {
            kind: AgentMessageKind::Message,
            request_id: Some("update".into()),
            delivery_id: Some("update".into()),
            queue_after_turn: false,
            body: "Update".into(),
            ..second
        };
        scale::batches::record_report(&engine.fixture, &update, "pending").await;
        engine.module.api().reports_ready().await;
        engine.calls_until("child steer offered", |calls| {
            calls.iter().any(|call| matches!(call, Call::Steer { input, .. } if input.text.contains("Update")))
        }).await;
    } else {
        controls.release();
    }
    let held_tree = engine
        .module
        .api()
        .pause_tree(grant, |_, _| Ok(()))
        .await
        .unwrap();
    assert_eq!(held_tree["stopping"], json!([child]));
    let stop = async || {
        let current = engine.fixture.find(&child).await.unwrap();
        engine
            .command(
                "sessions.cancel",
                "user-stop",
                json!({"sessionId":child,"runId":current.run_id}),
            )
            .await
            .unwrap();
    };
    if stop_after == Some(false) {
        stop().await;
    }
    if settled {
        cancel.release();
        engine
            .until(&child, "stopped while held", |v| !v.session.busy)
            .await;
    }
    engine
        .command(
            "sessions.steer",
            "release",
            json!({"sessionId":parent,"text":"Resume"}),
        )
        .await
        .unwrap();
    assert!(held(&engine).await.is_empty());
    if stop_after == Some(true) {
        stop().await;
    }
    let current = engine.fixture.find(&child).await.unwrap();
    assert_eq!(current.session.busy, !settled);
    if stop_after.is_some() {
        assert_eq!(current.session.queue_pause, Some(QueuePause::Stopped));
    }
    cancel.release();
    engine
        .until(&child, "first settlement", |v| !v.session.busy)
        .await;
    barrier(&engine).await;
    if stop_after.is_some() {
        done.release();
        engine
            .until(&parent, "caller settled", |v| !v.session.busy)
            .await;
        let fixture = engine.stop().await;
        let restored = boot(fixture, ScriptedHarness::new(vec![]), Clock::system()).await;
        barrier(&restored).await;
        let saved = restored.fixture.find(&child).await.unwrap();
        assert_eq!(saved.session.queue_pause, Some(QueuePause::Stopped));
        assert_eq!(saved.session.queued_messages.len(), 1);
        assert!(submits(&restored.harness.calls()).is_empty());
        restored.stop().await;
        return;
    }
    if delayed {
        assert_eq!(submits(&engine.harness.calls()).len(), 2);
        controls.release();
        engine
            .until(&child, "late steer answered", |v| {
                v.session.blocks.iter().any(|b| {
                    matches!(&**b, Block::User(u)
                if u.accepted_at.is_some() && u.text.contains("Update"))
                }) || v
                    .session
                    .queued_messages
                    .iter()
                    .any(|q| q.text.contains("Update"))
                    || v.session.busy
            })
            .await;
        barrier(&engine).await;
        let next = engine.fixture.find(&child).await.unwrap();
        assert!(
            next.session.busy || next.session.queued_messages.is_empty(),
            "late steer consumed the only drain of the released child"
        );
        engine
            .until(&child, "assignment drained", |v| {
                !v.session.busy && v.session.queued_messages.is_empty()
            })
            .await;
    }
    let after = engine.fixture.find(&child).await.unwrap();
    assert!(
        after.session.queued_messages.is_empty(),
        "released assignment stranded after cancellation"
    );
    let calls = engine
        .calls_until("second submitted", |calls| {
            submits(calls).iter().any(|i| i.text.contains("Second"))
        })
        .await;
    assert_eq!(
        submits(&calls)
            .iter()
            .filter(|input| input.text.contains("Second"))
            .count(),
        1
    );
    done.release();
    engine.stop().await;
}
use minicode_harness::api::InputWrite;

#[tokio::test]
async fn pause_returns_late_steer_refusal_before_the_users_release_turn() {
    held_refusal(false, None).await;
}

#[tokio::test]
async fn pause_returns_late_safe_boundary_before_the_users_release_turn() {
    held_refusal(true, None).await;
}

#[tokio::test]
async fn pause_returns_lifecycle_refusal_on_both_sides_of_the_hold() {
    for early in [false, true] {
        held_refusal(true, Some(early)).await;
    }
}

async fn held_refusal(safe: bool, early: Option<bool>) {
    let done = Gate::default();
    let boundary = Gate::default();
    let mut script = vec![];
    if safe {
        script.push(ScriptStep::Emit(HarnessSignal::InputCapability {
            supported: true,
        }));
    }
    script.push(submit());
    script.push(if early.is_some() {
        ScriptStep::SafeInputLifecycle {
            first: "queued".into(),
            gate: Some(boundary.clone()),
            then: Some("refused".into()),
        }
    } else if safe {
        ScriptStep::SafeInputDelayed {
            gate: boundary.clone(),
            outcome: InputWrite::BoundaryClosed,
        }
    } else {
        ScriptStep::Steer(Admission::rejected("turn closed"))
    });
    script.extend([
        ScriptStep::Wait(done.clone()),
        completed(),
        submit(),
        completed(),
    ]);
    let harness = ScriptedHarness::new(vec![])
        .then(script)
        .then(vec![submit(), completed()]);
    let gate = harness.gate_controls();
    let engine = wired(if safe {
        harness.with_safe_input()
    } else {
        harness
    })
    .await;
    let parent = engine.create("parent").await;
    let child = attached(&engine, &parent, 1, "child").await;
    let grant = start(&engine, &parent, 1).await;
    delegate(&engine, &parent, &child, "task", "Review").await;
    engine
        .calls_until("offered", |calls| {
            calls
                .iter()
                .any(|call| matches!(call, Call::Steer { .. } | Call::SafeInput { .. }))
        })
        .await;
    engine
        .command(
            "sessions.queue",
            "next",
            json!({"sessionId":parent,"text":"Next","followUp":"queue"}),
        )
        .await
        .unwrap();
    if early == Some(true) {
        boundary.release();
        engine
            .until(&parent, "refused before pause", |s| {
                s.session
                    .queued_messages
                    .iter()
                    .all(|q| q.follow_up != Some(FollowUpBehavior::Steer))
            })
            .await;
    }
    engine
        .module
        .api()
        .pause_tree(grant, |_, _| Ok(()))
        .await
        .unwrap();
    gate.release();
    boundary.release();
    if early.is_some() {
        let value = engine
            .until(&parent, "lifecycle refusal", |s| {
                s.session.queue_pause.is_some() || s.session.queued_messages.len() == 1
            })
            .await;
        assert_eq!(value.session.queue_pause, None);
        assert_eq!(value.session.queued_messages[0].text, "Next");
    }
    until_outcomes(&engine, "refused report returned to ledger", |rows| {
        rows.iter().any(|row| row[3].as_deref() == Some("pending"))
    })
    .await;
    done.release();
    engine
        .until(&parent, "user turn with report", |v| {
            !v.session.busy && messages(v).len() == 1
        })
        .await;
    let calls = engine.harness.calls();
    assert_eq!(submits(&calls).len(), 3);
    assert!(submits(&calls)[2].text.ends_with("Next"));
    assert!(submits(&calls)[2].text.contains("outcome"));
    engine.stop().await;
}
use minicode_kernel::ManualClock;
use minicode_protocol::sessions::SessionsUsageLimitUpdate;
use minicode_sessions::core::usage_resume::RECHECK;

#[tokio::test]
async fn pause_stop_all_alone_allows_a_new_explicit_quota_resume() {
    let start_ms = 1_800_000_000_000;
    let reset = start_ms + 600_000;
    let clock = ManualClock::new(start_ms);
    let harness = ScriptedHarness::new(vec![])
        .then(vec![
            submit(),
            ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::UsageLimited {
                resets_at: Some(reset),
                window: None,
            })),
            completed(),
            submit(),
            completed(),
        ])
        .then(stopped_turn());
    let engine = boot(Fixture::with_agents().await, harness, clock.clock()).await;
    let parent = engine.create("parent").await;
    let child = attached(&engine, &parent, 1, "child").await;
    engine.send(&parent, "start", "Coordinate").await.unwrap();
    engine
        .until(&parent, "limited", |v| {
            !v.session.busy && v.session.usage_limit.is_some()
        })
        .await;
    delegate(&engine, &parent, &child, "task", "Review").await;
    engine
        .calls_until("child running", |calls| submits(calls).len() == 2)
        .await;
    engine
        .command(
            "sessions.cancel",
            "all",
            json!({"sessionId":parent, "agents":true}),
        )
        .await
        .unwrap();
    engine
        .until(&child, "child stopped", |s| !s.session.busy)
        .await;
    engine
        .command(
            SessionsUsageLimitUpdate::NAME,
            "arm",
            json!({"sessionId":parent,"resumeAtReset":true}),
        )
        .await
        .unwrap();
    barrier(&engine).await;
    let roots = engine
        .fixture
        .rows("SELECT id FROM sessions WHERE json_extract(body,'$.stopHold.root')=id")
        .await;
    assert_eq!(roots, [vec![Some(parent.clone())]]);
    tokio::time::pause();
    clock.set_ms(reset + 60_000);
    tokio::time::advance(RECHECK + Duration::from_millis(1)).await;
    tokio::task::yield_now().await;
    barrier(&engine).await;
    tokio::time::resume();
    let due = engine.fixture.find(&parent).await.unwrap();
    assert!(
        due.session.busy || due.session.usage_limit.is_none(),
        "Stop all blocked a later explicit quota resume"
    );
    engine
        .until(&parent, "automatic continuation", |s| {
            !s.session.busy && s.session.usage_limit.is_none()
        })
        .await;
    let calls = engine.harness.calls();
    assert_eq!(submits(&calls).len(), 3);
    assert!(
        submits(&calls)[2]
            .text
            .contains("Continue from where you left off.")
    );
    engine.stop().await;
}

#[tokio::test]
async fn pause_quota_reset_is_unspent_until_release_on_either_side_of_restart() {
    quota_reset(false).await;
}

#[tokio::test]
async fn pause_quota_reset_rearms_when_stop_all_and_tree_end_together() {
    quota_reset(true).await;
}

async fn quota_reset(stop_all: bool) {
    for overdue in [false, true] {
        let start_ms = 1_800_000_000_000;
        let reset = start_ms + 600_000;
        let clock = ManualClock::new(start_ms);
        let done = Gate::default();
        let parent_steps = if stop_all {
            stopped_turn()
        } else {
            vec![submit(), ScriptStep::Wait(done.clone()), completed()]
        };
        let mut delayed = stopped_turn();
        delayed.insert(2, ScriptStep::Wait(done.clone()));
        let harness = ScriptedHarness::new(vec![])
            .then(parent_steps)
            .then(vec![
                submit(),
                ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::UsageLimited {
                    resets_at: Some(reset),
                    window: None,
                })),
                completed(),
            ])
            .then(delayed);
        let mut descriptor = harness.descriptor().clone();
        descriptor.capabilities.steer = false;
        let engine = boot(
            Fixture::with_agents().await,
            harness.with_descriptor(descriptor),
            clock.clock(),
        )
        .await;
        let parent = engine.create("parent").await;
        let child = attached(&engine, &parent, 1, "child").await;
        let grant = start(&engine, &parent, 1).await;
        delegate(&engine, &parent, &child, "task", "Review").await;
        engine
            .until(&child, "limited", |v| {
                !v.session.busy && v.session.usage_limit.is_some()
            })
            .await;
        engine
            .command(
                SessionsUsageLimitUpdate::NAME,
                "arm",
                json!({"sessionId":child,"resumeAtReset":true}),
            )
            .await
            .unwrap();
        let grandchild = if stop_all {
            let id = attached(&engine, &child, 2, "grandchild").await;
            delegate(&engine, &child, &id, "review", "Review more").await;
            engine
                .calls_until("grandchild running", |calls| submits(calls).len() == 3)
                .await;
            Some(id)
        } else {
            None
        };
        engine
            .module
            .api()
            .pause_tree(grant, |_, _| Ok(()))
            .await
            .unwrap();
        if let Some(id) = grandchild {
            engine
                .command(
                    "sessions.cancel",
                    "all",
                    json!({"sessionId":parent, "agents":true}),
                )
                .await
                .unwrap();
            let roots = engine.fixture.rows("SELECT id,json_extract(body,'$.stopHold.root') FROM sessions WHERE json_array_length(body,'$.stopHold.pauses')>0").await;
            assert!(
                roots
                    .iter()
                    .any(|r| r[0].as_ref() == Some(&child) && r[1].as_ref() == Some(&parent)),
                "{roots:?}"
            );
            done.release();
            engine
                .until(&id, "grandchild stopped", |s| !s.session.busy)
                .await;
        }
        done.release();
        engine.until(&parent, "settled", |v| !v.session.busy).await;
        let fixture = engine.stop().await;
        if overdue {
            clock.set_ms(reset + 60_000);
        }
        let harness = ScriptedHarness::new(vec![submit(), completed(), submit(), completed()])
            .then(vec![submit(), completed(), submit(), completed()])
            .then(vec![submit(), completed()]);
        let engine = boot(fixture, harness, clock.clock()).await;
        barrier(&engine).await;
        tokio::time::pause();
        clock.set_ms(reset + 60_000);
        tokio::time::advance(RECHECK + Duration::from_millis(1)).await;
        tokio::task::yield_now().await;
        barrier(&engine).await;
        tokio::time::resume();
        let saved = engine.fixture.find(&child).await.unwrap();
        assert!(
            saved
                .session
                .usage_limit
                .is_some_and(|limit| limit.resume_at_reset),
            "pause spent the quota intent"
        );
        assert!(submits(&engine.harness.calls()).is_empty());
        engine.send(&parent, "resume", "Resume").await.unwrap();
        engine
            .until(&child, "automatic continuation", |v| {
                !v.session.busy && v.session.usage_limit.is_none()
            })
            .await;
        barrier(&engine).await;
        assert_eq!(
            submits(&engine.harness.calls())
                .iter()
                .filter(|input| input.text.contains("Continue from where you left off."))
                .count(),
            1
        );
        engine.stop().await;
    }
}
