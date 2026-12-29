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

pub(super) struct HoldMixedPreparation {
    token: &'static str,
    pub(super) started: Gate,
    pub(super) finish: Gate,
    sources: std::sync::Mutex<Vec<String>>,
}

impl HoldMixedPreparation {
    pub(super) fn new(token: &'static str) -> Arc<Self> {
        Arc::new(Self {
            token,
            started: Gate::default(),
            finish: Gate::default(),
            sources: std::sync::Mutex::new(Vec::new()),
        })
    }
}

#[async_trait::async_trait]
impl minicode_sessions::ports::PromptPreparer for HoldMixedPreparation {
    async fn prepare(
        &self,
        _: &minicode_kernel::SessionId,
        text: &str,
        _: &minicode_sessions::ports::PromptContext,
    ) -> Result<String, BackendError> {
        self.sources.lock().unwrap().push(text.to_owned());
        if text.contains(self.token) {
            self.started.release();
            self.finish.released().await;
        }
        Ok(format!("[prepared]\n{text}"))
    }
}

async fn setup_paused_team(
    prep: Arc<HoldMixedPreparation>,
    harness: ScriptedHarness,
) -> (Engine, String, String, String) {
    let eng = Engine::wired(
        Fixture::with_agents().await,
        harness,
        Clock::system(),
        Wiring {
            agents: Some(Arc::new(Ledger::new())),
            preparer: Some(prep),
            ..Default::default()
        },
    )
    .await;
    let parent = eng.create("create-parent").await;
    let worker_a = attached(&eng, &parent, 1, "create-a").await;
    let worker_b = attached(&eng, &parent, 1, "create-b").await;
    let members = [worker_a.clone(), worker_b.clone()];
    eng.fixture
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

    eng.send(&worker_b, "initial", "Start B").await.unwrap();
    eng.until(&worker_b, "worker B pauses on approval", |v| {
        crate::support::pending_approval(v).is_some()
    })
    .await;
    eng.command(
        "sessions.queue",
        "owner-before",
        json!({"sessionId": worker_b, "text": "Keep paused", "followUp": "queue"}),
    )
    .await
    .unwrap();
    eng.command("sessions.cancel", "stop-b", json!({"sessionId": worker_b}))
        .await
        .unwrap();
    let paused =
        |v: &HostSession| !v.session.busy && v.session.queue_status == Some(QueueStatus::Paused);
    eng.until(&worker_b, "worker B queue paused", paused).await;
    eng.send(&worker_b, "independent", "Settle while paused")
        .await
        .unwrap();
    eng.until(&worker_b, "worker B settled with paused queue", |v| {
        paused(v)
            && v.session.blocks.iter().any(|b| {
                matches!(&**b, Block::User(u)
                    if u.id == "independent"
                    && u.turn.as_ref().is_some_and(|t| t.ended_at.is_some()))
            })
    })
    .await;
    (eng, parent, worker_a, worker_b)
}

