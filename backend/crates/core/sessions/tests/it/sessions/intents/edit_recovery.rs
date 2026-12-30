use super::*;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Held {
    Ensure,
    Prepare,
    Rewind,
    Rewound,
    UndoWindow,
}

const ORIGINAL: [&str; 2] = ["Original", "Original answer"];
const CONTINUE_TEXT: &str = "Continue from where you left off.";

#[derive(Default)]
struct EnsureGate {
    calls: std::sync::atomic::AtomicUsize,
    release: minicode_testkit::Gate,
}

#[async_trait::async_trait]
impl minicode_sessions::ports::CheckpointHooks for EnsureGate {
    async fn ensure(&self, _: &str, _: &std::path::Path) -> Result<Option<String>, BackendError> {
        if self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) > 0 {
            self.release.released().await;
        }
        Ok(None)
    }
    async fn gate_before(
        &self,
        _: &str,
        _: &std::path::Path,
        _: minicode_harness::api::GateCall,
    ) -> Result<(), BackendError> {
        Ok(())
    }
    async fn gate_granted(
        &self,
        _: &str,
        _: &std::path::Path,
        _: &str,
    ) -> Result<(), BackendError> {
        Ok(())
    }
    async fn gate_after(
        &self,
        _: &str,
        _: &std::path::Path,
        _: &str,
        _: Vec<minicode_harness::api::EditReceipt>,
    ) -> Result<(), BackendError> {
        Ok(())
    }
    async fn gate_closed(
        &self,
        _: &str,
        _: &std::path::Path,
        _: &str,
        _: minicode_harness::api::CallEnd,
    ) -> Result<(), BackendError> {
        Ok(())
    }
    async fn gate_receipts(
        &self,
        _: &str,
        _: &std::path::Path,
        _: Vec<minicode_harness::api::EditReceipt>,
    ) -> Result<(), BackendError> {
        Ok(())
    }
    async fn settle(
        &self,
        _: &str,
        _: &std::path::Path,
        _: Vec<String>,
    ) -> Result<Option<String>, BackendError> {
        Ok(None)
    }
    async fn status(
        &self,
        session_id: &str,
        _: &str,
    ) -> Result<minicode_protocol::checkpoints::CheckpointStatus, BackendError> {
        Err(BackendError::new(
            ErrorCode::NotFound,
            format!("no checkpoint for {session_id}"),
        ))
    }
    fn changes(
        &self,
    ) -> tokio::sync::broadcast::Receiver<minicode_sessions::ports::CheckpointChanged> {
        tokio::sync::broadcast::channel(1).1
    }
    async fn ids(&self) -> Result<Vec<String>, BackendError> {
        Ok(Vec::new())
    }
    async fn forget(&self, _: &str) -> Result<(), BackendError> {
        Ok(())
    }
}

struct PrepareGate {
    release: minicode_testkit::Gate,
}

#[async_trait::async_trait]
impl minicode_sessions::ports::PromptPreparer for PrepareGate {
    async fn prepare(
        &self,
        _: &minicode_kernel::SessionId,
        text: &str,
        _: &minicode_sessions::ports::PromptContext,
    ) -> Result<String, BackendError> {
        if text == "Replacement" {
            self.release.released().await;
        }
        Ok(text.to_owned())
    }
}

fn rewind_held(calls: &[Call]) -> bool {
    calls.iter().any(|call| {
        matches!(
            call,
            Call::Control {
                op: SessionControl::Rewind { .. },
                ..
            }
        )
    })
}

