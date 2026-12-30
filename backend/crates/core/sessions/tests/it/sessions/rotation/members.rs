use super::*;

#[tokio::test]
async fn inactive_archived_history_is_skipped_without_hiding_live_descendants() {
    let gate = Gate::default();
    let engine = Engine::start(
        claude_fake(vec![ScriptStep::Submit(Admission::Accepted), completed()])
            .then(vec![
                ScriptStep::Submit(Admission::Accepted),
                text("parent streaming"),
                ScriptStep::Interrupt,
                ScriptStep::Emit(HarnessSignal::TurnSettled {
                    outcome: TurnOutcome::Cancelled,
                }),
            ])
            .then(vec![
                ScriptStep::Submit(Admission::Accepted),
                text("grandchild running"),
                ScriptStep::Wait(gate.clone()),
                completed(),
            ]),
    )
    .await;
    let parent = engine.create("parent").await;
    for (id, above, archived) in [
        ("historical-child", parent.as_str(), true),
        ("live-grandchild", "historical-child", false),
    ] {
        let mut saved = engine.fixture.session(id, Vec::new());
        saved.archived = archived;
        saved.session.parent_session_id = Some(above.into());
        engine
            .fixture
            .save(
                &saved,
                None,
                super::super::fields(),
                minicode_sessions::store::SaveEvent::Changed,
            )
            .await;
    }
    engine.send(&parent, "parent-send", "Parent").await.unwrap();
    shown(&engine, &parent, "parent streaming").await;
    engine
        .send("live-grandchild", "grandchild-send", "Grandchild")
        .await
        .unwrap();
    shown(&engine, "live-grandchild", "grandchild running").await;
    let req = rotation_request(vec![parent.clone()]);
    let waiting = engine.core().prepare_rotation(req.clone()).await.unwrap();
    assert!(
        waiting
            .blockers
            .iter()
            .any(|b| b.session_id == "live-grandchild" && b.reason == "subagent_running")
    );
    assert!(
        !waiting
            .blockers
            .iter()
            .any(|b| b.session_id == "historical-child")
    );
    assert!(engine.fixture.rows("SELECT id FROM sessions WHERE id='historical-child' AND json_type(body,'$.rotationContinuation')='object'").await.is_empty());
    assert!(
        !engine
            .harness
            .calls()
            .iter()
            .any(|c| matches!(c, Call::Interrupt { .. }))
    );
    gate.release();
    engine
        .until("live-grandchild", "grandchild completed", |v| {
            v.status == SessionStatus::Idle
        })
        .await;
    engine.core().prepare_rotation(req.clone()).await.unwrap();
    engine
        .until(&parent, "parent stopped streaming", |v| {
            v.status == SessionStatus::Idle
        })
        .await;
    prepared(&engine, &req).await;
    engine
        .core()
        .finish_rotation(req, RotationOutcome::Switched)
        .await
        .unwrap();
    submitted(&engine, &parent, 3).await;
    engine.stop().await;
}

