use minicode_client::{CallError, RawRequest, Step};
use minicode_kernel::error::BackendError;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::automations::{
    AutomationIdParams, AutomationsDelete, AutomationsRunNow, AutomationsRunsList,
    AutomationsTopic, AutomationsTopicParams, AutomationsUpsert, RemindersClear,
    RemindersClearParams, RemindersList, RemindersListParams, RemindersSet, RemindersSetParams,
};
use minicode_protocol::{AppId, Method};
use serde_json::{Value, json};

use crate::flow::{Flow, Follower, command, create, idle, send};
use crate::support::daemon::TestClient;

const MINIBOT: AppId = AppId::new("minibot");
const DUE_AT: i64 = 4_000_000_000_000;

fn refused<T: std::fmt::Debug>(answer: Result<T, CallError>) -> BackendError {
    match answer {
        Err(CallError::Server(error)) => error,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn id(id: &str) -> AutomationIdParams {
    AutomationIdParams {
        app: None,
        id: id.to_owned(),
    }
}

async fn upsert(client: &TestClient, cwd: &str) -> Result<Value, CallError> {
    let automation = json!({
        "id": "daily", "name": "Daily", "prompt": "Say hello", "harness": "claude",
        "model": "claude:sonnet-5", "cwd": cwd, "workspaceMode": "current",
        "runtimeMode": "supervised", "scheduleKind": "hourly", "minute": 0, "time": "09:00",
        "dayOfWeek": 1, "missedRunGraceMinutes": 0, "enabled": false,
        "triggers": [{ "id": "hourly", "kind": "time", "scheduleKind": "hourly", "minute": 0,
            "time": "09:00", "dayOfWeek": 1 }]
    });
    client
        .request(RawRequest {
            method: AutomationsUpsert::NAME.to_owned(),
            params: json!({ "automation": automation }),
            command_id: None,
            env: None,
        })
        .await
}

async fn listed(client: &TestClient) -> Vec<String> {
    let mut topic = client
        .subscribe::<AutomationsTopic>(AutomationsTopicParams::default())
        .await
        .unwrap();
    let Step::Snapshot { data, .. } = topic.next().await else {
        panic!("expected the automations snapshot");
    };
    data.into_iter()
        .map(|automation| automation.definition.id)
        .collect()
}

async fn reminders(client: &TestClient) -> Vec<String> {
    client
        .call::<RemindersList>(RemindersListParams::default())
        .await
        .unwrap()
        .into_iter()
        .map(|reminder| reminder.session_id)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn another_apps_automations_and_reminders_are_not_found() {
    let flow = Flow::start(&["flow/turn.jsonl"]);
    let minicode = flow.daemon.connect().await;
    let project = flow.open_project(&minicode).await;
    upsert(&minicode, &project.cwd).await.unwrap();
    let session = create(&minicode, "create-1", &project).await;
    let mut follower = Follower::new(&minicode, &session).await;
    send(&minicode, "send-1", &session, "Say hello")
        .await
        .unwrap();
    follower.until("the turn settles", idle).await;
    let set = |app| RemindersSetParams {
        app,
        session_id: session.clone(),
        due_at: DUE_AT,
    };
    minicode.call::<RemindersSet>(set(None)).await.unwrap();

    let minibot = flow.daemon.connect_app(MINIBOT).await;
    assert!(listed(&minibot).await.is_empty());
    assert!(reminders(&minibot).await.is_empty());
    let foreign =
        refused(command::<AutomationsRunNow>(&minibot, "run-1", json!({ "id": "daily" })).await);
    let absent =
        refused(command::<AutomationsRunNow>(&minibot, "run-2", json!({ "id": "gone" })).await);
    assert_eq!(foreign.code, ErrorCode::NotFound);
    assert_eq!(foreign.reason.as_deref(), Some("automation_not_found"));
    assert_eq!(foreign.message.replace("daily", "gone"), absent.message);
    assert_eq!(
        refused(upsert(&minibot, &project.cwd).await).code,
        ErrorCode::NotFound
    );
    let runs = minibot
        .call::<AutomationsRunsList>(id("daily"))
        .await
        .unwrap();
    assert!(runs.is_empty(), "{runs:?}");
    minibot
        .call::<AutomationsDelete>(id("daily"))
        .await
        .unwrap();
    let foreign_set = refused(minibot.call::<RemindersSet>(set(None)).await);
    assert_eq!(
        foreign_set.code,
        ErrorCode::BadRequest,
        "{}",
        foreign_set.message
    );
    minibot
        .call::<RemindersClear>(RemindersClearParams {
            app: None,
            session_id: session.clone(),
            expected_due_at: None,
        })
        .await
        .unwrap();

    assert_eq!(listed(&minicode).await, ["daily"]);
    assert_eq!(reminders(&minicode).await, [session.as_str()]);
    let mismatch = refused(minicode.call::<RemindersSet>(set(Some(MINIBOT))).await);
    assert_eq!(mismatch.code, ErrorCode::Forbidden);
}
