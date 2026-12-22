use std::sync::Weak;

use super::*;
use crate::effects;
use crate::topics::SessionsListHandler;
use minicode_protocol::accounts::LimitWindowKind;
use minicode_protocol::sessions::{LatestTurn, TurnQuotaReason, Wake, WakeReason};
use minicode_runtime::{TopicHandler, TopicStream};
use minicode_testkit::Call;

const ID: &str = "warm";
const HISTORY_BYTES: usize = 64 * 1024;

struct Warm {
    rig: HarnessRig,
    harness: ScriptedHarness,
}

impl Warm {
    async fn start(script: Vec<ScriptStep>) -> Warm {
        let harness = ScriptedHarness::new(script);
        let harness_id = harness.descriptor().id;
        let model = harness.descriptor().models.default_id.to_owned();
        let clock = ManualClock::new(10_000);
        let rig = HarnessRig::start(Arc::new(harness.clone()), clock.clock()).await;
        rig.settings
            .set(SettingChange::SessionsIdleCompaction(false))
            .await
            .unwrap();
        let cwd = rig.cwd.to_string_lossy().into_owned();
        rig.seed_session(heavy_session(ID, &cwd, harness_id, &model, HISTORY_BYTES))
            .await;
        rig.send(ID, "first").await;
        rig.wait_idle(ID).await;
        Warm { rig, harness }
    }

    async fn quiet(&self) -> RetentionSnapshot {
        quiet(&self.rig).await
    }

    async fn dropped(&self) -> RetentionSnapshot {
        until_histories_dropped(&self.rig).await
    }

    async fn stored(&self) -> HostSession {
        SessionStore::read(&self.rig.store, |conn| SessionStore::find(conn, ID))
            .await
            .unwrap()
            .unwrap()
    }

    async fn set_first_body(&self, body: String) {
        self.rig
            .store
            .write(move |tx| {
                tx.execute(
                    "UPDATE session_blocks SET body = ?1 WHERE session_id = ?2 AND ord = 0",
                    [body.as_str(), ID],
                )?;
                Ok(())
            })
            .await
            .unwrap();
    }

    fn opened(&self) -> usize {
        self.harness
            .calls()
            .iter()
            .filter(|call| matches!(call, Call::Open(_)))
            .count()
    }

    fn submitted(&self) -> Vec<usize> {
        self.harness
            .calls()
            .iter()
            .filter_map(|call| match call {
                Call::Submit { session, .. } => Some(*session),
                _ => None,
            })
            .collect()
    }
}

fn tool(call_id: &str) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::ToolStarted {
        call_id: call_id.to_owned(),
        title: "Run".to_owned(),
        kind: None,
        status: Some("in_progress".to_owned()),
        background: true,
        preview: None,
        paths: Vec::new(),
        agent_model: None,
    }))
}

fn tool_finished(call_id: &str, detail: &str) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::ToolUpdated {
        call_id: call_id.to_owned(),
        title: None,
        kind: None,
        status: Some("completed".to_owned()),
        detail: Some(detail.to_owned()),
        preview: None,
        paths: Vec::new(),
        agent_model: None,
    }))
}

fn turn_then_late_update(gate: &Gate) -> Vec<ScriptStep> {
    let mut script = completed_turn("done");
    script.insert(2, tool("late"));
    script.push(ScriptStep::Wait(gate.clone()));
    script.push(tool_finished("late", "late output"));
    script
}

fn shows(value: &HostSession, text: &str) -> bool {
    serde_json::to_string(&value.session.blocks)
        .unwrap()
        .contains(text)
}

#[tokio::test]
async fn a_quiet_warm_session_drops_its_history_and_continues_its_conversation() {
    let mut script = completed_turn("first answer");
    script.extend(completed_turn("second answer"));
    let warm = Warm::start(script).await;
    let before = warm.stored().await;

    let quiet = warm.dropped().await;
    assert_eq!(quiet.session_block_bytes, 0, "{quiet:?}");
    assert_eq!((quiet.sessions, quiet.runtime_processes), (1, 1));
    assert_eq!(warm.stored().await, before);

    warm.rig.send(ID, "second").await;
    warm.rig
        .wait_saved(ID, |value| {
            value.status == SessionStatus::Idle && shows(value, "second answer")
        })
        .await;
    let after = warm.stored().await;
    let kept = before.session.blocks.len();
    assert_eq!(after.session.blocks[..kept], before.session.blocks[..]);
    assert_eq!(after.session.blocks.len(), kept + 2);
    assert_eq!(warm.opened(), 1, "the warm process serves both turns");
    assert_eq!(warm.submitted(), [0, 0]);
    warm.rig.core.shutdown().await;
}

