use std::time::Duration;

use minicode_harness::api::{HarnessEvent, HarnessSignal};
use minicode_sessions::api::SessionEvent;
use minicode_testkit::{Gate, ScriptStep, ScriptedHarness};
use tokio::sync::broadcast;

use super::{Engine, completed, saved_at, submits};

const STEPS: u64 = 1_000;

fn delta(text: &str) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::MessageDelta {
        text: text.to_owned(),
    }))
}

fn marker() -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::ExecutionState {
        running: Vec::new(),
        agents: Vec::new(),
        known: true,
    })
}

async fn drained(engine: &Engine) {
    engine.core().rotation_pending().await.unwrap();
}

async fn delay(
    engine: &Engine,
    events: &mut broadcast::Receiver<SessionEvent>,
    id: &str,
    base: u64,
    gate: &Gate,
) -> (u64, u64) {
    gate.release();
    let mut published = None;
    loop {
        if let SessionEvent::Changed {
            session_id,
            revision,
            ..
        } = events.recv().await.unwrap()
            && session_id.0 == id
        {
            if revision > base {
                published.get_or_insert(revision);
            } else {
                break;
            }
        }
        if published.is_some() {
            break;
        }
    }
    if let Some(revision) = published {
        return (0, revision);
    }
    for step in 1..=STEPS {
        tokio::time::advance(Duration::from_millis(1)).await;
        tokio::time::sleep_until(tokio::time::Instant::now()).await;
        tokio::task::yield_now().await;
        drained(engine).await;
        while let Ok(event) = events.try_recv() {
            if let SessionEvent::Changed {
                session_id,
                revision,
                ..
            } = event
                && session_id.0 == id
                && revision > base
            {
                return (step, revision);
            }
        }
    }
    panic!("no save of {id} past revision {base} within {STEPS} ms");
}

pub(crate) async fn measure() -> (u64, u64) {
    let first = Gate::default();
    let second = Gate::default();
    let end = Gate::default();
    let script = vec![
        ScriptStep::Submit(minicode_harness::api::Admission::Accepted),
        ScriptStep::Wait(first.clone()),
        delta("First"),
        marker(),
        ScriptStep::Wait(second.clone()),
        delta(" token"),
        marker(),
        ScriptStep::Wait(end.clone()),
        completed(),
    ];
    let engine = Engine::start(ScriptedHarness::new(Vec::new()).then(script)).await;
    let id = engine.create("create").await;
    let mut events = engine.events();
    let wait = crate::support::daemon::DAEMON_WAIT;
    let (release_clock, held_clock) = std::sync::mpsc::channel::<()>();
    let (entered, ready) = tokio::sync::oneshot::channel();
    let holding = tokio::task::spawn_blocking(move || {
        let _ = entered.send(());
        let _ = held_clock.recv_timeout(wait);
    });
    ready.await.unwrap();

    engine.send(&id, "send", "Stream").await.unwrap();
    saved_at(&mut events, &id, 0, async || {
        submits(&engine.harness.calls()).len() == 1
    })
    .await;
    drained(&engine).await;
    tokio::time::advance(Duration::from_secs(1)).await;
    drained(&engine).await;
    while events.try_recv().is_ok() {}
    let base = engine.fixture.find(&id).await.unwrap().revision;

    let (first_delay, saved) = delay(&engine, &mut events, &id, base, &first).await;
    drained(&engine).await;
    while events.try_recv().is_ok() {}
    let (second_delay, _) = delay(&engine, &mut events, &id, saved, &second).await;

    end.release();
    drop(release_clock);
    holding.await.unwrap();
    engine.stop().await;
    (first_delay, second_delay)
}

#[tokio::test(start_paused = true)]
async fn the_first_delta_after_a_quiet_window_saves_at_once() {
    assert_eq!(
        measure().await,
        (0, 120),
        "virtual ms until each delta's save"
    );
}

#[tokio::test(start_paused = true)]
#[ignore = "a measurement; the printed delays are the receipt"]
async fn first_token_delay() {
    let (first, second) = measure().await;
    println!("S2a first delta after a quiet second: published after {first} ms (virtual)");
    println!("S2a delta right after a save: published after {second} ms (virtual)");
}
