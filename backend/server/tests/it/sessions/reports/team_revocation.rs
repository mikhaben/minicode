use super::*;
use minicode_kernel::SessionId;
use minicode_protocol::sessions::{Actor, Coordination, DeliveryPolicy};
use minicode_sessions::metadata::SessionPatch;

#[tokio::test]
async fn resuming_paused_queue_after_restart_drops_revoked_team_finding_and_answer() {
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
    let worker_a = attached(&first, &parent, 1, "create-a").await;
    let worker_b = attached(&first, &parent, 1, "create-b").await;
    let members = [worker_a.clone(), worker_b.clone()];
    first
        .fixture
        .store
        .write(move |tx| {
            for member in members {
                tx.execute(
                    "INSERT OR REPLACE INTO session_attributes (session_id, namespace, key, kind, value) \
                     VALUES (?1, 'module:agents', 'team', 'string', 'core')",
                    [member],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();

    first.send(&worker_b, "initial", "Start B").await.unwrap();
    first
        .until(&worker_b, "worker B pauses on approval", |v| {
            crate::support::pending_approval(v).is_some()
        })
        .await;
    first
        .command(
            "sessions.queue",
            "owner-before",
            json!({"sessionId": worker_b, "text": "Keep paused", "followUp": "queue"}),
        )
        .await
        .unwrap();
    first
        .command("sessions.cancel", "stop-b", json!({"sessionId": worker_b}))
        .await
        .unwrap();
    let paused =
        |v: &HostSession| !v.session.busy && v.session.queue_status == Some(QueueStatus::Paused);
    first
        .until(&worker_b, "worker B queue paused", paused)
        .await;
    first
        .send(&worker_b, "independent", "Settle while paused")
        .await
        .unwrap();
    first
        .until(&worker_b, "worker B settled with paused queue", |v| {
            paused(v)
                && v.session.blocks.iter().any(|b| {
                    matches!(&**b, Block::User(u)
                        if u.id == "independent"
                        && u.turn.as_ref().is_some_and(|t| t.ended_at.is_some()))
                })
        })
        .await;

    let finding = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Message,
        coordination: Some(Coordination::Finding),
        policy: Some(DeliveryPolicy::Passive),
        from: worker_a.clone(),
        to: worker_b.clone(),
        delivery_id: Some("team:a:revoked-finding".into()),
        request_id: Some("revoked-finding".into()),
        body: "REVOKED_QUEUED_FINDING".into(),
        ..Default::default()
    };
    let answer = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Message,
        coordination: Some(Coordination::Answer),
        policy: Some(DeliveryPolicy::Passive),
        from: worker_a.clone(),
        to: worker_b.clone(),
        delivery_id: Some("answer:team:b:q1".into()),
        question_id: Some("team:b:q1".into()),
        request_id: Some("revoked-answer".into()),
        body: "REVOKED_QUEUED_ANSWER".into(),
        ..Default::default()
    };
    let wake = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Task,
        policy: Some(DeliveryPolicy::Wake),
        from: parent.clone(),
        to: worker_b.clone(),
        delivery_id: Some("coord:parent:wake-1".into()),
        request_id: Some("wake-1".into()),
        body: "Parent wake task".into(),
        ..Default::default()
    };
    let watcher_b = worker_b.clone();
    let rows = vec![
        (
            "team:a:revoked-finding",
            worker_a.clone(),
            "team",
            "passive",
            finding,
        ),
        (
            "answer:team:b:q1",
            worker_a.clone(),
            "team",
            "passive",
            answer,
        ),
        (
            "coord:parent:wake-1",
            parent.clone(),
            "linked",
            "wake",
            wake,
        ),
    ];
    first
        .fixture
        .store
        .write(move |tx| {
            for (id, target, route, policy, msg) in rows {
                tx.execute(
                    "INSERT INTO agent_batches \
                     (delivery_id, watcher_id, target_id, kind, messages, state, policy, route) \
                     VALUES (?1, ?2, ?3, 'coordination', ?4, 'pending', ?5, ?6)",
                    rusqlite::params![
                        id,
                        watcher_b,
                        target,
                        json!([msg]).to_string(),
                        policy,
                        route
                    ],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();
    first.module.api().reports_ready().await;
    first
        .until(&worker_b, "mixed group admitted into paused queue", |v| {
            paused(v)
                && v.session.queued_messages.iter().any(|q| {
                    let ids: Vec<_> = q
                        .agent_messages
                        .iter()
                        .filter_map(|m| m.delivery_id.as_deref())
                        .collect();
                    ids == [
                        "team:a:revoked-finding",
                        "answer:team:b:q1",
                        "coord:parent:wake-1",
                    ]
                })
        })
        .await;

    first
        .core()
        .update_session(
            AppId::MINICODE,
            &SessionId(worker_a.clone()),
            SessionPatch {
                archived: Some(true),
                ..SessionPatch::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        first
            .fixture
            .rows(
                "SELECT delivery_id, state FROM agent_batches \
                 WHERE delivery_id IN ('team:a:revoked-finding', 'answer:team:b:q1', 'coord:parent:wake-1') \
                 ORDER BY delivery_id"
            )
            .await,
        [
            [
                Some("answer:team:b:q1".to_owned()),
                Some("superseded".to_owned())
            ],
            [
                Some("coord:parent:wake-1".to_owned()),
                Some("accepted".to_owned())
            ],
            [
                Some("team:a:revoked-finding".to_owned()),
                Some("superseded".to_owned())
            ],
        ]
    );
    first
        .command(
            "sessions.queue.remove",
            "remove-owner-before",
            json!({"sessionId": worker_b, "queueId": "owner-before"}),
        )
        .await
        .unwrap();
    let fixture = first.stop().await;

    let second = engine(
        fixture,
        ScriptedHarness::new(Vec::new())
            .then(vec![submit(), completed()])
            .then(vec![submit(), completed()]),
    )
    .await;
    second
        .until(&worker_b, "paused queue restored across restart", paused)
        .await;
    second
        .command(
            "sessions.queue.resume",
            "resume-b",
            json!({"sessionId": worker_b}),
        )
        .await
        .unwrap();
    let drained = second
        .until(&worker_b, "resumed turn completes", |v| {
            !v.session.busy && v.session.queued_messages.is_empty()
        })
        .await;
    let calls = second.harness.calls();
    let inputs = submits(&calls);
    assert_eq!(
        inputs
            .iter()
            .filter(|input| input.text.contains("Parent wake task"))
            .count(),
        1,
        "expected exactly one parent wake task submit: {inputs:?}"
    );
    assert!(
        !inputs
            .iter()
            .any(|input| input.text.contains("REVOKED_QUEUED_FINDING")
                || input.text.contains("REVOKED_QUEUED_ANSWER")),
        "revoked peer finding/answer must never reach harness: {inputs:?}"
    );
    let turn_block = drained
        .session
        .blocks
        .iter()
        .rev()
        .find_map(|b| match &**b {
            Block::User(u) if !u.agent_messages.is_empty() => Some(u),
            _ => None,
        })
        .expect("resumed turn user block");
    assert_eq!(turn_block.agent_messages.len(), 1);
    assert_eq!(
        turn_block.agent_messages[0].delivery_id.as_deref(),
        Some("coord:parent:wake-1")
    );
    assert_eq!(turn_block.actor.as_deref(), Some(&Actor::agent(&parent)));
    let provenance = turn_block
        .turn
        .as_ref()
        .and_then(|t| t.provenance.as_ref())
        .expect("turn provenance");
    assert_eq!(provenance.initiated_by, Actor::agent(&parent));
    assert_eq!(
        provenance
            .task
            .as_ref()
            .map(|task| task.sender_session_id.as_str()),
        Some(parent.as_str())
    );
    second.stop().await;
}