#[tokio::test]
async fn a_late_tool_update_reaches_a_dropped_history() {
    let gate = Gate::default();
    let warm = Warm::start(turn_then_late_update(&gate)).await;
    let before = warm.stored().await;
    assert_eq!(warm.dropped().await.session_block_bytes, 0);

    gate.release();
    warm.rig
        .wait_saved(ID, |value| shows(value, "late output"))
        .await;
    let after = warm.stored().await;
    assert_eq!(after.session.blocks.len(), before.session.blocks.len());
    assert_eq!(after.session.blocks[0], before.session.blocks[0]);
    warm.rig.core.shutdown().await;
}

#[tokio::test]
async fn an_update_waits_for_a_history_that_cannot_be_read() {
    let gate = Gate::default();
    let warm = Warm::start(turn_then_late_update(&gate)).await;
    let before = warm.stored().await;
    assert_eq!(warm.dropped().await.session_block_bytes, 0);
    let first = serde_json::to_string(&*before.session.blocks[0]).unwrap();
    warm.set_first_body("{".to_owned()).await;

    gate.release();
    warm.rig.retry_seen().await;
    assert_eq!(warm.rig.retention().await.unread_messages, 1);
    warm.set_first_body(first).await;

    warm.rig
        .wait_saved(ID, |value| shows(value, "late output"))
        .await;
    let after = warm.stored().await;
    assert_eq!(after.session.blocks.len(), before.session.blocks.len());
    assert_eq!(after.session.blocks[0], before.session.blocks[0]);
    assert_eq!(warm.rig.retention().await.unread_messages, 0);
    warm.rig.core.shutdown().await;
}

#[tokio::test]
async fn a_viewed_session_keeps_its_history_until_the_last_view_closes() {
    let warm = Warm::start(completed_turn("done")).await;
    let watch = warm.rig.core.events.recent.watch(ID);
    assert!(warm.quiet().await.session_block_bytes > HISTORY_BYTES);
    drop(watch);
    assert_eq!(warm.dropped().await.session_block_bytes, 0);
    warm.rig.core.shutdown().await;
}

#[tokio::test]
async fn a_running_turn_keeps_its_history() {
    let gate = Gate::default();
    let mut script = completed_turn("first answer");
    let mut second = completed_turn("second answer");
    second.insert(1, ScriptStep::Wait(gate.clone()));
    script.extend(second);
    let warm = Warm::start(script).await;
    warm.rig.send(ID, "second").await;
    assert!(warm.quiet().await.session_block_bytes > HISTORY_BYTES);
    gate.release();
    warm.rig.wait_idle(ID).await;
    warm.rig.core.shutdown().await;
}

fn event(event: HarnessEvent) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(event))
}

fn submit() -> ScriptStep {
    ScriptStep::Submit(Admission::Accepted)
}

fn completed() -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::TurnSettled {
        outcome: TurnOutcome::Completed,
    })
}

fn last_turn(value: &HostSession) -> &LatestTurn {
    value
        .session
        .blocks
        .iter()
        .rev()
        .find_map(|block| match &**block {
            Block::User(user) => user.turn.as_ref(),
            _ => None,
        })
        .unwrap()
}

