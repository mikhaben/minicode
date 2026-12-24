use minicode_protocol::automations::{AutomationRunPath, AutomationRunStatus};
use minicode_protocol::sessions::{FallbackReason, HostSession, SessionsCreate, TurnState};
use serde_json::{Value, json};

use super::delivery::{reports, runs, settled};
use super::fallback::turns;
use super::targets::{definition, run_now, upsert};
use crate::flow::{Flow, Follower, command, idle, texts};
use crate::support::daemon::TestClient;
use crate::support::fake::{Fake, stdin};

const MODEL: &str = "codex:gpt-5.6-sol";
const BACKUP: &str = "codex:gpt-6-astra";
const TIMED_OUT: &str = "automations/routing-timeout.jsonl";
const CONTINUED: &str = "automations/routing-timeout-continued.jsonl";
const TIMED_OUT_AGAIN: &str = "automations/routing-timeout-again.jsonl";
const TIMED_OUT_AFTER_WORK: &str = "automations/routing-timeout-after-work.jsonl";
const TIMED_OUT_UNKEPT: &str = "automations/routing-timeout-unkept.jsonl";

fn backup() -> Value {
    json!([{ "harness": "codex", "model": BACKUP }])
}

async fn codex(scenarios: &[&str], fallbacks: Value) -> (Flow, TestClient, String) {
    let fake = Fake::new("codex", scenarios).with_catalog("codex/23-catalog.jsonl");
    let flow = Flow::with_forge(fake, &[]);
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let params = json!({ "projectId": project.id, "harness": "codex", "model": MODEL,
        "runtimeMode": "full-access" });
    let target = command::<SessionsCreate>(&client, "create-target", params)
        .await
        .unwrap()
        .session_id;
    let mut automation = definition("daily", "Daily", "Say hello", &project.cwd, &target);
    automation["harness"] = json!("codex");
    automation["model"] = json!(MODEL);
    automation["fallbackModels"] = fallbacks;
    upsert(&client, automation).await.unwrap();
    (flow, client, target)
}

fn sent(flow: &Flow) -> Vec<Value> {
    stdin(&flow.fake.log())
        .into_iter()
        .filter(|line| line["method"] == "turn/start")
        .map(|line| line["params"]["input"][0]["text"].clone())
        .collect()
}

