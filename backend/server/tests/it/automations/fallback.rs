use minicode_client::RawRequest;
use minicode_protocol::Method;
use minicode_protocol::automations::{
    AutomationIdParams, AutomationRun, AutomationRunStatus, AutomationsRunNow, AutomationsRunsList,
    AutomationsUpsert,
};
use minicode_protocol::sessions::{Block, FallbackReason, HostSession, TurnState, WakeReason};
use serde_json::{Value, json};

use super::targets::DIRECT;
use crate::flow::{Flow, Follower, command, create, idle};
use crate::support::daemon::TestClient;

fn definition(cwd: &str, fallbacks: Option<Value>) -> Value {
    let mut definition = json!({
        "id": "nightly", "name": "Nightly", "prompt": "Say hello", "harness": "claude",
        "model": "claude:sonnet-5", "cwd": cwd, "workspaceMode": "current",
        "scheduleKind": "hourly", "minute": 0, "time": "09:00",
        "dayOfWeek": 1, "missedRunGraceMinutes": 0, "enabled": false,
        "triggers": [{ "id": "hourly", "kind": "time", "scheduleKind": "hourly", "minute": 0,
            "time": "09:00", "dayOfWeek": 1 }],
    });
    if let Some(fallbacks) = fallbacks {
        definition["fallbackModels"] = fallbacks;
    }
    definition
}

fn machine_fallbacks(models: Value) -> Value {
    json!({ "key": "models.fallbacks", "value": models })
}

async fn call(client: &TestClient, method: &str, params: Value) -> Value {
    client
        .request(RawRequest {
            method: method.to_owned(),
            params,
            command_id: None,
            env: None,
        })
        .await
        .unwrap()
}

async fn runs(client: &TestClient) -> Vec<AutomationRun> {
    client
        .call::<AutomationsRunsList>(AutomationIdParams {
            app: None,
            id: "nightly".to_owned(),
        })
        .await
        .unwrap()
}

pub(super) fn turns(value: &HostSession) -> Vec<TurnState> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) => user.turn.as_ref().map(|turn| turn.state),
            _ => None,
        })
        .collect()
}

async fn fire(scenarios: &[&str], fallbacks: Option<Value>) -> (Flow, TestClient, String) {
    let flow = Flow::start(scenarios);
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let haiku = json!([{ "harness": "claude", "model": "claude:haiku-5-5" }]);
    call(&client, "settings.set", machine_fallbacks(haiku.clone())).await;
    let saved = call(
        &client,
        AutomationsUpsert::NAME,
        json!({ "automation": definition(&project.cwd, fallbacks.clone()) }),
    )
    .await;
    let expected = fallbacks.unwrap_or(haiku);
    assert_eq!(saved["fallbackModels"], expected, "{saved}");
    call(&client, "settings.set", machine_fallbacks(json!([]))).await;
    let run = command::<AutomationsRunNow>(&client, "run-nightly", json!({ "id": "nightly" }))
        .await
        .unwrap();
    let session = run.session_id.expect("the run's session");
    (flow, client, session)
}

#[tokio::test(flavor = "multi_thread")]
async fn b20_a_new_automation_keeps_its_copy_of_the_machines_list_and_continues_on_it() {
    let (flow, client, session) = fire(
        &[
            "automations/fallback-overloaded.jsonl",
            "automations/fallback-continue.jsonl",
        ],
        None,
    )
    .await;
    let mut follower = Follower::new(&client, &session).await;
    let value = follower
        .until("the continue settles on the fallback model", |value| {
            idle(value) && turns(value) == [TurnState::Failed, TurnState::Settled]
        })
        .await
        .clone();
    assert_eq!(value.session.model, "claude:haiku-5-5");
    let woke = value
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::User(user) => user.wake.clone(),
            _ => None,
        });
    let woke = woke.expect("the continue is a wake line");
    assert_eq!(woke.reason, WakeReason::Fallback);
    let runs = runs(&client).await;
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert_eq!(runs[0].status, AutomationRunStatus::Succeeded, "{runs:?}");
    let [fallback] = runs[0].fallbacks.as_slice() else {
        panic!("one fallback: {runs:?}");
    };
    assert_eq!(fallback.reason, FallbackReason::Overloaded);
    assert_eq!(fallback.from.id, "claude:sonnet-5");
    assert_eq!(fallback.to.id, "claude:haiku-5-5");
    assert_eq!(
        flow.fake.starts().len(),
        2,
        "the continue opened the fallback model"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn b19_an_empty_fallback_list_fails_on_its_own_model() {
    let (flow, client, session) =
        fire(&["automations/fallback-overloaded.jsonl"], Some(json!([]))).await;
    let mut follower = Follower::new(&client, &session).await;
    let value = follower
        .until("the overloaded turn fails", |value| {
            idle(value) && turns(value) == [TurnState::Failed]
        })
        .await
        .clone();
    assert_eq!(value.session.model, "claude:sonnet-5");
    assert!(value.session.fallback_disabled);
    assert!(value.session.queued_messages.is_empty());
    let runs = runs(&client).await;
    assert_eq!(runs[0].status, AutomationRunStatus::Failed, "{runs:?}");
    assert!(runs[0].fallbacks.is_empty());
    assert_eq!(flow.fake.starts().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_direct_run_follows_its_sessions_fallback_under_its_access() {
    let flow = Flow::with_env(
        &[
            "automations/fallback-targeted-overloaded.jsonl",
            "automations/fallback-continue.jsonl",
        ],
        &[DIRECT],
    );
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-1", &project).await;
    call(
        &client,
        "settings.set",
        json!({ "key": "models.fallbacks",
            "value": [{ "harness": "claude", "model": "claude:haiku-5-5" }] }),
    )
    .await;
    let mut targeted = definition(&project.cwd, Some(json!([])));
    targeted["targetSessionId"] = json!(session);
    call(
        &client,
        AutomationsUpsert::NAME,
        json!({ "automation": targeted }),
    )
    .await;
    command::<AutomationsRunNow>(&client, "run-nightly", json!({ "id": "nightly" }))
        .await
        .unwrap();
    let mut follower = Follower::new(&client, &session).await;
    follower
        .until("the continue settles on the fallback model", |value| {
            idle(value) && turns(value) == [TurnState::Failed, TurnState::Settled]
        })
        .await;
    let runs = runs(&client).await;
    assert_eq!(runs[0].status, AutomationRunStatus::Succeeded, "{runs:?}");
    assert_eq!(runs[0].fallbacks.len(), 1, "{runs:?}");
    assert_eq!(flow.fake.starts().len(), 2);
}