async fn edit_held(held: Held) -> (Engine, String, minicode_testkit::Gate) {
    let mut script = vec![
        submit(),
        emit(HarnessEvent::MessageDelta {
            text: "Original answer".into(),
        }),
        completed(),
    ];
    if held == Held::Rewind || held == Held::Rewound {
        script.push(ScriptStep::Control(Ok(ControlOutcome::Rewound {
            resume: None,
        })));
    }
    let harness = ScriptedHarness::new(script);
    let release = minicode_testkit::Gate::default();
    let mut wiring = super::super::Wiring::default();
    match held {
        Held::Ensure => {
            wiring.checkpoints = Some(Arc::new(EnsureGate {
                calls: Default::default(),
                release: release.clone(),
            }));
        }
        Held::Prepare => {
            wiring.preparer = Some(Arc::new(PrepareGate {
                release: release.clone(),
            }));
        }
        _ => {}
    }
    let controls = (held == Held::Rewind || held == Held::Rewound).then(|| harness.gate_controls());
    let engine = Engine::wired(Fixture::new().await, harness, Clock::system(), wiring).await;
    let id = engine.create("create").await;
    engine.send(&id, "initial", "Original").await.unwrap();
    engine
        .until(&id, "the original turn settles", |value| {
            idle(value) && texts(value).len() == 2
        })
        .await;
    let params = if held == Held::UndoWindow {
        json!({"text":"Replacement","undoMs":10_000})
    } else {
        json!({"text":"Replacement"})
    };
    run::<SessionsEditLastTurn>(&engine, "edit", &id, params)
        .await
        .unwrap();
    match controls {
        Some(gate) => {
            engine.calls_until("the rewind is held", rewind_held).await;
            (engine, id, gate)
        }
        None => (engine, id, release),
    }
}