async fn ran_in(client: &TestClient, session: &str, ends: &[TurnState]) -> HostSession {
    Follower::new(client, session)
        .await
        .until("the run's turns end", |value| {
            idle(value) && turns(value) == ends
        })
        .await
        .clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_chat_run_continues_once_after_a_routing_timeout_without_fallbacks() {
    let (flow, client, _) = codex(&[TIMED_OUT, CONTINUED], json!([])).await;
    let project = flow.open_project(&client).await;
    let mut automation = definition("nightly", "Nightly", "Say hello", &project.cwd, "");
    automation
        .as_object_mut()
        .unwrap()
        .remove("targetSessionId");
    automation["harness"] = json!("codex");
    automation["model"] = json!(MODEL);
    automation["fallbackModels"] = json!([]);
    upsert(&client, automation).await.unwrap();
    let session = run_now(&client, "run-1", "nightly")
        .await
        .unwrap()
        .session_id
        .expect("the run's session");
    let value = ran_in(&client, &session, &[TurnState::Failed, TurnState::Settled]).await;
    assert_eq!(value.session.model, MODEL);
    assert!(value.session.fallback_disabled);
    assert!(value.session.queued_messages.is_empty());
    assert_eq!(texts(&value, "assistant"), ["Hello."]);
    let (automation, run) = settled(&client, "nightly", AutomationRunStatus::Succeeded).await;
    assert_eq!(automation.failed_in_a_row, 0);
    let [retry] = run.fallbacks.as_slice() else {
        panic!("one retry: {run:?}");
    };
    assert_eq!(retry.reason, FallbackReason::Unreachable);
    assert_eq!((retry.from.id.as_str(), &retry.to), (MODEL, &retry.from));
    assert_eq!(
        sent(&flow),
        ["Say hello", "Continue from where you left off."],
        "the prompt is never sent twice"
    );
    assert_eq!(flow.fake.starts().len(), 2, "the retry gets a new process");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_session_reports_the_retrys_reply_to_its_target_once() {
    let (flow, client, target) = codex(
        &[TIMED_OUT, CONTINUED, "codex/01-plain-turn.jsonl"],
        json!([]),
    )
    .await;
    run_now(&client, "run-1", "daily").await.unwrap();
    let (_, run) = settled(&client, "daily", AutomationRunStatus::Succeeded).await;
    assert_eq!(run.path, Some(AutomationRunPath::RunSession));
    assert_eq!(run.fallbacks.len(), 1, "{run:?}");
    let value = Follower::new(&client, &target)
        .await
        .until("the result arrives", |value| !reports(value).is_empty())
        .await
        .clone();
    let reports = reports(&value);
    assert_eq!(reports.len(), 1, "{reports:?}");
    assert_eq!(reports[0].body, "Hello.");
    assert_eq!(
        sent(&flow)[..2],
        ["Say hello", "Continue from where you left off."]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_routing_timeout_ends_the_run_as_failed() {
    let (flow, client, _) = codex(&[TIMED_OUT, TIMED_OUT_AGAIN, CONTINUED], json!([])).await;
    let session = run_now(&client, "run-1", "daily")
        .await
        .unwrap()
        .session_id
        .expect("the run's session");
    let value = ran_in(&client, &session, &[TurnState::Failed, TurnState::Failed]).await;
    assert!(value.session.queued_messages.is_empty());
    let (automation, run) = settled(&client, "daily", AutomationRunStatus::Failed).await;
    assert_eq!(automation.failed_in_a_row, 1);
    assert_eq!(
        run.error.as_deref(),
        Some("workspace routing discovery timed out")
    );
    assert_eq!(runs(&client, "daily").await.len(), 1);
    assert_eq!(flow.fake.starts().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_routing_timeout_without_proof_continues_on_no_model() {
    for scenario in [TIMED_OUT_AFTER_WORK, TIMED_OUT_UNKEPT] {
        for fallbacks in [json!([]), backup()] {
            let (flow, client, _) = codex(&[scenario, CONTINUED], fallbacks.clone()).await;
            let session = run_now(&client, "run-1", "daily")
                .await
                .unwrap()
                .session_id
                .expect("the run's session");
            let value = ran_in(&client, &session, &[TurnState::Failed]).await;
            assert_eq!(value.session.model, MODEL, "{scenario} {fallbacks}");
            assert!(value.session.queued_messages.is_empty());
            let (_, run) = settled(&client, "daily", AutomationRunStatus::Failed).await;
            assert!(run.fallbacks.is_empty(), "{scenario} {fallbacks}: {run:?}");
            assert_eq!(sent(&flow), ["Say hello"]);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clean_routing_timeout_takes_the_configured_fallback() {
    let (flow, client, _) = codex(&[TIMED_OUT, CONTINUED], backup()).await;
    let session = run_now(&client, "run-1", "daily")
        .await
        .unwrap()
        .session_id
        .expect("the run's session");
    let value = ran_in(&client, &session, &[TurnState::Failed, TurnState::Settled]).await;
    assert_eq!(value.session.model, BACKUP);
    let (_, run) = settled(&client, "daily", AutomationRunStatus::Succeeded).await;
    let [fallback] = run.fallbacks.as_slice() else {
        panic!("one fallback: {run:?}");
    };
    assert_eq!(
        (fallback.from.id.as_str(), fallback.to.id.as_str()),
        (MODEL, BACKUP)
    );
    assert_eq!(
        sent(&flow),
        ["Say hello", "Continue from where you left off."]
    );
}
