use minicode_harness::admission::RotationRequest;
use minicode_harness::api::{HarnessEvent, HarnessSignal};
use minicode_protocol::accounts::AccountProvider;
use minicode_protocol::sessions::{Block, HostSession};
use minicode_testkit::{ScriptStep, ScriptedHarness};

use super::Engine;

pub(crate) fn claude_fake(script: Vec<ScriptStep>) -> ScriptedHarness {
    ScriptedHarness::new(script).with_account_provider("claude")
}

pub(crate) fn text(value: &str) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::MessageSnapshot {
        text: value.into(),
    }))
}

pub(crate) fn tool(id: &str) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::ToolStarted {
        call_id: id.into(),
        title: id.into(),
        kind: Some("execute".into()),
        status: Some("in_progress".into()),
        background: false,
        preview: None,
        paths: Vec::new(),
        agent_model: None,
    }))
}

pub(crate) fn ended(id: &str) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::ToolUpdated {
        call_id: id.into(),
        title: None,
        kind: None,
        status: Some("completed".into()),
        detail: None,
        preview: None,
        paths: Vec::new(),
        agent_model: None,
    }))
}

pub(crate) fn rotation_request(ids: Vec<String>) -> RotationRequest {
    RotationRequest {
        operation_id: "rotation-test".into(),
        provider: AccountProvider::Claude,
        place_id: "default".into(),
        from_account_id: "old".into(),
        to_account_id: "target".into(),
        session_ids: ids,
    }
}

pub(crate) async fn prepared(engine: &Engine, request: &RotationRequest) {
    let work = async {
        while !engine
            .core()
            .prepare_rotation(request.clone())
            .await
            .unwrap()
            .ready
        {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(crate::support::test_module::WAIT, work)
        .await
        .expect("rotation did not park its members");
}

pub(crate) fn continues(value: &HostSession) -> usize {
    value
        .session
        .blocks
        .iter()
        .filter(|block| {
            matches!(&***block, Block::User(user)
                if user.text == "Continue from where you left off.")
        })
        .count()
}
