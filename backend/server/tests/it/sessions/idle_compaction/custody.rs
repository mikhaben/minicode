use super::*;

#[tokio::test]
async fn an_unreported_descendant_outcome_blocks_atomic_admission() {
    use minicode_protocol::sessions::{Block, LatestTurn, TurnState, UserBlock};
    use minicode_sessions::agents::{CreationKind, NewCreation};
    use minicode_sessions::decide::CommandContext;
    let clock = ManualClock::new(START);
    let engine = Engine::wired(
        Fixture::with_agents().await,
        ScriptedHarness::new(first_turn()),
        clock.clock(),
        Wiring {
            agents: Some(Arc::new(minicode_agents::ledger::Ledger::new())),
            ..Wiring::default()
        },
    )
    .await;
    let parent = engine.create("parent").await;
    engine.send(&parent, "parent-turn", "Work").await.unwrap();
    engine
        .until(&parent, "parent settled", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    let child = engine.core().command(SessionsCreate::NAME, json!({"projectId":engine.fixture.project.id,"harness":"claude","model":"claude:sonnet-5","runtimeMode":"supervised"}), CommandContext {
        creation: Some(NewCreation { creator_id: parent.clone(), creator_harness: minicode_integrations::claude::ID,
            kind: CreationKind::Attached, depth: 1, may_orchestrate: false, reports_at_creation: true }),
        ..CommandContext::system(minicode_kernel::CommandId("child".into()), AppId::MINICODE)
    }).await.unwrap().session_id;
    barrier(&engine).await;
    let previous = engine.fixture.find(&child).await.unwrap();
    let mut terminal = previous.clone();
    terminal.revision += 1;
    terminal.run_id = Some("child-run".into());
    terminal
        .session
        .blocks
        .push(Arc::new(Block::User(UserBlock {
            id: "child-work".into(),
            text: "Child outcome".into(),
            started_at: Some(START),
            duration_ms: Some(0),
            turn: Some(LatestTurn {
                run_id: "child-run".into(),
                state: TurnState::Settled,
                error: None,
                dispatched_at: Some(START),
                accepted_at: Some(START),
                ..LatestTurn::default()
            }),
            ..UserBlock::default()
        })));
    engine
        .fixture
        .save(
            &terminal,
            Some(&previous),
            super::super::changed(&["child-work"]),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
    barrier(&engine).await;
    tokio::time::pause();
    fire(&engine, &clock, START + FIFTY_MINUTES).await;
    assert_eq!(compact_count(&engine.harness), 0);
    let rows = engine.fixture.rows(&format!("SELECT json_extract(body, '$.idleCompaction.attempted') FROM sessions WHERE id='{parent}'")).await;
    assert_eq!(rows, vec![vec![Some("0".into())]]);
    engine.stop().await;
}

#[tokio::test]
async fn maintenance_does_not_project_a_new_turn_outcome() {
    let clock = ManualClock::new(START);
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut script = first_turn();
    script.extend([
        ScriptStep::Control(Ok(ControlOutcome::Compaction(Admission::Accepted))),
        completed(),
        quiescent(),
    ]);
    let engine = Engine::wired(
        Fixture::new().await,
        ScriptedHarness::new(script),
        clock.clock(),
        Wiring {
            settled: vec![Arc::new(OutcomeProjection(count.clone()))],
            ..Wiring::default()
        },
    )
    .await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "Substantive work").await.unwrap();
    engine
        .until(&id, "first outcome", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    barrier(&engine).await;
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
    tokio::time::pause();
    fire(&engine, &clock, START + FIFTY_MINUTES).await;
    compact_settled(&engine, &id).await;
    barrier(&engine).await;
    assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
    engine.stop().await;
}

struct CustodyHarness {
    inner: ScriptedHarness,
    retained: bool,
    input: Arc<std::sync::Mutex<Option<String>>>,
    signals: Arc<std::sync::Mutex<Option<tokio::sync::mpsc::Sender<HarnessSignal>>>>,
}

#[async_trait::async_trait]
impl Harness for CustodyHarness {
    fn descriptor(&self) -> &minicode_harness::api::HarnessDescriptor {
        self.inner.descriptor()
    }
    fn safe_input(&self) -> bool {
        !self.retained
    }
    fn retain_steer(&self) -> bool {
        self.retained
    }
    fn idle_compaction_owner(&self) -> minicode_harness::api::IdleCompactionOwner {
        minicode_harness::api::IdleCompactionOwner::Host
    }
    async fn open(
        &self,
        request: OpenRequest,
    ) -> Result<minicode_harness::api::OpenedSession, minicode_harness::api::HarnessError> {
        let mut opened = self.inner.open(request).await?;
        let (signals, receiver) =
            tokio::sync::mpsc::channel(minicode_harness::api::SIGNAL_CHANNEL_CAPACITY);
        signals
            .try_send(HarnessSignal::InputCapability { supported: true })
            .unwrap();
        *self.signals.lock().unwrap() = Some(signals.clone());
        tokio::spawn(async move {
            while let Some(signal) = opened.signals.recv().await {
                let exited = matches!(signal, HarnessSignal::Exited { .. });
                if signals.send(signal).await.is_err() || exited {
                    break;
                }
            }
        });
        Ok(minicode_harness::api::OpenedSession {
            session: Arc::new(CustodySession {
                inner: opened.session,
                input: self.input.clone(),
            }),
            signals: receiver,
            process: opened.process,
            continuity: opened.continuity,
        })
    }
}

struct CustodySession {
    inner: Arc<dyn minicode_harness::api::HarnessSession>,
    input: Arc<std::sync::Mutex<Option<String>>>,
}

#[async_trait::async_trait]
impl minicode_harness::api::HarnessSession for CustodySession {
    async fn submit(&self, input: minicode_harness::api::TurnInput) -> Admission {
        self.inner.submit(input).await
    }
    async fn safe_input(
        &self,
        id: String,
        input: minicode_harness::api::SteerInput,
    ) -> minicode_harness::api::InputWrite {
        *self.input.lock().unwrap() = Some(id);
        assert!(matches!(
            self.inner.steer(input).await,
            Ok(Admission::Unknown { .. })
        ));
        minicode_harness::api::InputWrite::Unknown {
            reason: "native admission unanswered".into(),
        }
    }
    async fn interrupt(&self) -> Result<(), minicode_harness::api::HarnessError> {
        self.inner.interrupt().await
    }
    async fn respond(
        &self,
        request: minicode_protocol::sessions::RequestId,
        reply: minicode_harness::api::InteractionReply,
    ) -> Result<(), minicode_harness::api::HarnessError> {
        self.inner.respond(request, reply).await
    }
    async fn control(
        &self,
        op: SessionControl,
    ) -> Result<ControlOutcome, minicode_harness::api::HarnessError> {
        self.inner.control(op).await
    }
    async fn park(&self) -> minicode_harness::api::ParkReceipt {
        self.inner.park().await
    }
    async fn close(&self) -> minicode_harness::api::ExitReceipt {
        self.inner.close().await
    }
}

#[tokio::test]
async fn removed_uncertain_input_blocks_idle_until_exact_native_resolution() {
    use minicode_protocol::sessions::{SessionsQueueRemove, SessionsSteer};
    for (resolution, retained) in [
        (None, false),
        (Some("started"), false),
        (Some("cancelled"), false),
        (None, true),
    ] {
        let clock = ManualClock::new(START);
        let fixture = Fixture::new().await;
        let compact = vec![
            ScriptStep::Control(Ok(ControlOutcome::Compaction(Admission::Accepted))),
            completed(),
            quiescent(),
        ];
        let mut fresh = first_turn();
        fresh.extend(compact.clone());
        let mut initial = vec![
            ScriptStep::Submit(Admission::Accepted),
            ScriptStep::Steer(Admission::Unknown {
                reason: "native admission unanswered".into(),
            }),
            completed(),
            quiescent(),
        ];
        initial.extend(compact.clone());
        let harness = ScriptedHarness::new(compact).then(initial);
        let harness = if retained {
            harness.then(fresh)
        } else {
            harness
        };
        let input = Arc::new(std::sync::Mutex::new(None));
        let signals = Arc::new(std::sync::Mutex::new(None));
        let (ticks, mut observed) = tokio::sync::watch::channel(());
        let launcher = Arc::new(DelayedLauncher {
            base: super::super::Launcher {
                harness: harness.clone(),
                also: Vec::new(),
                state_dir: fixture.sandbox.root().join("harness"),
            },
            harness: Arc::new(SignaledHarness {
                signals: ticks,
                inner: Arc::new(CustodyHarness {
                    inner: harness.clone(),
                    retained,
                    input: input.clone(),
                    signals: signals.clone(),
                }),
            }),
        });
        let started = start_with(&fixture, launcher, clock.clock(), Wiring::default()).await;
        let engine = Engine {
            fixture,
            harness,
            fence: started.fence,
            clients: started.clients,
            paths: started.paths,
            module: started.module,
            organization: started.organization,
            workers: started.workers,
        };
        let id = engine.create("create").await;
        engine.send(&id, "first", "Substantive work").await.unwrap();
        run::<SessionsSteer>(
            &engine,
            "queued",
            &id,
            json!({"text":"Uncertain native input"}),
        )
        .await
        .unwrap();
        engine
            .until(&id, "uncertain custody", |value| {
                value.status == SessionStatus::Idle
                    && value.session.queue_status
                        == Some(minicode_protocol::sessions::QueueStatus::Paused)
            })
            .await;
        assert_eq!(
            engine
                .fixture
                .rows(&format!(
                    "SELECT json_array_length(body, '$.queuedDeliveries'), \
                 json_extract(body, '$.queuedDeliveries[0].phase') FROM sessions WHERE id='{id}'"
                ))
                .await,
            vec![vec![Some("1".into()), Some("uncertain".into())]]
        );
        run::<SessionsQueueRemove>(&engine, "remove", &id, json!({"queueId":"queued"}))
            .await
            .unwrap();
        assert!(
            engine
                .fixture
                .find(&id)
                .await
                .unwrap()
                .session
                .queued_messages
                .is_empty()
        );
        assert_eq!(engine.fixture.rows(&format!("SELECT coalesce(json_array_length(body, '$.queuedDeliveries'), 0) FROM sessions WHERE id='{id}'")).await, vec![vec![Some("0".into())]]);
        barrier(&engine).await;
        tokio::time::pause();
        fire(&engine, &clock, START + FIFTY_MINUTES).await;
        assert_eq!(compact_count(&engine.harness), 0);
        let native_id = input.lock().unwrap().clone().unwrap();
        let sender = signals.lock().unwrap().clone().unwrap();
        if let Some(state) = resolution {
            for (key, state) in [
                ("wrong-id".to_owned(), state),
                (native_id.clone(), "queued"),
            ] {
                sender
                    .send(HarnessSignal::InputLifecycle {
                        id: key,
                        state: state.into(),
                    })
                    .await
                    .unwrap();
            }
            fire(&engine, &clock, START + FIFTY_MINUTES).await;
            assert_eq!(compact_count(&engine.harness), 0);
            let mut events = engine.events();
            sender
                .send(HarnessSignal::InputLifecycle {
                    id: native_id,
                    state: state.into(),
                })
                .await
                .unwrap();
            sender
                .send(HarnessSignal::ExecutionState {
                    running: Vec::new(),
                    agents: Vec::new(),
                    known: true,
                })
                .await
                .unwrap();
            saved_at(&mut events, &id, 1, async || true).await;
            fire(&engine, &clock, START + FIFTY_MINUTES).await;
            compact_settled(&engine, &id).await;
        } else {
            tokio::time::sleep(HARNESS_IDLE_PARK + Duration::from_millis(1)).await;
            signaled_calls(
                &engine,
                &mut observed,
                "park with unresolved input",
                |calls| calls.iter().any(|call| matches!(call, Call::Park { .. })),
            )
            .await;
            barrier(&engine).await;
            fire(&engine, &clock, START + 2 * FIFTY_MINUTES).await;
            assert_eq!(compact_count(&engine.harness), 0);
            assert_eq!(
                opens(&engine.harness.calls()).len(),
                1,
                "parking cannot authorize reopening with uncertain custody"
            );
        }
        assert_eq!(
            super::super::submits(&engine.harness.calls()).len(),
            1,
            "maintenance replayed uncertain input"
        );
        if retained {
            engine
                .send(&id, "fresh", "New work after process disposal")
                .await
                .unwrap();
            let mut events = engine.events();
            saved_at(&mut events, &id, 1, async || {
                engine
                    .fixture
                    .find(&id)
                    .await
                    .is_some_and(|value| value.status == SessionStatus::Idle)
            })
            .await;
            barrier(&engine).await;
            fire(&engine, &clock, START + 3 * FIFTY_MINUTES).await;
            compact_settled(&engine, &id).await;
            let calls = engine.harness.calls();
            assert_eq!(super::super::submits(&calls).len(), 2);
            let requests = opens(&calls);
            assert!(matches!(requests.len(), 2 | 3), "{requests:#?}");
            assert!(!requests[1].resume_required);
            for (index, request) in requests.iter().enumerate().skip(1) {
                assert_eq!(
                    request.resume.as_ref().map(|resume| resume.0.as_str()),
                    Some("scripted-0")
                );
                assert!(!request.resume_empty);
                if index > 1 {
                    assert!(request.resume_required);
                }
            }
            assert_eq!(compact_count(&engine.harness), 1);
        }
        engine.stop().await;
        tokio::time::resume();
    }
}