#[tokio::test]
async fn revocation_during_prompt_preparation_drops_revoked_finding_before_submit() {
    let prep = HoldMixedPreparation::new("REVOKED_QUEUED_FINDING");
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![
            submit(),
            ask_approval("hold"),
            ScriptStep::Interrupt,
            ScriptStep::Emit(HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Cancelled,
            }),
            submit(),
            completed(),
            submit(),
            completed(),
            submit(),
            completed(),
        ])
        .then(vec![
            submit(),
            completed(),
            submit(),
            completed(),
            submit(),
            completed(),
            submit(),
            completed(),
        ]);
    let (eng, parent, worker_a, worker_b) = setup_paused_team(prep.clone(), harness).await;
    let paused =
        |v: &HostSession| !v.session.busy && v.session.queue_status == Some(QueueStatus::Paused);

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
    eng.fixture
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
    eng.module.api().reports_ready().await;
    eng.until(&worker_b, "mixed group admitted into paused queue", |v| {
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
    eng.command(
        "sessions.queue.remove",
        "remove-owner-before",
        json!({"sessionId": worker_b, "queueId": "owner-before"}),
    )
    .await
    .unwrap();
    eng.command(
        "sessions.queue.resume",
        "resume-b",
        json!({"sessionId": worker_b}),
    )
    .await
    .unwrap();
    tokio::time::timeout(crate::support::test_module::WAIT, prep.started.released())
        .await
        .unwrap();
    let preparing = eng
        .until(&worker_b, "mixed turn entered preparation", |v| {
            v.session.busy
                && v.session.blocks.iter().rev().any(|b| {
                    matches!(&**b, Block::User(u)
                        if u.agent_messages.iter().any(|m| m.delivery_id.as_deref() == Some("coord:parent:wake-1"))
                        && u.turn.as_ref().is_some_and(|t| t.dispatched_at.is_none()))
                })
        })
        .await;
    assert!(preparing.session.queued_messages.is_empty());

    eng.core()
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
    prep.finish.release();

    let drained = eng
        .until(&worker_b, "prepared turn completes after revocation", |v| {
            !v.session.busy && v.session.queued_messages.is_empty()
        })
        .await;
    let calls = eng.harness.calls();
    let inputs = submits(&calls);
    let wake_submits: Vec<_> = inputs
        .iter()
        .filter(|input| input.text.contains("Parent wake task"))
        .collect();
    assert_eq!(
        wake_submits.len(),
        1,
        "expected exactly one parent wake task submit: {inputs:?}"
    );
    assert!(
        wake_submits[0].text.starts_with("[prepared]\n"),
        "revalidated turn must be freshly re-prepared: {:?}",
        wake_submits[0].text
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
    assert!(
        !turn_block.text.contains("REVOKED_QUEUED_FINDING")
            && !turn_block.text.contains("REVOKED_QUEUED_ANSWER"),
        "saved UserBlock must exclude revoked text: {}",
        turn_block.text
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
    eng.stop().await;
}

#[tokio::test]
async fn revocation_during_preparation_drops_now_empty_report_only_turn() {
    let prep = HoldMixedPreparation::new("REVOKED_ONLY_FINDING");
    let harness = ScriptedHarness::new(Vec::new())
        .then(vec![
            submit(),
            ask_approval("hold"),
            ScriptStep::Interrupt,
            ScriptStep::Emit(HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Cancelled,
            }),
            submit(),
            completed(),
            submit(),
            completed(),
            submit(),
            completed(),
        ])
        .then(vec![
            submit(),
            completed(),
            submit(),
            completed(),
            submit(),
            completed(),
            submit(),
            completed(),
        ]);
    let (eng, _parent, worker_a, worker_b) = setup_paused_team(prep.clone(), harness).await;
    let paused =
        |v: &HostSession| !v.session.busy && v.session.queue_status == Some(QueueStatus::Paused);

    let only_finding = AgentMessage {
        version: 1,
        kind: AgentMessageKind::Message,
        coordination: Some(Coordination::Finding),
        policy: Some(DeliveryPolicy::Wake),
        from: worker_a.clone(),
        to: worker_b.clone(),
        delivery_id: Some("team:a:only-finding".into()),
        request_id: Some("only-finding".into()),
        body: "REVOKED_ONLY_FINDING".into(),
        ..Default::default()
    };
    let watcher_b = worker_b.clone();
    let target_a = worker_a.clone();
    eng.fixture
        .store
        .write(move |tx| {
            tx.execute(
                "INSERT INTO agent_batches \
                 (delivery_id, watcher_id, target_id, kind, messages, state, policy, route) \
                 VALUES ('team:a:only-finding', ?1, ?2, 'coordination', ?3, 'pending', 'wake', 'team')",
                rusqlite::params![watcher_b, target_a, json!([only_finding]).to_string()],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    eng.module.api().reports_ready().await;
    eng.until(
        &worker_b,
        "report-only finding admitted to paused queue",
        |v| {
            paused(v)
                && v.session.queued_messages.iter().any(|q| {
                    q.agent_messages
                        .iter()
                        .any(|m| m.delivery_id.as_deref() == Some("team:a:only-finding"))
                })
        },
    )
    .await;
    eng.command(
        "sessions.queue.remove",
        "remove-owner-before",
        json!({"sessionId": worker_b, "queueId": "owner-before"}),
    )
    .await
    .unwrap();
    eng.command(
        "sessions.queue.resume",
        "resume-b",
        json!({"sessionId": worker_b}),
    )
    .await
    .unwrap();
    tokio::time::timeout(crate::support::test_module::WAIT, prep.started.released())
        .await
        .unwrap();

    eng.core()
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
    prep.finish.release();

    let after_abort = eng
        .until(
            &worker_b,
            "now-empty report-only turn aborted to idle",
            |v| !v.session.busy && v.session.queued_messages.is_empty(),
        )
        .await;
    assert!(
        !after_abort
            .session
            .blocks
            .iter()
            .any(|b| { matches!(&**b, Block::User(u) if u.text.contains("REVOKED_ONLY_FINDING")) }),
        "aborted report-only block must be removed from session blocks"
    );
    let calls = eng.harness.calls();
    assert!(
        !submits(&calls)
            .iter()
            .any(|input| input.text.contains("REVOKED_ONLY_FINDING")),
        "now-empty report-only input must never reach harness: {:?}",
        submits(&calls)
    );

    eng.send(&worker_b, "after-abort", "After empty abort")
        .await
        .unwrap();
    eng.until(&worker_b, "follow-up turn completes cleanly", |v| {
        !v.session.busy
            && v.session.blocks.iter().any(|b| {
                matches!(&**b, Block::User(u)
                    if u.id == "after-abort"
                    && u.turn.as_ref().is_some_and(|t| t.ended_at.is_some()))
            })
    })
    .await;
    eng.stop().await;
}