impl Warm {
    async fn stored_reply(&self) -> (String, Option<String>) {
        self.rig
            .store
            .read(|conn| {
                Ok(conn.query_row(
                    "SELECT body, search_text FROM session_blocks WHERE session_id = ?1 \
                     AND json_extract(body, '$.role') = 'assistant' ORDER BY ord DESC LIMIT 1",
                    [ID],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?)
            })
            .await
            .unwrap()
    }

    async fn list(&self) -> (serde_json::Value, Box<dyn TopicStream>) {
        let handler = SessionsListHandler {
            store: self.rig.store.clone(),
            events: self.rig.core.events.clone(),
            agents: None,
        };
        let (first, stream) = handler
            .open(
                minicode_runtime::CallContext {
                    client: crate::core::fixtures::client("list"),
                    connection: 1,
                    env: None,
                    grant: None,
                    command_id: None,
                    cancel: CancellationToken::new(),
                },
                serde_json::json!({ "projectId": "p1" }),
                None,
            )
            .await
            .unwrap();
        (first.data.to_value(), stream)
    }
}

#[tokio::test]
async fn a_limit_on_a_dropped_history_keeps_the_login_every_block_and_the_exact_reply() {
    let (streamed, limited) = (Gate::default(), Gate::default());
    let text = format!("{}end \n  ", "word ".repeat(2_000));
    let mut script = completed_turn("first answer");
    script.extend([
        submit(),
        event(HarnessEvent::MessageDelta { text: text.clone() }),
        ScriptStep::Wait(streamed.clone()),
        event(HarnessEvent::UsageLimited {
            resets_at: Some(90_000),
            window: Some(LimitWindowKind::Weekly),
        }),
        ScriptStep::Wait(limited.clone()),
        completed(),
    ]);
    let warm = Warm::start(script).await;
    let before = warm.stored().await;
    assert_eq!(warm.dropped().await.session_block_bytes, 0);

    warm.rig.send(ID, "second").await;
    warm.rig
        .wait_saved(ID, |value| shows(value, "word end"))
        .await;
    streamed.release();
    warm.rig
        .wait_saved(ID, |value| value.session.usage_limit.is_some())
        .await;
    let (body, search) = warm.stored_reply().await;
    assert!(body.contains("\"streaming\":true"));
    assert_eq!(body.len(), body.trim_end().len().next_power_of_two());
    assert_eq!(search.as_deref(), Some(""));

    limited.release();
    warm.rig.wait_idle(ID).await;
    let after = warm.stored().await;
    let kept = before.session.blocks.len();
    assert_eq!(after.session.blocks[..kept], before.session.blocks[..]);
    let quota = last_turn(&after).quota.clone().unwrap();
    assert_eq!(quota.reason, TurnQuotaReason::UsageLimit);
    assert_eq!(quota.account_id.as_deref(), Some(ACCOUNT));
    assert_eq!(quota.window, Some(LimitWindowKind::Weekly));
    assert_eq!(warm.opened(), 1, "the login is the first turn's process");

    let reply = after
        .session
        .blocks
        .iter()
        .rev()
        .find(|block| matches!(&***block, Block::Assistant(_)))
        .unwrap();
    let Block::Assistant(assistant) = &**reply else {
        unreachable!()
    };
    assert_eq!(
        (assistant.text.as_str(), assistant.streaming),
        (text.as_str(), false)
    );
    assert_eq!(
        warm.stored_reply().await,
        (
            serde_json::to_string(&**reply).unwrap(),
            Some(text.trim().to_owned())
        )
    );
    warm.rig.core.shutdown().await;
}

#[tokio::test]
async fn nothing_holds_a_block_of_a_dropped_history_and_its_list_row_stays() {
    let mut script = completed_turn("first answer");
    script.extend(completed_turn("second answer"));
    let warm = Warm::start(script).await;
    let (_, _open_list) = warm.list().await;
    let watch = warm.rig.core.events.recent.watch(ID);
    warm.rig.send(ID, "second").await;
    warm.rig
        .wait_saved(ID, |value| {
            value.status == SessionStatus::Idle && shows(value, "second answer")
        })
        .await;
    warm.rig.retention().await;
    let mut blocks: Vec<Weak<Block>> = Vec::new();
    warm.rig
        .core
        .events
        .recent
        .audit_blocks(|held| blocks.extend(held.iter().map(Arc::downgrade)));
    let held = || {
        blocks
            .iter()
            .filter(|block| block.strong_count() > 0)
            .count()
    };
    assert_eq!(blocks.len(), warm.stored().await.session.blocks.len());
    assert_eq!(held(), blocks.len());
    drop(watch);
    assert!(held() > 0, "the core still holds the history");
    let (listed, _) = warm.list().await;

    assert_eq!(warm.dropped().await.session_block_bytes, 0);
    assert_eq!(held(), 0);
    assert_eq!(warm.list().await.0, listed);
    warm.rig.core.shutdown().await;
}

#[tokio::test]
async fn a_save_without_its_history_is_refused() {
    let warm = Warm::start(completed_turn("done")).await;
    let before = warm.stored().await;
    let mut state = SessionState::saved(before.clone());
    state.value.session.title = "Renamed".to_owned();
    state.value.session.blocks = Vec::new();
    state.saved.session.blocks = Vec::new();
    state.history_shed = true;
    let refused = effects::persist(
        &warm.rig.store,
        &mut state,
        &ChangedBlocks::default(),
        &SaveEvent::Changed,
        20_000,
        &None,
    )
    .await
    .unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("before its history was read back"),
        "{refused}"
    );
    assert_eq!(warm.stored().await, before);
    warm.rig.core.shutdown().await;
}

