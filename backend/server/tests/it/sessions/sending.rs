use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use minicode_agents::ledger::Ledger;
use minicode_harness::api::Admission;
use minicode_kernel::error::ErrorCode;
use minicode_kernel::{CommandId, ManualClock, SessionId};
use minicode_protocol::AppId;
use minicode_protocol::Method;
use minicode_protocol::sessions::{
    Block, HostSession, HostSessionSummary, SessionStatus, SessionsCreate, SessionsQueue,
    SessionsSend, SessionsSteer, SessionsUndoSend,
};
use minicode_protocol::settings::{FollowUpBehavior, SettingChange};
use minicode_runtime::ReserveOutcome;
use minicode_sessions::agents::{AgentCli, AgentEndpoint};
use minicode_sessions::decide::CommandContext;
use minicode_sessions::metadata::SessionPatch;
use minicode_sessions::ports::{AfterCommit, SettledTurn, SettledTurns};
use minicode_sessions::store::SessionStore;
use minicode_testkit::{Call, Gate, ScriptStep, ScriptedHarness};
use serde_json::json;

use super::child_agents::child;
use super::{Engine, Fixture, Wiring, completed, submits};

const START: i64 = 1_800_000_000_000;
const BUILD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const WINDOW: u64 = 2_500;

fn harness_steps() -> Vec<ScriptStep> {
    vec![ScriptStep::Submit(Admission::Accepted), completed()]
}

fn harness() -> ScriptedHarness {
    ScriptedHarness::new(harness_steps())
}

async fn boot(fixture: Fixture, harness: ScriptedHarness, clock: &ManualClock) -> Engine {
    Engine::wired(fixture, harness, clock.clock(), Wiring::default()).await
}

async fn through_the_core(engine: &Engine) {
    let refused = engine
        .command(
            SessionsUndoSend::NAME,
            "barrier",
            json!({ "sessionId": "no-such-session", "messageId": "none" }),
        )
        .await;
    assert!(refused.is_err());
}

async fn advance(engine: &Engine, clock: &ManualClock, ms: u64) {
    clock.set_ms(clock.clock().now_ms() + i64::try_from(ms).unwrap());
    tokio::time::sleep(Duration::from_millis(ms + 1)).await;
    through_the_core(engine).await;
}

async fn follow_ups(engine: &Engine, behavior: FollowUpBehavior) {
    let settings = engine.fixture.settings();
    let change = SettingChange::SessionsFollowUpBehavior(behavior);
    settings.set(change).await.unwrap();
}

async fn held(engine: &Engine, session: &str, id: &str) {
    let params = json!({ "sessionId": session, "text": "Ship it", "undoMs": WINDOW });
    engine
        .command(SessionsSend::NAME, id, params)
        .await
        .expect("the hold");
}

fn users(value: &HostSession) -> Vec<String> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) if !user.draft => Some(user.id.clone()),
            _ => None,
        })
        .collect()
}

fn turns(calls: &[Call]) -> usize {
    submits(calls).len()
}

async fn listed(fixture: &Fixture) -> Vec<HostSessionSummary> {
    let project = fixture.project.id.clone();
    SessionStore::read(&fixture.store, move |conn| {
        SessionStore::summaries(conn, AppId::MINICODE, &project, true)
    })
    .await
    .unwrap()
}

