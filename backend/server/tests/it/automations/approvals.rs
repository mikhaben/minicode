use minicode_client::Step;
use minicode_protocol::agent::{AgentsWatching, AgentsWatchingParams, WatchRelation};
use minicode_protocol::automations::{AutomationRunPath, AutomationRunStatus};
use minicode_protocol::sessions::{HostSession, RuntimeMode, SessionsApprove};
use serde_json::{Value, json};

use super::delivery::{REPORTS, reports, runs, settled, target};
use super::targets::{definition, run_now, upsert};
use crate::flow::{Flow, Follower, command, idle, summary};
use crate::support::daemon::TestClient;
use crate::support::pending_approval;

const APPROVAL: &str = "automations/run-session-approval.jsonl";

fn supervised(mut automation: Value) -> Value {
    automation["runtimeMode"] = json!("supervised");
    automation["fallbackModels"] = json!([]);
    automation
}

async fn child_waiting_in(client: &TestClient, parent: &str) -> String {
    let mut topic = client
        .subscribe::<AgentsWatching>(AgentsWatchingParams {
            session_id: parent.to_owned(),
            app: None,
        })
        .await
        .unwrap();
    loop {
        let list = match topic.next().await {
            Step::Snapshot { data, .. } | Step::Event { data, .. } => data,
            other => panic!("expected the watched sessions, got {other:?}"),
        };
        let waiting = list.sessions.into_iter().find(|entry| {
            entry.relation == WatchRelation::Child
                && entry.row.as_ref().is_some_and(|row| row.needs_input)
        });
        if let Some(entry) = waiting {
            return entry.session_id;
        }
    }
}

async fn approve(client: &TestClient, session: &str) -> HostSession {
    let mut follower = Follower::new(client, session).await;
    let waiting = follower
        .until("the run's approval", |value| {
            pending_approval(value).is_some()
        })
        .await
        .clone();
    let answer = json!({ "sessionId": session, "runId": waiting.run_id.clone().unwrap(),
        "requestId": pending_approval(&waiting).unwrap(), "decision": "allow" });
    command::<SessionsApprove>(client, "approve-run", answer)
        .await
        .unwrap();
    follower.until("the run went on", idle).await.clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn ac6_ac8_a_supervised_run_session_waits_on_an_approval_its_target_shows() {
    let t = target(&[APPROVAL, REPORTS], &[], false).await;
    let daily = definition("daily", "Daily", "Say hello", &t.project.cwd, &t.session);
    upsert(&t.client, supervised(daily)).await.unwrap();
    run_now(&t.client, "run-1", "daily").await.unwrap();

    let r = child_waiting_in(&t.client, &t.session).await;
    let row = summary(&t.client, &t.project, &r).await;
    assert_eq!(row.parent_session_id.as_deref(), Some(t.session.as_str()));
    assert_eq!(row.runtime_mode, RuntimeMode::Supervised);
    let [run] = runs(&t.client, "daily").await.try_into().unwrap();
    assert_eq!(run.status, AutomationRunStatus::Running, "{run:?}");
    assert_eq!(run.session_id.as_deref(), Some(r.as_str()));

    let answered = approve(&t.client, &r).await;
    assert_eq!(pending_approval(&answered), None);
    let (_, run) = settled(&t.client, "daily", AutomationRunStatus::Succeeded).await;
    assert_eq!(run.path, Some(AutomationRunPath::RunSession));
    let mut follower = Follower::new(&t.client, &t.session).await;
    let value = follower
        .until("the run's report", |value| !reports(value).is_empty())
        .await;
    let [report] = reports(value).try_into().unwrap();
    assert_eq!(
        (report.body.as_str(), report.from.as_str()),
        ("Hello.", r.as_str())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn ac7_a_supervised_new_chat_run_waits_on_its_approval_in_that_chat() {
    let flow = Flow::start(&[APPROVAL]);
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let mut chat = supervised(definition("chat", "Chat", "Say hello", &project.cwd, ""));
    chat.as_object_mut().unwrap().remove("targetSessionId");
    upsert(&client, chat).await.unwrap();
    run_now(&client, "run-1", "chat").await.unwrap();

    let [run] = runs(&client, "chat").await.try_into().unwrap();
    assert_eq!(run.status, AutomationRunStatus::Running, "{run:?}");
    let session = run.session_id.unwrap();
    let row = summary(&client, &project, &session).await;
    assert_eq!(row.parent_session_id, None);
    assert_eq!(row.runtime_mode, RuntimeMode::Supervised);
    approve(&client, &session).await;
    let (_, run) = settled(&client, "chat", AutomationRunStatus::Succeeded).await;
    assert_eq!(run.path, Some(AutomationRunPath::NewSession));
}
