use minicode_client::Step;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::automations::{
    Automation, AutomationIdParams, AutomationIssue, AutomationIssueKind, AutomationRunStatus,
    AutomationStatus, AutomationsDelete, AutomationsDismissFailure,
    AutomationsDismissFailureParams, AutomationsMarkIssueSeen, AutomationsMarkIssueSeenParams,
    AutomationsTopic, AutomationsTopicParams,
};
use serde_json::{Value, json};

use super::delivery::{
    HELD, HELLO, HOLD, OVERLOADED, UNDELIVERED, fire, session_delete, session_update, settled,
    target,
};
use super::targets::{definition, refused, run_now, until, upsert};
use crate::flow::agents::{reached, release};
use crate::flow::{create, summary};
use crate::support::daemon::TestClient;

async fn mark_seen(client: &TestClient, id: &str, at: i64) {
    client
        .call::<AutomationsMarkIssueSeen>(AutomationsMarkIssueSeenParams {
            id: id.to_owned(),
            at,
            app: None,
        })
        .await
        .unwrap();
}

async fn issue(client: &TestClient, id: &str) -> Option<AutomationIssue> {
    until(client, id, |_| true).await.issue
}

async fn listed(client: &TestClient) -> Vec<Automation> {
    let mut topic = client
        .subscribe::<AutomationsTopic>(AutomationsTopicParams::default())
        .await
        .unwrap();
    match topic.next().await {
        Step::Snapshot { data, .. } => data,
        other => panic!("automations opened with {other:?}"),
    }
}

fn enabled(mut automation: Value) -> Value {
    automation["enabled"] = json!(true);
    automation["fallbackModels"] = json!([]);
    automation
}

fn new_chat(id: &str, cwd: &str) -> Value {
    let mut chat = enabled(definition(id, "Chat", "Say hello", cwd, ""));
    chat.as_object_mut().unwrap().remove("targetSessionId");
    chat
}

#[tokio::test(flavor = "multi_thread")]
async fn at1_at4_at6_at7_a_failure_is_unseen_until_marked_and_a_newer_one_shows_again() {
    let mut t = target(&[], &[UNDELIVERED], true).await;
    fire(&t.client, "run-1", "daily").await;
    let (failed, _) = settled(&t.client, "daily", AutomationRunStatus::Failed).await;
    let first = failed.issue.unwrap();
    assert_eq!(first.kind, AutomationIssueKind::Failure);
    assert_eq!(first.at, failed.failure.unwrap().at);
    assert!(first.unseen);

    let missing = AutomationsMarkIssueSeenParams {
        id: "missing".to_owned(),
        at: first.at,
        app: None,
    };
    let error = refused(t.client.call::<AutomationsMarkIssueSeen>(missing).await);
    assert_eq!(error.code, ErrorCode::NotFound);

    let window = t.flow.daemon.connect_desktop(None).await;
    mark_seen(&t.client, "daily", first.at).await;
    let seen = until(&window, "daily", |automation| {
        automation.issue.is_some_and(|issue| !issue.unseen)
    })
    .await;
    assert_eq!(seen.status, AutomationStatus::Failed);
    assert!(seen.failure.is_some());

    drop((window, t.client));
    t.flow.daemon.stop();
    t.flow.daemon.restart();
    let client = t.flow.daemon.connect_desktop(None).await;
    assert_eq!(
        issue(&client, "daily").await,
        Some(AutomationIssue {
            unseen: false,
            ..first
        })
    );

    fire(&client, "run-2", "daily").await;
    let failed = until(&client, "daily", |automation| {
        automation.failed_in_a_row == 2 && !automation.run_in_progress
    })
    .await;
    let second = failed.issue.unwrap();
    assert!(second.unseen && second.at > first.at, "{second:?}");
    mark_seen(&client, "daily", first.at).await;
    assert!(issue(&client, "daily").await.unwrap().unseen);
}