async fn stop_while_held(engine: Engine, release: minicode_testkit::Gate) -> Fixture {
    let harness = engine.harness.clone();
    let stopping = tokio::spawn(engine.stop());
    let deadline = tokio::time::Instant::now() + crate::support::test_module::WAIT;
    while !harness
        .calls()
        .iter()
        .any(|call| matches!(call, Call::Park { .. } | Call::Close { .. }))
    {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the stop never began"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    release.release();
    stopping.await.unwrap()
}

async fn crash_while_held(engine: Engine, id: &str, release: minicode_testkit::Gate) -> Fixture {
    let snapshot = engine.fixture.find(id).await.unwrap();
    let fixture = stop_while_held(engine, release).await;
    let stopped = fixture.find(id).await.unwrap();
    let mut crashed = snapshot;
    crashed.revision = stopped.revision + 1;
    let changed = minicode_transcript::apply::ChangedBlocks {
        ids: crashed
            .session
            .blocks
            .iter()
            .map(|block| block.id().to_owned())
            .collect(),
        fields: true,
    };
    fixture
        .save(
            &crashed,
            Some(&stopped),
            changed,
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
    fixture
}

async fn stored_edit(fixture: &Fixture, id: &str) -> Option<String> {
    let rows = fixture
        .rows(&format!(
            "SELECT json_extract(body, '$.pendingEdit.stage') FROM sessions WHERE id = '{id}'"
        ))
        .await;
    rows[0][0].clone()
}

async fn rebooted(fixture: Fixture) -> Engine {
    let engine = Engine::boot(
        fixture,
        ScriptedHarness::new(vec![submit(), completed()]),
        Clock::system(),
    )
    .await;
    let _ = engine
        .command(
            SessionsSend::NAME,
            "barrier",
            json!({"sessionId":"absent","text":"-"}),
        )
        .await;
    engine
}

async fn the_edit_waits_for_a_resume(fixture: Fixture, id: &str) {
    let engine = rebooted(fixture).await;
    let value = engine.fixture.find(id).await.unwrap();
    let shown = texts(&value);
    assert_eq!(shown[..2], ORIGINAL, "{shown:?}");
    assert_eq!(shown.len(), 3, "{shown:?}");
    let notice = value.session.blocks[2].clone();
    assert!(
        matches!(&*notice, Block::System(system) if system.notice == Some(NoticeKind::Error)),
        "{notice:?}"
    );
    assert_eq!(value.status, SessionStatus::Idle);
    assert_eq!(
        value
            .session
            .queued_messages
            .iter()
            .map(|message| message.text.as_str())
            .collect::<Vec<_>>(),
        ["Replacement"]
    );
    assert_eq!(value.session.queue_status, Some(QueueStatus::Paused));
    assert_eq!(value.session.queue_pause, Some(QueuePause::Edit));
    assert!(value.session.sending.is_empty());
    assert_eq!(stored_edit(&engine.fixture, id).await, None);
    assert!(submits(&engine.harness.calls()).is_empty());

    run::<SessionsQueueResume>(&engine, "resume", id, json!({}))
        .await
        .unwrap();
    let calls = engine
        .calls_until("the edit goes", |calls| !submits(calls).is_empty())
        .await;
    assert_eq!(
        submits(&calls)
            .iter()
            .map(|input| input.text.as_str())
            .collect::<Vec<_>>(),
        ["Replacement"]
    );
    let resumed = engine
        .until(id, "the edit's turn settles", |value| {
            idle(value) && texts(value).contains(&"Replacement".to_owned())
        })
        .await;
    assert!(resumed.session.queued_messages.is_empty());
    assert_eq!(resumed.session.queue_pause, None);
    let calls = engine.harness.calls();
    assert!(
        !submits(&calls)
            .iter()
            .any(|input| input.text == CONTINUE_TEXT)
    );
    engine.stop().await;
}

#[tokio::test]
async fn an_edit_lost_at_ensure_comes_back_paused_after_a_crash() {
    let (engine, id, release) = edit_held(Held::Ensure).await;
    let fixture = crash_while_held(engine, &id, release).await;
    the_edit_waits_for_a_resume(fixture, &id).await;
}

#[tokio::test]
async fn an_edit_lost_at_prepare_comes_back_paused_after_a_crash() {
    let (engine, id, release) = edit_held(Held::Prepare).await;
    let fixture = crash_while_held(engine, &id, release).await;
    the_edit_waits_for_a_resume(fixture, &id).await;
}

#[tokio::test]
async fn an_edit_lost_at_rewind_comes_back_paused_after_a_crash() {
    let (engine, id, release) = edit_held(Held::Rewind).await;
    assert_eq!(
        stored_edit(&engine.fixture, &id).await.as_deref(),
        Some("admitted")
    );
    let fixture = crash_while_held(engine, &id, release).await;
    the_edit_waits_for_a_resume(fixture, &id).await;
}

#[tokio::test]
async fn an_edit_lost_after_its_rewind_comes_back_paused_after_a_crash() {
    let (engine, id, release) = edit_held(Held::Rewound).await;
    let fixture = crash_while_held(engine, &id, release).await;
    fixture
        .sql(&format!(
            "UPDATE sessions SET body = json_set(body, '$.pendingEdit.stage', 'rewound') \
             WHERE id = '{id}'"
        ))
        .await;
    the_edit_waits_for_a_resume(fixture, &id).await;
}

#[tokio::test]
async fn an_edit_in_its_undo_window_comes_back_paused_after_a_crash() {
    let (engine, id, release) = edit_held(Held::UndoWindow).await;
    let fixture = crash_while_held(engine, &id, release).await;
    the_edit_waits_for_a_resume(fixture, &id).await;
}

#[tokio::test]
async fn a_graceful_stop_at_each_stage_gives_the_same_result() {
    for held in [Held::Ensure, Held::Prepare, Held::Rewind, Held::UndoWindow] {
        let (engine, id, release) = edit_held(held).await;
        let fixture = stop_while_held(engine, release).await;
        the_edit_waits_for_a_resume(fixture, &id).await;
    }
}

async fn edit_submitting() -> (Engine, String, minicode_testkit::Gate) {
    let harness = ScriptedHarness::new(vec![
        submit(),
        emit(HarnessEvent::MessageDelta {
            text: "Original answer".into(),
        }),
        completed(),
        ScriptStep::Control(Ok(ControlOutcome::Rewound { resume: None })),
        ScriptStep::Submit(Admission::Unknown {
            reason: "no answer".into(),
        }),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "initial", "Original").await.unwrap();
    engine
        .until(&id, "the original turn settles", |value| {
            idle(value) && texts(value).len() == 2
        })
        .await;
    let gate = engine.harness.gate_submits();
    run::<SessionsEditLastTurn>(&engine, "edit", &id, json!({"text":"Replacement"}))
        .await
        .unwrap();
    engine
        .calls_until("the edit reaches the harness", |calls| {
            submits(calls).len() == 2
        })
        .await;
    (engine, id, gate)
}

async fn the_edit_stays_marked_uncertain(fixture: Fixture, id: &str) {
    let engine = rebooted(fixture).await;
    let value = engine.fixture.find(id).await.unwrap();
    assert_eq!(texts(&value)[0], "Replacement");
    let last = value.session.blocks.last().unwrap();
    assert!(
        matches!(&**last, Block::System(system)
            if system.notice == Some(NoticeKind::Error) && system.text.contains("uncertain")),
        "{last:?}"
    );
    assert!(value.session.queued_messages.is_empty());
    assert_eq!(value.status, SessionStatus::Interrupted);
    assert_eq!(stored_edit(&engine.fixture, id).await, None);
    assert!(submits(&engine.harness.calls()).is_empty());
    engine.stop().await;
}

#[tokio::test]
async fn an_edit_at_submit_is_marked_uncertain_after_a_crash() {
    let (engine, id, gate) = edit_submitting().await;
    assert_eq!(
        stored_edit(&engine.fixture, &id).await.as_deref(),
        Some("submitting")
    );
    let fixture = crash_while_held(engine, &id, gate).await;
    the_edit_stays_marked_uncertain(fixture, &id).await;
}

#[tokio::test]
async fn an_edit_at_submit_is_marked_uncertain_after_a_stop() {
    let (engine, id, gate) = edit_submitting().await;
    let fixture = stop_while_held(engine, gate).await;
    the_edit_stays_marked_uncertain(fixture, &id).await;
}

#[tokio::test]
async fn an_edit_the_harness_accepted_auto_continues_as_today() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        completed(),
        ScriptStep::Control(Ok(ControlOutcome::Rewound { resume: None })),
        submit(),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "initial", "Original").await.unwrap();
    engine.until(&id, "the first turn settles", idle).await;
    run::<SessionsEditLastTurn>(&engine, "edit", &id, json!({"text":"Replacement"}))
        .await
        .unwrap();
    engine
        .until(&id, "the harness accepts the edit", |value| {
            matches!(&*value.session.blocks[0], Block::User(user)
                if user.text == "Replacement"
                    && user.turn.as_ref().is_some_and(|turn| turn.accepted_at.is_some()))
        })
        .await;
    assert_eq!(stored_edit(&engine.fixture, &id).await, None);
    let fixture = engine.stop().await;
    let engine = rebooted(fixture).await;
    let calls = engine
        .calls_until("the continue", |calls| !submits(calls).is_empty())
        .await;
    assert_eq!(submits(&calls)[0].text, CONTINUE_TEXT);
    engine.stop().await;
}

async fn a_restart_changes_nothing(engine: Engine, id: &str) {
    let before = engine.fixture.find(id).await.unwrap();
    assert_eq!(stored_edit(&engine.fixture, id).await, None);
    let fixture = engine.stop().await;
    let engine = rebooted(fixture).await;
    let after = engine.fixture.find(id).await.unwrap();
    assert_eq!(texts(&after), texts(&before));
    assert_eq!(
        after.session.queued_messages,
        before.session.queued_messages
    );
    assert_eq!(after.session.queue_status, before.session.queue_status);
    assert!(submits(&engine.harness.calls()).is_empty());
    engine.stop().await;
}

#[tokio::test]
async fn a_refused_rewind_followed_by_turns_survives_a_restart() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        completed(),
        ScriptStep::Control(Err(HarnessError::Protocol {
            message: "Rewind refused".into(),
        })),
        submit(),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "initial", "Original").await.unwrap();
    engine.until(&id, "the first turn settles", idle).await;
    run::<SessionsEditLastTurn>(&engine, "edit", &id, json!({"text":"Replacement"}))
        .await
        .unwrap();
    engine
        .until(&id, "the refusal settles", |value| {
            idle(value) && texts(value)[0] == "Original"
        })
        .await;
    assert_eq!(stored_edit(&engine.fixture, &id).await, None);
    engine.send(&id, "later", "Later").await.unwrap();
    engine
        .until(&id, "the later turn settles", |value| {
            idle(value) && texts(value).contains(&"Later".to_owned())
        })
        .await;
    a_restart_changes_nothing(engine, &id).await;
}

