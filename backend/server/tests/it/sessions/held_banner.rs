use std::sync::{Arc, Mutex};
use std::time::Duration;

use minicode_harness::api::{Admission, HarnessEvent, HarnessSignal, TurnOutcome};
use minicode_kernel::Clock;
use minicode_protocol::sessions::SessionStatus;
use minicode_sessions::park::{BACKGROUND_BANNER_HOLD, BACKGROUND_WAKE_GRACE};
use minicode_sessions::ports::{AfterCommit, SettledTurn, SettledTurns};
use minicode_testkit::{Gate, ScriptStep, ScriptedHarness};

use super::{Engine, Fixture, Wiring, completed, saved_at};
use crate::support::daemon::DAEMON_WAIT;

#[derive(Default, Clone)]
struct Projected(Arc<Mutex<Vec<(bool, bool)>>>);

impl SettledTurns for Projected {
    fn settled(
        &self,
        _: &rusqlite::Transaction<'_>,
        turn: &SettledTurn<'_>,
        _: i64,
    ) -> Result<Option<AfterCommit>, rusqlite::Error> {
        self.0
            .lock()
            .unwrap()
            .push((turn.banner_held, turn.background_running));
        Ok(None)
    }
}

impl Projected {
    fn seen(&self) -> Vec<(bool, bool)> {
        self.0.lock().unwrap().clone()
    }

    async fn reached(&self, count: usize) {
        let deadline = std::time::Instant::now() + DAEMON_WAIT;
        while self.seen().len() < count {
            assert!(
                std::time::Instant::now() < deadline,
                "projected {:?}",
                self.seen()
            );
            std::thread::sleep(Duration::from_millis(1));
            tokio::task::yield_now().await;
        }
    }
}

const HELD: (bool, bool) = (true, false);
const ANNOUNCED: (bool, bool) = (false, false);
const ANNOUNCED_RUNNING: (bool, bool) = (false, true);

fn running(tasks: &[&str]) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::BackgroundUpdated {
        tasks: tasks.iter().map(|task| (*task).to_owned()).collect(),
        agents: 0,
    }))
}

async fn turn_over_a_command(
    ended: ScriptStep,
    later: Vec<ScriptStep>,
) -> (Engine, Projected, String, tokio::time::Instant) {
    let mut script = vec![
        ScriptStep::Submit(Admission::Accepted),
        running(&["npm test"]),
        ended,
    ];
    script.extend(later);
    tokio::spawn(async {
        loop {
            tokio::task::yield_now().await;
        }
    });
    let projected = Projected::default();
    let engine = Engine::wired(
        Fixture::new().await,
        ScriptedHarness::new(Vec::new()).then(script),
        Clock::system(),
        Wiring {
            settled: vec![Arc::new(projected.clone())],
            ..Wiring::default()
        },
    )
    .await;
    let id = engine.create("create").await;
    let mut events = engine.events();
    engine.send(&id, "send", "Run the tests").await.unwrap();
    saved_at(&mut events, &id, 0, async || {
        engine
            .fixture
            .find(&id)
            .await
            .is_some_and(|value| value.status == SessionStatus::Idle)
    })
    .await;
    settled_in_core(&engine).await;
    (engine, projected, id, tokio::time::Instant::now())
}

async fn settled_in_core(engine: &Engine) {
    engine.core().rotation_pending().await.unwrap();
}

async fn advance_to(start: tokio::time::Instant, at: Duration) {
    tokio::time::advance(start + at - tokio::time::Instant::now()).await;
}

#[tokio::test(start_paused = true)]
async fn work_still_running_at_the_limit_announces_once() {
    let (engine, projected, _, start) = turn_over_a_command(completed(), Vec::new()).await;
    assert_eq!(projected.seen(), [HELD]);
    advance_to(start, BACKGROUND_BANNER_HOLD - Duration::from_secs(1)).await;
    assert_eq!(projected.seen(), [HELD]);
    advance_to(start, BACKGROUND_BANNER_HOLD + Duration::from_secs(1)).await;
    projected.reached(2).await;
    assert_eq!(projected.seen(), [HELD, ANNOUNCED_RUNNING]);
    advance_to(start, BACKGROUND_BANNER_HOLD * 2).await;
    assert_eq!(projected.seen(), [HELD, ANNOUNCED_RUNNING]);
    engine.stop().await;
}

#[tokio::test(start_paused = true)]
async fn work_that_ends_with_no_wake_announces_after_the_grace() {
    let gate = Gate::default();
    let later = vec![ScriptStep::Wait(gate.clone()), running(&[])];
    let (engine, projected, id, _) = turn_over_a_command(completed(), later).await;
    let mut events = engine.events();
    gate.release();
    saved_at(&mut events, &id, 0, async || {
        engine
            .fixture
            .find(&id)
            .await
            .is_some_and(|value| value.session.background_tasks.is_empty())
    })
    .await;
    settled_in_core(&engine).await;
    let ended = tokio::time::Instant::now();
    assert_eq!(projected.seen(), [HELD]);
    advance_to(ended, BACKGROUND_WAKE_GRACE - Duration::from_secs(1)).await;
    assert_eq!(projected.seen(), [HELD]);
    advance_to(ended, BACKGROUND_WAKE_GRACE + Duration::from_secs(1)).await;
    projected.reached(2).await;
    assert_eq!(projected.seen(), [HELD, ANNOUNCED]);
    engine.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_failed_turn_is_never_held() {
    let failed = ScriptStep::Emit(HarnessSignal::TurnSettled {
        outcome: TurnOutcome::Failed {
            message: "provider exited".to_owned(),
            auth_required: false,
            unavailable: None,
        },
    });
    let (engine, projected, _, _) = turn_over_a_command(failed, Vec::new()).await;
    assert_eq!(projected.seen(), [ANNOUNCED]);
    engine.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_daemon_stop_announces_what_it_holds() {
    let (engine, projected, _, _) = turn_over_a_command(completed(), Vec::new()).await;
    engine.stop().await;
    assert_eq!(projected.seen(), [HELD, ANNOUNCED_RUNNING]);
}