#[tokio::test(flavor = "multi_thread")]
async fn at2_at3_a_lost_target_is_unseen_and_newer_than_an_earlier_failure() {
    let t = target(&[], &[UNDELIVERED], true).await;
    fire(&t.client, "run-1", "daily").await;
    let (failed, _) = settled(&t.client, "daily", AutomationRunStatus::Failed).await;
    let failure = failed.issue.unwrap();

    let second = create(&t.client, "create-second", &t.project).await;
    let other = enabled(definition(
        "other",
        "Other",
        "Say hello",
        &t.project.cwd,
        &second,
    ));
    upsert(&t.client, other).await.unwrap();
    session_update(&t.client, "archive-second", &t.project, &second, true)
        .await
        .unwrap();
    let archived = until(&t.client, "other", |automation| {
        automation.status == AutomationStatus::BrokenArchived
    })
    .await;
    let lost = archived.issue.unwrap();
    assert_eq!(lost.kind, AutomationIssueKind::LostTarget);
    assert!(lost.unseen);
    assert!(lost.at > failure.at, "{lost:?} {failure:?}");
    let row = summary(&t.client, &t.project, &second).await;
    assert_eq!(row.archived_at, Some(lost.at));

    mark_seen(&t.client, "other", lost.at).await;
    until(&t.client, "other", |automation| {
        automation.issue.is_some_and(|issue| !issue.unseen)
    })
    .await;
    assert_eq!(issue(&t.client, "daily").await, Some(failure));

    session_update(&t.client, "unarchive-second", &t.project, &second, false)
        .await
        .unwrap();
    session_delete(&t.client, "delete-second", &t.project, &second)
        .await
        .unwrap();
    let deleted = until(&t.client, "other", |automation| {
        automation.status == AutomationStatus::BrokenDeleted
    })
    .await;
    let gone = deleted.issue.unwrap();
    assert_eq!(gone.kind, AutomationIssueKind::LostTarget);
    assert!(gone.unseen && gone.at > lost.at, "{gone:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn at5_an_issue_resolved_anywhere_leaves_without_being_seen() {
    let t = target(&[OVERLOADED, OVERLOADED, HELLO], &[], true).await;
    upsert(&t.client, new_chat("chat", &t.project.cwd))
        .await
        .unwrap();
    run_now(&t.client, "run-1", "chat").await.unwrap();
    let (failed, run) = settled(&t.client, "chat", AutomationRunStatus::Failed).await;
    assert!(failed.issue.unwrap().unseen);
    t.client
        .call::<AutomationsDismissFailure>(AutomationsDismissFailureParams {
            id: "chat".to_owned(),
            run_id: run.id,
            app: None,
        })
        .await
        .unwrap();
    let dismissed = until(&t.client, "chat", |automation| automation.failure.is_none()).await;
    assert_eq!(dismissed.issue, None);

    run_now(&t.client, "run-2", "chat").await.unwrap();
    let (failed, _) = settled(&t.client, "chat", AutomationRunStatus::Failed).await;
    assert!(failed.issue.is_some());
    run_now(&t.client, "run-3", "chat").await.unwrap();
    let (succeeded, _) = settled(&t.client, "chat", AutomationRunStatus::Succeeded).await;
    assert_eq!(succeeded.issue, None);

    session_update(&t.client, "archive-t", &t.project, &t.session, true)
        .await
        .unwrap();
    let lost = until(&t.client, "daily", |automation| automation.issue.is_some()).await;
    assert_eq!(lost.status, AutomationStatus::BrokenArchived);
    session_update(&t.client, "unarchive-t", &t.project, &t.session, false)
        .await
        .unwrap();
    let resume = enabled(definition(
        "daily",
        "Daily",
        "Say hello",
        &t.project.cwd,
        &t.session,
    ));
    let resumed: Automation =
        serde_json::from_value(upsert(&t.client, resume).await.unwrap()).unwrap();
    assert_eq!(resumed.status, AutomationStatus::Ok);
    assert_eq!(resumed.issue, None);

    session_update(&t.client, "archive-t-again", &t.project, &t.session, true)
        .await
        .unwrap();
    until(&t.client, "daily", |automation| automation.issue.is_some()).await;
    let retargeted: Automation = serde_json::from_value(
        upsert(&t.client, new_chat("daily", &t.project.cwd))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(retargeted.issue, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn at8_a_deleted_automation_takes_its_issue_with_it() {
    let t = target(&[], &[UNDELIVERED], true).await;
    fire(&t.client, "run-1", "daily").await;
    let (failed, _) = settled(&t.client, "daily", AutomationRunStatus::Failed).await;
    assert!(failed.issue.unwrap().unseen);
    t.client
        .call::<AutomationsDelete>(AutomationIdParams {
            id: "daily".to_owned(),
            app: None,
        })
        .await
        .unwrap();
    assert!(listed(&t.client).await.is_empty());
    let again = definition("daily", "Daily", "Say hello", &t.project.cwd, &t.session);
    let saved: Automation =
        serde_json::from_value(upsert(&t.client, again).await.unwrap()).unwrap();
    assert_eq!(saved.failure, None);
    assert_eq!(saved.issue, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn at9_paused_running_and_healthy_automations_have_no_issue() {
    let t = target(&[HELD], &[("MINICODE_TEST_PAUSE", HOLD)], true).await;
    let healthy = until(&t.client, "daily", |_| true).await;
    assert_eq!(healthy.status, AutomationStatus::Ok);
    assert_eq!(healthy.issue, None, "A8");

    let mut on_event = enabled(definition(
        "events",
        "Events",
        "Review",
        &t.project.cwd,
        &t.session,
    ));
    on_event["triggers"] = json!([{ "id": "work", "kind": "github", "event": "issue_opened" }]);
    let saved: Automation =
        serde_json::from_value(upsert(&t.client, on_event).await.unwrap()).unwrap();
    assert_eq!(saved.issue, None, "A9");
    let off = definition("off", "Off", "Say hello", &t.project.cwd, &t.session);
    let saved: Automation = serde_json::from_value(upsert(&t.client, off).await.unwrap()).unwrap();
    assert_eq!(saved.status, AutomationStatus::Paused);
    assert_eq!(saved.issue, None, "A5");

    session_update(&t.client, "archive-t", &t.project, &t.session, true)
        .await
        .unwrap();
    until(&t.client, "daily", |automation| automation.issue.is_some()).await;
    session_update(&t.client, "unarchive-t", &t.project, &t.session, false)
        .await
        .unwrap();
    let live_again = until(&t.client, "daily", |automation| {
        automation.status == AutomationStatus::Paused
    })
    .await;
    assert_eq!(live_again.issue, None, "A4");

    let resume = enabled(definition(
        "daily",
        "Daily",
        "Say hello",
        &t.project.cwd,
        &t.session,
    ));
    upsert(&t.client, resume).await.unwrap();
    run_now(&t.client, "run-1", "daily").await.unwrap();
    reached(&t.flow, HOLD);
    let running = until(&t.client, "daily", |automation| automation.run_in_progress).await;
    assert_eq!(running.status, AutomationStatus::Running);
    assert_eq!(running.issue, None, "A6");
    release(&t.flow, HOLD);
}