async fn linked(fixture: &Fixture) -> Vec<HostSessionSummary> {
    SessionStore::read(&fixture.store, |conn| {
        SessionStore::linked(conn, AppId::MINICODE, None)
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn a_held_message_reaches_the_harness_only_when_its_window_ends() {
    tokio::time::pause();
    let clock = ManualClock::new(START);
    let engine = boot(Fixture::new().await, harness(), &clock).await;
    let id = engine.create("create").await;
    held(&engine, &id, "m1").await;
    advance(&engine, &clock, WINDOW - 1).await;
    let waiting = engine.fixture.find(&id).await.unwrap();
    assert_eq!(waiting.status, SessionStatus::Idle);
    assert!(users(&waiting).is_empty());
    assert_eq!(waiting.session.sending[0].id, "m1");
    assert_eq!(
        waiting.session.sending[0].until,
        START + i64::try_from(WINDOW).unwrap()
    );
    let row = listed(&engine.fixture).await;
    assert!(row.iter().any(|row| row.id == id && row.sending));
    assert_eq!(turns(&engine.harness.calls()), 0);
    advance(&engine, &clock, 1).await;
    let went = engine.fixture.find(&id).await.unwrap();
    assert_eq!(users(&went), ["m1"]);
    assert!(went.session.sending.is_empty());
    assert!(!listed(&engine.fixture).await.iter().any(|row| row.sending));
}

#[tokio::test]
async fn undo_takes_the_message_back_before_it_goes() {
    tokio::time::pause();
    let clock = ManualClock::new(START);
    let engine = boot(Fixture::new().await, harness(), &clock).await;
    let id = engine.create("create").await;
    let before = engine.fixture.find(&id).await.unwrap().updated_at;
    clock.set_ms(START + 500);
    held(&engine, &id, "m1").await;
    engine
        .command(
            SessionsUndoSend::NAME,
            "undo",
            json!({ "sessionId": id, "messageId": "m1" }),
        )
        .await
        .expect("the undo");
    advance(&engine, &clock, WINDOW + 1).await;
    let after = engine.fixture.find(&id).await.unwrap();
    assert!(after.session.sending.is_empty());
    assert!(users(&after).is_empty());
    assert_eq!(after.updated_at, before);
    assert_eq!(turns(&engine.harness.calls()), 0);
}

#[tokio::test]
async fn undo_of_a_first_message_deletes_the_session_it_made() {
    tokio::time::pause();
    let clock = ManualClock::new(START);
    let engine = boot(Fixture::new().await, harness(), &clock).await;
    let params = json!({ "projectId": engine.fixture.project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised",
        "presentation": { "linkedWorkItem": { "kind": "issue", "repo": "fixture/repo",
            "number": 7, "url": "https://github.com/fixture/repo/issues/7" } },
        "initialMessage": { "text": "Start here", "undoMs": WINDOW } });
    let receipt = engine
        .command(SessionsCreate::NAME, "first", params)
        .await
        .unwrap();
    let id = receipt.session_id;
    let rows = listed(&engine.fixture).await;
    let row = rows.iter().find(|row| row.id == id).expect("listed");
    assert!(row.sending);
    assert_eq!(row.status, SessionStatus::Idle);
    assert!(linked(&engine.fixture).await.iter().any(|row| row.id == id));
    engine
        .command(
            SessionsUndoSend::NAME,
            "undo",
            json!({ "sessionId": id, "messageId": "first" }),
        )
        .await
        .unwrap();
    through_the_core(&engine).await;
    assert!(engine.fixture.find(&id).await.is_none());
    let stored = engine
        .fixture
        .rows(&format!("SELECT id FROM sessions WHERE id = '{id}'"))
        .await;
    assert!(stored.is_empty());
    assert!(!listed(&engine.fixture).await.iter().any(|row| row.id == id));
    assert!(!linked(&engine.fixture).await.iter().any(|row| row.id == id));
    advance(&engine, &clock, WINDOW + 1).await;
    assert_eq!(turns(&engine.harness.calls()), 0);
}

#[tokio::test]
async fn a_held_message_keeps_the_machines_follow_up_choice() {
    tokio::time::pause();
    for setting in [FollowUpBehavior::Queue, FollowUpBehavior::Steer] {
        let clock = ManualClock::new(START);
        let engine = boot(Fixture::new().await, harness(), &clock).await;
        follow_ups(&engine, setting).await;
        let id = engine.create("create").await;
        held(&engine, &id, "m1").await;
        let other = match setting {
            FollowUpBehavior::Queue => FollowUpBehavior::Steer,
            _ => FollowUpBehavior::Queue,
        };
        follow_ups(&engine, other).await;
        through_the_core(&engine).await;
        let waiting = engine.fixture.find(&id).await.unwrap();
        assert_eq!(waiting.session.sending[0].follow_up, Some(setting));
        engine.stop().await;
    }
}

#[tokio::test]
async fn archiving_drops_what_the_session_holds() {
    tokio::time::pause();
    let clock = ManualClock::new(START);
    let engine = boot(Fixture::new().await, harness(), &clock).await;
    let id = engine.create("create").await;
    held(&engine, &id, "m1").await;
    let patch = SessionPatch {
        archived: Some(true),
        ..SessionPatch::default()
    };
    engine
        .core()
        .update_session(AppId::MINICODE, &SessionId(id.clone()), patch)
        .await
        .unwrap();
    advance(&engine, &clock, WINDOW + 1).await;
    let archived = engine.fixture.find(&id).await.unwrap();
    assert!(archived.session.sending.is_empty());
    assert!(users(&archived).is_empty());
    assert_eq!(turns(&engine.harness.calls()), 0);
}

#[tokio::test]
async fn an_agents_archive_refused_over_a_held_message_lets_it_go() {
    tokio::time::pause();
    let clock = ManualClock::new(START);
    let working = Gate::default();
    let scripted = ScriptedHarness::new(harness_steps())
        .then(vec![
            ScriptStep::Submit(Admission::Accepted),
            ScriptStep::Wait(working.clone()),
            completed(),
        ])
        .then(harness_steps());
    let fixture = Fixture::with_agents().await;
    let wiring = Wiring {
        agents: Some(Arc::new(Ledger::new())),
        agent_endpoint: Some(AgentEndpoint {
            socket: fixture.sandbox.root().join("agent.sock"),
            cli: AgentCli::link(
                fixture.sandbox.root().join("agent-bin"),
                PathBuf::from(crate::support::HOST),
            ),
        }),
        ..Wiring::default()
    };
    let engine = Engine::wired(fixture, scripted, clock.clock(), wiring).await;
    let agent = engine.create("create-agent").await;
    let params = json!({ "sessionId": agent, "text": "Tidy up" });
    engine
        .command(SessionsSend::NAME, "agent-send", params)
        .await
        .unwrap();
    engine
        .until(&agent, "the agent's turn", |value| value.session.busy)
        .await;
    let calls = engine
        .calls_until("the agent's submit", |calls| {
            calls.iter().any(|call| matches!(call, Call::Submit { .. }))
        })
        .await;
    let token = calls
        .iter()
        .find_map(|call| match call {
            Call::Open(request) => request.grant.as_ref().map(|grant| grant.token.clone()),
            _ => None,
        })
        .expect("the agent's grant");
    let grant = engine
        .core()
        .grants()
        .resolve(&token)
        .expect("a live grant");
    let parent = child(&engine, &agent, "create-parent").await;
    let below = child(&engine, &parent, "create-below").await;
    held(&engine, &below, "held").await;

    for id in [&parent, &below] {
        let refused = engine
            .core()
            .archive_session_as(&SessionId(id.clone()), true, grant.clone())
            .await
            .unwrap_err();
        assert_eq!(refused.code, ErrorCode::Conflict);
        assert_eq!(refused.reason.as_deref(), Some("user_message_held"));
        assert!(!engine.fixture.find(&parent).await.unwrap().archived);
        let holder = engine.fixture.find(&below).await.unwrap();
        assert!(!holder.archived);
        assert_eq!(holder.session.sending.len(), 1);
    }

    advance(&engine, &clock, WINDOW + 1).await;
    let sent = engine.fixture.find(&below).await.unwrap();
    assert!(sent.session.sending.is_empty());
    assert_eq!(users(&sent), ["held"], "the window let it go");
    tokio::time::resume();
    engine
        .until(&below, "its turn ended", |value| !value.session.busy)
        .await;
    let (_, affected) = engine
        .core()
        .archive_session_as(&SessionId(below.clone()), true, grant)
        .await
        .unwrap();
    assert_eq!(affected, 0);
    assert!(engine.fixture.find(&below).await.unwrap().archived);
    working.release();
}

#[tokio::test]
async fn a_users_steer_that_finds_its_turn_ended_starts_the_next_turn_once() {
    let harness = ScriptedHarness::new([harness_steps(), harness_steps()].concat());
    let calls = harness.clone();
    let engine = Engine::start(harness).await;
    let id = engine.create("create").await;
    let send = |text: &str| json!({ "sessionId": id, "text": text });
    engine
        .command(SessionsSend::NAME, "first", send("Start"))
        .await
        .expect("the first turn");
    let idle = |value: &HostSession| value.status != SessionStatus::Running && !value.session.busy;
    engine.until(&id, "the first turn ended", idle).await;

    let steered = engine
        .command(SessionsSteer::NAME, "late", send("One more thing"))
        .await
        .expect("the message starts a turn");
    let again = engine
        .command(SessionsSteer::NAME, "late", send("One more thing"))
        .await
        .expect("the same command answers its first receipt");
    assert_eq!(again.revision, steered.revision);
    let ended = engine
        .until(&id, "the second turn ended", |value| {
            idle(value) && users(value).len() == 2
        })
        .await;
    assert_eq!(users(&ended), ["first", "late"]);
    assert_eq!(turns(&calls.calls()), 2);

    let machine = CommandContext::system(CommandId("machine".into()), AppId::MINICODE);
    let refused = engine
        .core()
        .command(SessionsSteer::NAME, send("From the daemon"), machine)
        .await
        .expect_err("only a user's message starts a turn this way");
    assert_eq!(refused.reason.as_deref(), Some("not_running"));
}

#[tokio::test]
async fn a_held_message_brings_its_session_back_only_when_it_goes() {
    tokio::time::pause();
    let clock = ManualClock::new(START);
    let engine = boot(Fixture::new().await, harness(), &clock).await;
    let id = engine.create("create").await;
    let patch = SessionPatch {
        archived: Some(true),
        ..SessionPatch::default()
    };
    engine
        .core()
        .update_session(AppId::MINICODE, &SessionId(id.clone()), patch)
        .await
        .unwrap();

    held(&engine, &id, "withdrawn").await;
    assert!(engine.fixture.find(&id).await.unwrap().archived);
    engine
        .command(
            SessionsUndoSend::NAME,
            "undo",
            json!({ "sessionId": id, "messageId": "withdrawn" }),
        )
        .await
        .expect("the undo");
    advance(&engine, &clock, WINDOW + 1).await;
    assert!(engine.fixture.find(&id).await.unwrap().archived);

    held(&engine, &id, "kept").await;
    assert!(engine.fixture.find(&id).await.unwrap().archived);
    advance(&engine, &clock, WINDOW + 1).await;
    let back = engine.fixture.find(&id).await.unwrap();
    assert!(!back.archived);
    assert_eq!(back.archived_at, None);
    assert_eq!(users(&back), ["kept"]);
}

#[tokio::test]
async fn a_restart_keeps_each_window() {
    tokio::time::pause();
    let clock = ManualClock::new(START);
    let engine = boot(Fixture::new().await, harness(), &clock).await;
    let early = engine.create("early").await;
    let late = engine.create("late").await;
    held(&engine, &early, "e1").await;
    clock.set_ms(START + 2_000);
    held(&engine, &late, "l1").await;
    let fixture = engine.stop().await;
    clock.set_ms(START + 3_000);
    let engine = boot(fixture, harness().then(harness_steps()), &clock).await;
    advance(&engine, &clock, 0).await;
    let went = engine.fixture.find(&early).await.unwrap();
    assert_eq!(users(&went), ["e1"]);
    assert!(went.session.sending.is_empty());
    let waiting = engine.fixture.find(&late).await.unwrap();
    assert_eq!(waiting.session.sending[0].id, "l1");
    assert!(users(&waiting).is_empty());
    advance(&engine, &clock, 1_500).await;
    assert_eq!(users(&engine.fixture.find(&late).await.unwrap()), ["l1"]);
}

#[tokio::test]
async fn a_window_that_ends_during_an_update_goes_once_it_ends() {
    tokio::time::pause();
    let clock = ManualClock::new(START);
    let engine = boot(Fixture::new().await, harness(), &clock).await;
    let id = engine.create("create").await;
    held(&engine, &id, "m1").await;
    assert_eq!(
        engine.fence.reserve(BUILD).await.unwrap(),
        ReserveOutcome::Reserved
    );
    advance(&engine, &clock, WINDOW).await;
    let waiting = engine.fixture.find(&id).await.unwrap();
    assert!(users(&waiting).is_empty());
    assert_eq!(waiting.session.sending.len(), 1);
    assert!(waiting.session.sending[0].refused.is_none());
    engine.fence.release().await.unwrap();
    advance(&engine, &clock, 2_000).await;
    let went = engine.fixture.find(&id).await.unwrap();
    assert_eq!(users(&went), ["m1"]);
    assert!(went.session.sending.is_empty());
}

type SettleLog = Vec<(Option<String>, bool)>;

#[derive(Default, Clone)]
struct Settles(Arc<Mutex<SettleLog>>, Arc<tokio::sync::Notify>);

impl SettledTurns for Settles {
    fn settled(
        &self,
        _: &rusqlite::Transaction<'_>,
        turn: &SettledTurn<'_>,
        _: i64,
    ) -> Result<Option<AfterCommit>, rusqlite::Error> {
        let seen = (turn.saved.run_id.clone(), turn.wakes_again);
        self.0.lock().unwrap().push(seen);
        self.1.notify_waiters();
        Ok(None)
    }
}

impl Settles {
    fn seen(&self) -> Vec<(Option<String>, bool)> {
        self.0.lock().unwrap().clone()
    }

    async fn until(&self, count: usize) {
        loop {
            let projected = self.1.notified();
            if self.seen().len() >= count {
                return;
            }
            projected.await;
        }
    }
}

async fn settling_under_a_hold() -> (Engine, Settles, ManualClock, String) {
    let gate = Gate::default();
    let settles = Settles::default();
    let harness = ScriptedHarness::new(harness_steps()).then(vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Wait(gate.clone()),
        completed(),
    ]);
    let wiring = Wiring {
        settled: vec![Arc::new(settles.clone())],
        ..Wiring::default()
    };
    let clock = ManualClock::new(START);
    let engine = Engine::wired(Fixture::new().await, harness, clock.clock(), wiring).await;
    let id = engine.create("create").await;
    engine.send(&id, "first", "First").await.unwrap();
    let params = json!({ "sessionId": &id, "text": "Next", "undoMs": WINDOW });
    engine
        .command(SessionsQueue::NAME, "m1", params)
        .await
        .expect("the hold");
    gate.release();
    settles.until(1).await;
    (engine, settles, clock, id)
}

#[tokio::test]
async fn a_settle_under_a_held_message_announces_once_after_undo() {
    tokio::time::pause();
    let (engine, settles, _clock, id) = settling_under_a_hold().await;
    let first = engine.fixture.find(&id).await.unwrap().run_id;
    assert_eq!(settles.seen(), [(first.clone(), true)]);
    engine
        .command(
            SessionsUndoSend::NAME,
            "undo",
            json!({ "sessionId": &id, "messageId": "m1" }),
        )
        .await
        .unwrap();
    through_the_core(&engine).await;
    assert_eq!(
        settles.seen(),
        [(first.clone(), true), (first.clone(), false)]
    );
    engine.send(&id, "again", "Again").await.unwrap();
    settles.until(3).await;
    let again = engine.fixture.find(&id).await.unwrap().run_id;
    assert_ne!(again, first);
    assert_eq!(
        settles.seen(),
        [(first.clone(), true), (first, false), (again, false)]
    );
}

#[tokio::test]
async fn a_held_message_that_goes_takes_the_banner_to_its_own_turn() {
    tokio::time::pause();
    let (engine, settles, clock, id) = settling_under_a_hold().await;
    let first = engine.fixture.find(&id).await.unwrap().run_id;
    advance(&engine, &clock, WINDOW).await;
    settles.until(2).await;
    let next = engine.fixture.find(&id).await.unwrap();
    assert_eq!(users(&next).last().map(String::as_str), Some("m1"));
    assert_ne!(next.run_id, first);
    assert_eq!(settles.seen(), [(first, true), (next.run_id, false)]);
}