#[tokio::test]
async fn late_dependencies_finish_and_preparation_rechecks_already_admitted_peers() {
    let tools = Gate::default();
    let child = Gate::default();
    let peer = Gate::default();
    let engine = Engine::start(
        claude_fake(vec![ScriptStep::Submit(Admission::Accepted), completed()])
            .then(vec![
                ScriptStep::Submit(Admission::Accepted),
                tool("parent-tool"),
                text("parent running"),
                ScriptStep::Wait(tools.clone()),
                ended("parent-tool"),
                text("parent tool ended"),
                ScriptStep::Interrupt,
                ScriptStep::Emit(HarnessSignal::TurnSettled {
                    outcome: TurnOutcome::Cancelled,
                }),
            ])
            .then(vec![
                ScriptStep::Submit(Admission::Accepted),
                tool("peer-tool"),
                text("peer running"),
                ScriptStep::Wait(peer.clone()),
                ended("peer-tool"),
                completed(),
            ])
            .then(vec![
                ScriptStep::Submit(Admission::Accepted),
                text("new dependency running"),
                ScriptStep::Wait(child.clone()),
                completed(),
            ]),
    )
    .await;
    let parent = engine.create("parent").await;
    engine.send(&parent, "parent-send", "Parent").await.unwrap();
    shown(&engine, &parent, "parent running").await;
    let req = rotation_request(vec![parent.clone()]);
    let existing_peer = engine.create("peer-in-gap").await;
    engine
        .send(&existing_peer, "peer-send", "Peer admitted before prepare")
        .await
        .unwrap();
    shown(&engine, &existing_peer, "peer running").await;
    let mut dependent = engine.fixture.session("late-dependency", Vec::new());
    dependent.session.parent_session_id = Some(parent.clone());
    engine
        .fixture
        .save(
            &dependent,
            None,
            super::super::fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
    let waiting = engine.core().prepare_rotation(req.clone()).await.unwrap();
    assert!(
        waiting
            .blockers
            .iter()
            .any(|b| b.session_id == existing_peer)
    );
    engine
        .send(
            "late-dependency",
            "dependency-send",
            "Complete the admitted parent's dependency",
        )
        .await
        .unwrap();
    shown(&engine, "late-dependency", "new dependency running").await;
    let mut new_child = engine.fixture.session("new-dependency", Vec::new());
    new_child.session.parent_session_id = Some(parent.clone());
    engine
        .fixture
        .save(
            &new_child,
            None,
            super::super::fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
    engine
        .send("new-dependency", "new-dependency-send", "New dependency")
        .await
        .unwrap();
    engine
        .until("new-dependency", "new dependency completed", |v| {
            v.status == SessionStatus::Idle
        })
        .await;
    tools.release();
    shown(&engine, &parent, "parent tool ended").await;
    peer.release();
    engine
        .until(&existing_peer, "peer completed naturally", |v| {
            v.status == SessionStatus::Idle
        })
        .await;
    let waiting = engine.core().prepare_rotation(req.clone()).await.unwrap();
    assert!(
        waiting
            .blockers
            .iter()
            .any(|b| b.session_id == "late-dependency" && b.reason == "subagent_running")
    );
    assert!(
        !engine
            .harness
            .calls()
            .iter()
            .any(|c| matches!(c, Call::Interrupt { .. }))
    );
    child.release();
    engine
        .until("late-dependency", "dependency completed naturally", |v| {
            v.status == SessionStatus::Idle
        })
        .await;
    engine.core().prepare_rotation(req.clone()).await.unwrap();
    engine
        .until(&parent, "parent streaming interrupted after drain", |v| {
            v.status == SessionStatus::Idle
        })
        .await;
    prepared(&engine, &req).await;
    engine
        .core()
        .finish_rotation(req, RotationOutcome::Switched)
        .await
        .unwrap();
    submitted(&engine, &parent, 5).await;
    engine.stop().await;
}

#[tokio::test]
async fn archive_after_intent_creation_still_supersedes_the_operation() {
    let gate = Gate::default();
    let engine = Engine::start(claude_fake(vec![
        ScriptStep::Submit(Admission::Accepted),
        tool("work"),
        text("working"),
        ScriptStep::Wait(gate.clone()),
        ended("work"),
        text("drained"),
        completed(),
    ]))
    .await;
    let parent = engine.create("parent").await;
    let mut child = engine.fixture.session("child", Vec::new());
    child.session.parent_session_id = Some(parent.clone());
    engine
        .fixture
        .save(
            &child,
            None,
            super::super::fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
    engine.send(&parent, "send", "Parent").await.unwrap();
    shown(&engine, &parent, "working").await;
    let req = rotation_request(vec![parent.clone()]);
    assert!(
        !engine
            .core()
            .prepare_rotation(req.clone())
            .await
            .unwrap()
            .ready
    );
    engine
        .module
        .api()
        .update_session(
            AppId::MINICODE,
            &SessionId("child".into()),
            minicode_sessions::metadata::SessionPatch {
                archived: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    gate.release();
    shown(&engine, &parent, "drained").await;
    let refused = engine
        .core()
        .prepare_rotation(req.clone())
        .await
        .unwrap_err();
    assert_eq!(refused.reason.as_deref(), Some("rotation_superseded"));
    engine
        .core()
        .finish_rotation(req, RotationOutcome::Superseded)
        .await
        .unwrap();
    assert!(
        !engine
            .harness
            .calls()
            .iter()
            .any(|c| matches!(c, Call::Interrupt { .. }))
    );
    engine.stop().await;
}

#[tokio::test]
async fn deleting_a_member_preserves_live_member_and_other_operation_ownership() {
    use minicode_protocol::sessions::SessionsQueue;
    use serde_json::json;
    for same_operation in [true, false] {
        let engine = Engine::start(claude_fake(vec![
            ScriptStep::Submit(Admission::Accepted),
            completed(),
        ]))
        .await;
        let gone = engine.create("gone").await;
        let live = engine.create("live").await;
        let first = rotation_request(if same_operation {
            vec![gone.clone(), live.clone()]
        } else {
            vec![gone.clone()]
        });
        assert!(
            engine
                .core()
                .prepare_rotation(first.clone())
                .await
                .unwrap()
                .ready
        );
        let mut second = rotation_request(vec![live.clone()]);
        second.operation_id = "unrelated-operation".into();
        if !same_operation {
            assert!(
                engine
                    .core()
                    .prepare_rotation(second.clone())
                    .await
                    .unwrap()
                    .ready
            );
        }
        let late = engine.create("late-root").await;
        super::super::run::<SessionsQueue>(
            &engine,
            "queue",
            &late,
            json!({"text":"Wait for the surviving ownership"}),
        )
        .await
        .unwrap();
        engine
            .core()
            .delete_session(&SessionId(gone.clone()))
            .await
            .unwrap();
        assert!(engine.fixture.find(&gone).await.is_none());
        assert!(engine.fixture.find(&live).await.is_some());
        assert_eq!(
            engine
                .send(&late, "still-held", "Not yet")
                .await
                .unwrap_err()
                .reason
                .as_deref(),
            Some("account_rotation_pending")
        );
        let pending = engine.core().rotation_pending().await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(
            pending[0].operation_id,
            if same_operation {
                &first.operation_id
            } else {
                &second.operation_id
            }
            .as_str()
        );
        if !same_operation {
            assert!(
                engine
                    .core()
                    .finish_rotation(first, RotationOutcome::Superseded)
                    .await
                    .unwrap()
                    .ready
            );
            assert_eq!(
                engine
                    .send(&late, "other-operation-still-held", "Not yet either")
                    .await
                    .unwrap_err()
                    .reason
                    .as_deref(),
                Some("account_rotation_pending")
            );
        } else {
            second = first;
        }
        assert!(submits(&engine.harness.calls()).is_empty());
        assert_eq!(
            engine
                .fixture
                .find(&late)
                .await
                .unwrap()
                .session
                .queued_messages
                .len(),
            1
        );
        assert!(
            engine
                .core()
                .finish_rotation(second, RotationOutcome::Switched)
                .await
                .unwrap()
                .ready
        );
        engine.until(&late, "queue released by its actual final owner", |v| v.status == SessionStatus::Idle && v.session.queued_messages.is_empty() && v.session.blocks.iter().any(|b| matches!(&**b, Block::User(u) if u.text == "Wait for the surviving ownership"))).await;
        let fresh = engine.create("fresh-root").await;
        engine
            .send(&fresh, "fresh-send", "New root is no longer held")
            .await
            .unwrap();
        engine
            .until(&fresh, "fresh root completed", |v| {
                v.status == SessionStatus::Idle
                    && v.session
                        .blocks
                        .iter()
                        .any(|b| matches!(&**b, Block::User(_)))
            })
            .await;
        assert_eq!(submits(&engine.harness.calls()).len(), 2);
        engine.stop().await;
    }
}

#[tokio::test]
async fn missing_cold_rotation_member_is_pruned_before_operation_teardown() {
    use minicode_protocol::sessions::SessionsQueue;
    use serde_json::json;
    let engine = Engine::start(claude_fake(vec![
        ScriptStep::Submit(Admission::Accepted),
        completed(),
    ]))
    .await;
    let cold = engine.fixture.session("cold-owned", Vec::new());
    engine
        .fixture
        .save(
            &cold,
            None,
            super::super::fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
    let req = rotation_request(vec!["cold-owned".into()]);
    let saved = serde_json::to_string(
        &json!({"request":req,"runId":null,"nativeId":null,"harness":"claude",
        "cwd":cold.session.cwd,"stage":"waiting","interrupted":false,"error":null}),
    )
    .unwrap();
    engine.fixture.store.write(move |tx| {
        tx.execute("UPDATE sessions SET body=json_set(body,'$.rotationContinuation',json(?1)) WHERE id='cold-owned'", [saved])?;
        Ok(())
    }).await.unwrap();
    assert_eq!(engine.core().rotation_pending().await.unwrap().len(), 1);
    let late = engine.create("late-root").await;
    super::super::run::<SessionsQueue>(
        &engine,
        "queue",
        &late,
        json!({"text":"Released after missing ownership is pruned"}),
    )
    .await
    .unwrap();
    assert_eq!(
        engine
            .send(&late, "held", "Not yet")
            .await
            .unwrap_err()
            .reason
            .as_deref(),
        Some("account_rotation_pending")
    );
    engine
        .fixture
        .sql("DELETE FROM sessions WHERE id='cold-owned'")
        .await;
    assert!(
        engine
            .core()
            .finish_rotation(req, RotationOutcome::Superseded)
            .await
            .unwrap()
            .ready
    );
    assert!(engine.core().rotation_pending().await.unwrap().is_empty());
    engine.until(&late, "queue rearmed after missing member teardown", |v| v.status == SessionStatus::Idle && v.session.queued_messages.is_empty() && v.session.blocks.iter().any(|b| matches!(&**b, Block::User(u) if u.text == "Released after missing ownership is pruned"))).await;
    assert_eq!(submits(&engine.harness.calls()).len(), 1);
    engine.stop().await;
}
