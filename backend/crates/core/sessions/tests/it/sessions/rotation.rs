use super::scripts::{claude_fake, ended, prepared, rotation_request, text, tool};
use super::{Engine, Fixture, Wiring, completed, opens, submits};
use minicode_harness::admission::RotationOutcome;
use minicode_harness::api::{Admission, HarnessEvent, HarnessSignal, TurnOutcome};
use minicode_kernel::{ManualClock, SessionId};
use minicode_protocol::AppId;
use minicode_protocol::accounts::AccountProvider;
use minicode_protocol::sessions::{Block, SessionStatus};
use minicode_testkit::{Call, Gate, ScriptStep};

mod admissions;
mod intents;
mod members;
mod refused_turns;

fn streaming(tools: &Gate, child: &Gate) -> Vec<ScriptStep> {
    vec![
        ScriptStep::Submit(Admission::Accepted),
        tool("tool"),
        ScriptStep::Emit(HarnessSignal::ExecutionState {
            running: vec!["native-child".into()],
            agents: Vec::new(),
            known: true,
        }),
        ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::BackgroundUpdated {
            tasks: Vec::new(),
            agents: 0,
        })),
        ScriptStep::Wait(tools.clone()),
        ended("tool"),
        text("tool ended"),
        ScriptStep::Wait(child.clone()),
        ScriptStep::Emit(HarnessSignal::ExecutionState {
            running: Vec::new(),
            agents: Vec::new(),
            known: true,
        }),
        text("child ended"),
        ScriptStep::Interrupt,
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        }),
    ]
}
async fn shown(engine: &Engine, id: &str, text: &str) {
    engine
        .until(id, text, |value| {
            value
                .session
                .blocks
                .iter()
                .any(|block| matches!(&**block, Block::Assistant(a) if a.text.ends_with(text)))
        })
        .await;
}

async fn submitted(engine: &Engine, id: &str, count: usize) {
    let mut events = engine.events();
    if submits(&engine.harness.calls()).len() < count {
        let revision = engine.fixture.find(id).await.unwrap().revision;
        super::saved_at(&mut events, id, revision, async || {
            submits(&engine.harness.calls()).len() >= count
        })
        .await;
    }
    assert_eq!(submits(&engine.harness.calls()).len(), count);
}