#[tokio::test]
async fn agents_that_keep_finishing_leave_one_wake_grace_until_the_wake_turn() {
    const FINISHES: usize = 300;
    let agents = |names: &[&str]| {
        ScriptStep::Emit(HarnessSignal::ExecutionState {
            running: Vec::new(),
            agents: names.iter().map(|name| (*name).to_owned()).collect(),
            known: true,
        })
    };
    let (flood, wake, settle) = (Gate::default(), Gate::default(), Gate::default());
    let mut script = completed_turn("done");
    script.push(ScriptStep::Wait(flood.clone()));
    for _ in 0..FINISHES {
        script.extend([agents(&["worker"]), agents(&[])]);
    }
    script.extend([
        event(HarnessEvent::BackgroundUpdated {
            tasks: vec!["flooded".to_owned()],
            agents: 0,
        }),
        ScriptStep::Wait(wake.clone()),
        ScriptStep::Emit(HarnessSignal::TurnStarted {
            wake: Wake {
                reason: WakeReason::Background,
                summary: None,
            },
        }),
        event(HarnessEvent::MessageDelta {
            text: "woken answer".to_owned(),
        }),
        ScriptStep::Wait(settle.clone()),
        completed(),
    ]);
    let warm = Warm::start(script).await;
    let tasks = || {
        tokio::runtime::Handle::current()
            .metrics()
            .num_alive_tasks()
    };
    let before = tasks();

    flood.release();
    warm.rig.wait_background(ID, "flooded").await;
    let graced = warm.rig.retention().await;
    let after = tasks();
    assert_eq!((graced.wake_timers, graced.awaiting_wake), (1, 1));
    assert!(
        after < before + 8,
        "{FINISHES} finished agents left {after} live tasks, {before} before them"
    );

    wake.release();
    warm.rig
        .wait_saved(ID, |value| shows(value, "woken answer"))
        .await;
    let woken = warm.rig.retention().await;
    assert_eq!((woken.wake_timers, woken.awaiting_wake), (0, 0));
    settle.release();
    warm.rig.wait_idle(ID).await;
    warm.rig.core.shutdown().await;
}

#[tokio::test]
async fn mark_seen_on_evicted_session_updates_seen_at_without_inserting_blockless_state() {
    let clock = ManualClock::new(10_000);
    let harness = Arc::new(ScriptedHarness::new(Vec::new()));
    let harness_id = harness.descriptor().id;
    let model = harness.descriptor().models.default_id.to_owned();
    let rig = HarnessRig::start(harness, clock.clock()).await;
    let cwd = rig.cwd.to_string_lossy().into_owned();

    let seeded = heavy_session("evicted", &cwd, harness_id, &model, 4 * 1024);
    let expected_blocks = seeded.session.blocks.clone();
    rig.seed_session(seeded).await;
    let mut events = rig.core.events.subscribe();

    assert!(
        !rig.inspect(|core| core.state.sessions.contains_key("evicted"))
            .await
    );

    let summary = rig
        .core
        .mark_seen(AppId::MINICODE, "evicted", "p1")
        .await
        .unwrap();
    assert_eq!(summary.seen_at, Some(10_000));
    assert_eq!(summary.revision, 2);

    assert!(
        !rig.inspect(|core| core.state.sessions.contains_key("evicted"))
            .await,
        "mark_seen must not insert a blockless SessionState for an evicted session"
    );

    let first_event = events.recv().await.unwrap();
    let second_event = events.recv().await.unwrap();
    assert!(matches!(
        first_event,
        crate::api::SessionEvent::Changed {
            ref session_id,
            app: AppId::MINICODE,
            revision: 2,
        } if session_id.0 == "evicted"
    ));
    assert!(matches!(
        second_event,
        crate::api::SessionEvent::ListChanged {
            ref project_id,
            session: Some(ref session_id),
        } if project_id == "p1" && session_id.0 == "evicted"
    ));

    let renamed = rig
        .core
        .update_session(
            AppId::MINICODE,
            &SessionId("evicted".to_owned()),
            crate::metadata::SessionPatch {
                title: Some("Renamed".to_owned()),
                ..crate::metadata::SessionPatch::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(renamed.title, "Renamed");
    assert_eq!(renamed.seen_at, Some(10_000));

    let stored = SessionStore::read(&rig.store, |conn| SessionStore::find(conn, "evicted"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.seen_at, Some(10_000));
    assert_eq!(stored.session.title, "Renamed");
    assert_eq!(stored.session.blocks, expected_blocks);
    rig.core.shutdown().await;
}