#[tokio::test]
async fn a_settle_before_the_submit_answer_followed_by_turns_survives_a_restart() {
    let harness = ScriptedHarness::new(vec![
        submit(),
        completed(),
        ScriptStep::Control(Ok(ControlOutcome::Rewound { resume: None })),
        submit(),
        completed(),
        submit(),
        completed(),
    ]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "initial", "Original").await.unwrap();
    engine.until(&id, "the first turn settles", idle).await;
    let gate = engine.harness.gate_submits();
    run::<SessionsEditLastTurn>(&engine, "edit", &id, json!({"text":"Replacement"}))
        .await
        .unwrap();
    engine
        .until(&id, "the edit settles before its answer", |value| {
            idle(value) && texts(value)[0] == "Replacement"
        })
        .await;
    assert_eq!(stored_edit(&engine.fixture, &id).await, None);
    gate.release();
    engine.send(&id, "later", "Later").await.unwrap();
    engine
        .until(&id, "the later turn settles", |value| {
            idle(value) && texts(value).contains(&"Later".to_owned())
        })
        .await;
    a_restart_changes_nothing(engine, &id).await;
}

#[tokio::test]
async fn a_failed_open_followed_by_turns_survives_a_restart() {
    let engine = Engine::start(ScriptedHarness::new(vec![submit(), completed()])).await;
    let id = engine.create("create").await;
    engine.send(&id, "initial", "Original").await.unwrap();
    engine.until(&id, "the first turn settles", idle).await;
    let fixture = engine.stop().await;
    let refusing = ScriptedHarness::new(Vec::new()).with_open_error(HarnessError::Spawn {
        message: "no process".into(),
    });
    let engine = Engine::boot(fixture, refusing, Clock::system()).await;
    run::<SessionsEditLastTurn>(&engine, "edit", &id, json!({"text":"Replacement"}))
        .await
        .unwrap();
    engine
        .until(&id, "the failed open settles", |value| {
            idle(value) && texts(value)[0] == "Replacement"
        })
        .await;
    assert_eq!(stored_edit(&engine.fixture, &id).await, None);
    let fixture = engine.stop().await;
    let engine = Engine::boot(
        fixture,
        ScriptedHarness::new(vec![submit(), completed()]),
        Clock::system(),
    )
    .await;
    engine.send(&id, "later", "Later").await.unwrap();
    engine
        .until(&id, "the later turn settles", |value| {
            idle(value) && texts(value).contains(&"Later".to_owned())
        })
        .await;
    a_restart_changes_nothing(engine, &id).await;
}

#[tokio::test]
async fn a_leftover_edit_of_another_run_is_ignored() {
    let harness = ScriptedHarness::new(vec![submit(), completed()]);
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    engine.send(&id, "initial", "Original").await.unwrap();
    engine.until(&id, "the first turn settles", idle).await;
    let fixture = engine.stop().await;
    fixture
        .sql(&format!(
            "UPDATE sessions SET body = json_set(body, '$.pendingEdit', json('{{\"runId\":\"older\",\
             \"tail\":[],\"message\":{{\"id\":\"m\",\"text\":\"Stale\"}},\"stage\":\"admitted\"}}')) \
             WHERE id = '{id}'"
        ))
        .await;
    let engine = rebooted(fixture).await;
    let value = engine.fixture.find(&id).await.unwrap();
    assert_eq!(texts(&value), ["Original"]);
    assert!(value.session.queued_messages.is_empty());
    assert_eq!(value.status, SessionStatus::Idle);
    assert!(submits(&engine.harness.calls()).is_empty());
    engine.stop().await;
}
