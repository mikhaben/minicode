use minicode_client::{RawRequest, Step};
use minicode_protocol::automations::{AutomationsRunNow, AutomationsUpsert};
use minicode_protocol::history::{
    FoldersState, FoldersTopic, FoldersTopicParams, FoldersUpsert, FoldersUpsertParams,
};
use minicode_protocol::{AppId, Method};
use serde_json::json;

use crate::flow::{Flow, command};
use crate::support::daemon::{TestClient, TestSubscription};
use crate::support::folder;

#[tokio::test(flavor = "multi_thread")]
async fn a_launched_session_joins_the_automations_folder() {
    let flow = Flow::start(&["flow/turn.jsonl"]);
    let client = flow.daemon.connect_desktop(None).await;
    joins_the_folder(&flow, &client).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn another_apps_run_joins_its_own_apps_folder() {
    let flow = Flow::start(&["flow/turn.jsonl"]);
    let client = flow.daemon.connect_app(AppId::new("minibot")).await;
    joins_the_folder(&flow, &client).await;
}

async fn joins_the_folder(flow: &Flow, client: &TestClient) {
    let project = flow.open_project(client).await;
    client
        .call::<FoldersUpsert>(FoldersUpsertParams {
            app: None,
            folder: folder("runs", &project, 0, &["blank-tab"]),
        })
        .await
        .unwrap();
    let mut folders = client
        .subscribe::<FoldersTopic>(FoldersTopicParams {
            app: None,
            project_id: project.id.clone(),
        })
        .await
        .unwrap();
    let first = next(&mut folders).await;
    assert_eq!(first.folders[0].session_ids, ["blank-tab"], "{first:?}");
    let automation = json!({
        "id": "daily", "name": "Daily", "prompt": "Say hello", "harness": "claude",
        "model": "claude:sonnet-5", "cwd": project.cwd, "workspaceMode": "current",
        "runtimeMode": "supervised", "sessionFolderId": "runs", "scheduleKind": "hourly",
        "minute": 0, "time": "09:00", "dayOfWeek": 1, "missedRunGraceMinutes": 0,
        "enabled": false,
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
        .unwrap();
    let run = command::<AutomationsRunNow>(client, "run-1", json!({ "id": "daily" }))
        .await
        .unwrap();
    let session = run.session_id.expect("the run's session");
    let joined = next(&mut folders).await;
    assert_eq!(joined.folders[0].id, "runs");
    assert!(
        joined.folders[0].session_ids.contains(&session),
        "{joined:?}"
    );
}

async fn next(topic: &mut TestSubscription<FoldersTopic>) -> FoldersState {
    match topic.next().await {
        Step::Snapshot { data, .. } | Step::Event { data, .. } => data,
        other => panic!("the folders topic sent {other:?}"),
    }
}
