use std::collections::BTreeMap;

use minicode_client::{CallError, RawRequest, Step};
use minicode_kernel::CommandId;
use minicode_protocol::automations::{
    Automation, AutomationIdParams, AutomationPauseCause, AutomationRun, AutomationRunPath,
    AutomationRunStatus, AutomationStatus, AutomationsRunsList,
};
use minicode_protocol::notifications::{
    Notification, NotificationKind, NotificationsTopic, NotificationsTopicParams,
};
use minicode_protocol::sessions::{
    AgentMessage, Block, HostProject, HostSession, HostSessionSummary, RuntimeMode, SessionsCancel,
    SessionsListEvent, SessionsListParams, SessionsListSnapshot, SessionsListTopic,
};
use minicode_protocol::settings::NotificationCategory;
use serde_json::{Value, json};

use super::targets::{DIRECT, definition, run_now, until, upsert, write_stopped};
use crate::flow::agents::{reached, release};
use crate::flow::{Flow, Follower, command, create, idle, summary, texts};
use crate::support::daemon::TestClient;
use crate::support::fake::Fake;

pub(super) const HELLO: &str = "automations/run-session-hello.jsonl";
pub(super) const REPORT: &str = "automations/any-turn.jsonl";
pub(super) const REPORTS: &str = "automations/report-turns.jsonl";
pub(super) const HELD: &str = "automations/run-session-held.jsonl";
pub(super) const OVERLOADED: &str = "automations/fallback-overloaded.jsonl";
pub(super) const HOLD: &str = "automations.run_session";
pub(super) const UNDELIVERED: (&str, &str) = (
    "MINICODE_TEST_FAULT",
    "automations.run_session.refused,automations.direct.refused",
);

pub(super) struct Target {
    pub flow: Flow,
    pub client: TestClient,
    pub project: HostProject,
    pub session: String,
}

pub(super) async fn target(scenarios: &[&str], env: &[(&str, &str)], enabled: bool) -> Target {
    let flow = Flow::with_forge(Fake::claude(scenarios), env);
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let session = create(&client, "create-target", &project).await;
    let mut daily = definition("daily", "Daily", "Say hello", &project.cwd, &session);
    daily["enabled"] = json!(enabled);
    daily["fallbackModels"] = json!([]);
    upsert(&client, daily).await.unwrap();
    Target {
        flow,
        client,
        project,
        session,
    }
}

pub(super) async fn fire(client: &TestClient, command_id: &str, id: &str) {
    let _ = run_now(client, command_id, id).await;
}

pub(super) async fn spawn_fire(flow: &Flow, id: &str) -> tokio::task::JoinHandle<()> {
    let client = flow.daemon.connect_desktop(None).await;
    let id = id.to_owned();
    tokio::spawn(async move { fire(&client, "run-1", &id).await })
}

pub(super) async fn runs(client: &TestClient, id: &str) -> Vec<AutomationRun> {
    client
        .call::<AutomationsRunsList>(AutomationIdParams {
            app: None,
            id: id.to_owned(),
        })
        .await
        .unwrap()
}

pub(super) async fn settled(
    client: &TestClient,
    id: &str,
    status: AutomationRunStatus,
) -> (Automation, AutomationRun) {
    let automation = until(client, id, |automation| {
        automation.last_run_status == Some(status) && !automation.run_in_progress
    })
    .await;
    let run = runs(client, id).await.into_iter().next().unwrap();
    assert_eq!(run.status, status, "{run:?}");
    (automation, run)
}

pub(super) fn reports(value: &HostSession) -> Vec<AgentMessage> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) => Some(user.agent_messages.clone()),
            _ => None,
        })
        .flatten()
        .filter(|message| message.automation.is_some())
        .collect()
}

pub(super) async fn children(client: &TestClient, project: &HostProject, parent: &str) -> usize {
    let params = SessionsListParams {
        app: None,
        project_id: project.id.clone(),
        accept_unchanged: None,
        filter: None,
        known: None,
    };
    let mut list = client.subscribe::<SessionsListTopic>(params).await.unwrap();
    match list.next().await {
        Step::Snapshot {
            data: SessionsListSnapshot::List(data),
            ..
        } => data
            .iter()
            .filter(|row| row.parent_session_id.as_deref() == Some(parent))
            .count(),
        other => panic!("sessions.list opened with {other:?}"),
    }
}

pub(super) async fn listed_until(
    client: &TestClient,
    project: &HostProject,
    done: impl Fn(&BTreeMap<String, HostSessionSummary>) -> bool,
) -> BTreeMap<String, HostSessionSummary> {
    let params = SessionsListParams {
        app: None,
        project_id: project.id.clone(),
        accept_unchanged: None,
        filter: None,
        known: None,
    };
    let mut list = client.subscribe::<SessionsListTopic>(params).await.unwrap();
    let mut rows = match list.next().await {
        Step::Snapshot {
            data: SessionsListSnapshot::List(data),
            ..
        } => data
            .into_iter()
            .map(|row| (row.id.clone(), row))
            .collect::<BTreeMap<_, _>>(),
        other => panic!("sessions.list opened with {other:?}"),
    };
    while !done(&rows) {
        match list.next().await {
            Step::Event {
                data: SessionsListEvent::Upsert { session },
                ..
            } => {
                rows.insert(session.id.clone(), *session);
            }
            Step::Event {
                data: SessionsListEvent::Remove { session_id },
                ..
            } => {
                rows.remove(&session_id);
            }
            Step::Event { .. } => {}
            other => panic!("sessions.list ended with {other:?}"),
        }
    }
    rows
}

pub(super) async fn alerts(
    client: &TestClient,
    done: impl Fn(&[Notification]) -> bool,
) -> Vec<Notification> {
    let mut topic = client
        .subscribe::<NotificationsTopic>(NotificationsTopicParams::default())
        .await
        .unwrap();
    loop {
        let list = match topic.next().await {
            Step::Snapshot { data, .. } | Step::Event { data, .. } => data,
            other => panic!("notifications ended with {other:?}"),
        };
        if done(&list) {
            return list;
        }
    }
}

pub(super) fn automation_alerts(list: &[Notification]) -> Vec<&Notification> {
    list.iter()
        .filter(|row| row.id.starts_with("automation-"))
        .collect()
}

pub(super) fn followups(flow: &Flow) -> Vec<String> {
    let db = rusqlite::Connection::open(flow.daemon.data("db/host.db")).unwrap();
    db.prepare("SELECT id FROM automation_followups ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

pub(super) async fn session_update(
    client: &TestClient,
    command_id: &str,
    project: &HostProject,
    session: &str,
    archived: bool,
) -> Result<Value, CallError> {
    client
        .request(RawRequest {
            method: "sessions.update".to_owned(),
            params: json!({ "projectId": project.id, "sessionId": session,
                "archived": archived, "stopWorking": archived }),
            command_id: Some(CommandId(command_id.to_owned())),
            env: None,
        })
        .await
}

pub(super) async fn session_delete(
    client: &TestClient,
    command_id: &str,
    project: &HostProject,
    session: &str,
) -> Result<Value, CallError> {
    client
        .request(RawRequest {
            method: "sessions.delete".to_owned(),
            params: json!({ "projectId": project.id, "sessionId": session }),
            command_id: Some(CommandId(command_id.to_owned())),
            env: None,
        })
        .await
}

pub(super) fn fill_history(flow: &Flow, id: &str) {
    write_stopped(
        flow,
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 100), \
         newest AS (SELECT * FROM automation_runs WHERE automation_id = ?1 \
         ORDER BY created_at DESC LIMIT 1) \
         INSERT INTO automation_runs (id, automation_id, created_at, status, run) \
         SELECT 'filler-' || ?1 || '-' || i, automation_id, created_at + i, status, \
         json_set(json_remove(run, '$.sessionId', '$.path'), '$.id', \
         'filler-' || ?1 || '-' || i, '$.createdAt', created_at + i) \
         FROM newest, n",
        &[id],
    );
}

async fn reported(t: &Target) -> HostSession {
    let mut follower = Follower::new(&t.client, &t.session).await;
    follower
        .until("the target took the report", |value| {
            idle(value) && texts(value, "assistant") == ["Done."]
        })
        .await
        .clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn b1_ac1_a_run_session_reports_its_reply_into_its_target_with_full_access() {
    let t = target(&[HELLO, REPORT], &[], true).await;
    run_now(&t.client, "run-1", "daily").await.unwrap();
    let (automation, run) = settled(&t.client, "daily", AutomationRunStatus::Succeeded).await;
    assert_eq!(run.path, Some(AutomationRunPath::RunSession));
    let r = run.session_id.clone().unwrap();
    assert_ne!(r, t.session);
    let row = summary(&t.client, &t.project, &r).await;
    assert_eq!(row.parent_session_id.as_deref(), Some(t.session.as_str()));
    assert_eq!(row.runtime_mode, RuntimeMode::FullAccess);
    assert!(row.attributes.contains_key("module:automations"), "{row:?}");
    assert_eq!(automation.failure, None);
    assert_eq!(automation.status, AutomationStatus::Ok);
    let value = reported(&t).await;
    let [report] = reports(&value).try_into().unwrap();
    assert_eq!(report.body, "Hello.");
    assert_eq!(report.from, r);
    let sender = report.automation.unwrap();
    assert_eq!(
        (sender.id.as_str(), sender.name.as_str()),
        ("daily", "Daily")
    );
    let session = run.session.unwrap();
    assert_eq!(session.session_id, r);
}

#[tokio::test(flavor = "multi_thread")]
async fn b2_an_empty_reply_reports_nothing_to_report() {
    let t = target(
        &["automations/run-session-silent.jsonl", REPORT],
        &[],
        false,
    )
    .await;
    run_now(&t.client, "run-1", "daily").await.unwrap();
    settled(&t.client, "daily", AutomationRunStatus::Succeeded).await;
    let value = reported(&t).await;
    let [report] = reports(&value).try_into().unwrap();
    assert_eq!(report.body, "Finished with nothing to report");
}

#[tokio::test(flavor = "multi_thread")]
async fn b3_n1_a_run_session_that_exhausts_its_fallbacks_fails_quietly_and_alerts() {
    let t = target(&[OVERLOADED], &[], true).await;
    run_now(&t.client, "run-1", "daily").await.unwrap();
    let (automation, run) = settled(&t.client, "daily", AutomationRunStatus::Failed).await;
    assert_eq!(run.path, Some(AutomationRunPath::RunSession));
    let failure = automation.failure.clone().unwrap();
    assert_eq!(failure.run_id, run.id);
    assert!(!failure.undelivered);
    assert_eq!(automation.failed_in_a_row, 1);
    assert_eq!(automation.status, AutomationStatus::Failed);
    let list = alerts(&t.client, |list| !automation_alerts(list).is_empty()).await;
    let [alert] = automation_alerts(&list).try_into().unwrap();
    assert_eq!(alert.id, format!("automation-failed:{}", run.id));
    assert_eq!(alert.kind, NotificationKind::Finished);
    assert_eq!(
        alert.category,
        Some(NotificationCategory::AutomationFinished)
    );
    assert_eq!(alert.title, "Daily");
    assert_eq!(alert.body.as_deref(), Some("Last run failed"));
    assert_eq!(alert.session_id.as_deref(), Some(t.session.as_str()));
    let value = Follower::new(&t.client, &t.session).await.value;
    assert!(reports(&value).is_empty());
    assert_eq!(t.flow.fake.starts().len(), 1, "the target took no turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn b4_a_run_session_cut_off_by_a_restart_is_interrupted() {
    let mut t = target(&[HELD], &[("MINICODE_TEST_PAUSE", HOLD)], false).await;
    run_now(&t.client, "run-1", "daily").await.unwrap();
    reached(&t.flow, HOLD);
    t.flow.daemon.stop();
    t.flow.daemon.restart();
    let client = t.flow.daemon.connect_desktop(None).await;
    let (automation, run) = settled(&client, "daily", AutomationRunStatus::Interrupted).await;
    assert_eq!(run.path, Some(AutomationRunPath::RunSession));
    assert_eq!(automation.failure.unwrap().run_id, run.id);
    assert_eq!(automation.failed_in_a_row, 0);
    let value = Follower::new(&client, &t.session).await.value;
    assert!(reports(&value).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn b5_a_run_session_the_user_stops_is_cancelled_without_a_failure() {
    let t = target(&[HELD], &[("MINICODE_TEST_PAUSE", HOLD)], false).await;
    run_now(&t.client, "run-1", "daily").await.unwrap();
    reached(&t.flow, HOLD);
    let r = runs(&t.client, "daily").await[0]
        .session_id
        .clone()
        .unwrap();
    let client = t.flow.daemon.connect_desktop(None).await;
    let stop = tokio::spawn(async move {
        command::<SessionsCancel>(&client, "stop-r", json!({ "sessionId": r })).await
    });
    release(&t.flow, HOLD);
    stop.await.unwrap().unwrap();
    let (automation, run) = settled(&t.client, "daily", AutomationRunStatus::Cancelled).await;
    assert_eq!(run.path, Some(AutomationRunPath::RunSession));
    assert_eq!(automation.failure, None);
    assert_eq!(automation.failed_in_a_row, 0);
    let value = Follower::new(&t.client, &t.session).await.value;
    assert!(reports(&value).is_empty());
    assert_eq!(t.flow.fake.starts().len(), 1, "the target took no turn");
}

#[tokio::test(flavor = "multi_thread")]
async fn b6_ac9_a_refused_run_session_delivers_directly_under_the_targets_access() {
    let t = target(&["automations/targeted-idle.jsonl"], &[DIRECT], false).await;
    run_now(&t.client, "run-1", "daily").await.unwrap();
    let (automation, run) = settled(&t.client, "daily", AutomationRunStatus::Succeeded).await;
    assert_eq!(run.path, Some(AutomationRunPath::Direct));
    assert_eq!(run.session_id.as_deref(), Some(t.session.as_str()));
    assert_eq!(automation.failure, None);
    let mut follower = Follower::new(&t.client, &t.session).await;
    let value = follower.until("the routine's turn", idle).await;
    let message = value
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::User(user) if !user.agent_messages.is_empty() => Some(user.id.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(run.message_id, Some(message));
    assert_eq!(texts(value, "assistant"), ["Hello."]);
    assert_eq!(value.session.runtime_mode, RuntimeMode::Supervised);
    assert_eq!(children(&t.client, &t.project, &t.session).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn b7_n1_a_refused_direct_delivery_fails_as_undelivered_and_alerts() {
    let t = target(&[], &[UNDELIVERED], false).await;
    fire(&t.client, "run-1", "daily").await;
    let (automation, run) = settled(&t.client, "daily", AutomationRunStatus::Failed).await;
    assert_eq!(run.path, None);
    let failure = automation.failure.unwrap();
    assert!(failure.undelivered);
    assert_eq!(failure.run_id, run.id);
    let list = alerts(&t.client, |list| !automation_alerts(list).is_empty()).await;
    let [alert] = automation_alerts(&list).try_into().unwrap();
    assert_eq!(alert.body.as_deref(), Some("Result not delivered"));
    assert!(t.flow.fake.starts().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn b8_b23_archiving_the_target_while_its_run_session_works_cancels_the_run_as_archived() {
    let t = target(&[HELD], &[("MINICODE_TEST_PAUSE", HOLD)], true).await;
    run_now(&t.client, "run-1", "daily").await.unwrap();
    reached(&t.flow, HOLD);
    let client = t.flow.daemon.connect_desktop(None).await;
    let (project, session) = (t.project.clone(), t.session.clone());
    let archive = tokio::spawn(async move {
        session_update(&client, "archive-t", &project, &session, true).await
    });
    release(&t.flow, HOLD);
    let reply = archive.await.unwrap().unwrap();
    assert_eq!(
        reply["pausedAutomations"],
        json!([{ "id": "daily", "name": "Daily" }])
    );
    let (automation, run) = settled(&t.client, "daily", AutomationRunStatus::Cancelled).await;
    assert_eq!(run.path, Some(AutomationRunPath::RunSession));
    assert_eq!(run.error.as_deref(), Some("Its session was archived."));
    assert_eq!(automation.failure, None);
    assert!(!automation.definition.enabled);
    assert_eq!(
        automation.pause_cause,
        Some(AutomationPauseCause::TargetLost)
    );
    let value = Follower::new(&t.client, &t.session).await.value;
    assert!(reports(&value).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn b23_deleting_the_target_while_its_run_session_works_cancels_the_run_as_deleted() {
    let t = target(&[HELD], &[("MINICODE_TEST_PAUSE", HOLD)], true).await;
    run_now(&t.client, "run-1", "daily").await.unwrap();
    reached(&t.flow, HOLD);
    let client = t.flow.daemon.connect_desktop(None).await;
    let (project, session) = (t.project.clone(), t.session.clone());
    let delete =
        tokio::spawn(async move { session_delete(&client, "delete-t", &project, &session).await });
    release(&t.flow, HOLD);
    delete.await.unwrap().unwrap();
    let (automation, run) = settled(&t.client, "daily", AutomationRunStatus::Cancelled).await;
    assert_eq!(run.path, Some(AutomationRunPath::RunSession));
    assert_eq!(run.error.as_deref(), Some("Its session was deleted."));
    assert_eq!(automation.failure, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn l1_a_delete_that_does_not_commit_ends_the_run_whose_turn_it_stopped() {
    let refused = ("MINICODE_TEST_FAULT", "sessions.delete.commit_refused");
    let t = target(&[HELD], &[("MINICODE_TEST_PAUSE", HOLD), refused], true).await;
    run_now(&t.client, "run-1", "daily").await.unwrap();
    reached(&t.flow, HOLD);
    let client = t.flow.daemon.connect_desktop(None).await;
    let (project, session) = (t.project.clone(), t.session.clone());
    let delete =
        tokio::spawn(async move { session_delete(&client, "delete-t", &project, &session).await });
    release(&t.flow, HOLD);
    assert!(
        delete.await.unwrap().is_err(),
        "the deletion did not commit"
    );
    let (automation, run) = settled(&t.client, "daily", AutomationRunStatus::Cancelled).await;
    assert_eq!(run.path, Some(AutomationRunPath::RunSession));
    assert!(!automation.run_in_progress);
    assert!(
        automation.definition.enabled,
        "nothing committed pauses nothing"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn b21_a_run_cut_off_by_a_restart_shows_a_failure_but_neither_counts_nor_resets() {
    let mut t = target(&[OVERLOADED, HELD], &[("MINICODE_TEST_PAUSE", HOLD)], false).await;
    run_now(&t.client, "run-1", "daily").await.unwrap();
    let (failed, _) = settled(&t.client, "daily", AutomationRunStatus::Failed).await;
    assert_eq!(failed.failed_in_a_row, 1);
    run_now(&t.client, "run-2", "daily").await.unwrap();
    reached(&t.flow, HOLD);
    t.flow.daemon.stop();
    t.flow.daemon.restart();
    let client = t.flow.daemon.connect_desktop(None).await;
    let (automation, run) = settled(&client, "daily", AutomationRunStatus::Interrupted).await;
    assert_eq!(automation.failure.unwrap().run_id, run.id);
    assert_eq!(automation.failed_in_a_row, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn b22_a_run_session_no_run_refers_to_is_removed_when_the_daemon_starts() {
    let mut t = target(&[], &[], false).await;
    let orphan = create(&t.client, "create-orphan", &t.project).await;
    t.flow.daemon.stop();
    write_stopped(
        &t.flow,
        "INSERT INTO session_attributes (session_id, namespace, key, kind, value) \
         VALUES (?1, 'module:automations', 'run.automation_id', 'string', 'daily')",
        &[&orphan],
    );
    t.flow.daemon.restart();
    let client = t.flow.daemon.connect_desktop(None).await;
    until(&client, "daily", |_| true).await;
    let rows = listed_until(&client, &t.project, |rows| !rows.contains_key(&orphan)).await;
    assert!(rows.contains_key(&t.session), "the target stays");
}

#[tokio::test(flavor = "multi_thread")]
async fn b9_a_target_lost_before_the_launch_cancels_the_run_and_says_why() {
    const PREPARE: &str = "automations.launch.before_prepare";
    let t = target(&[], &[("MINICODE_TEST_PAUSE", PREPARE)], true).await;
    let fired = spawn_fire(&t.flow, "daily").await;
    reached(&t.flow, PREPARE);
    session_delete(&t.client, "delete-t", &t.project, &t.session)
        .await
        .unwrap();
    release(&t.flow, PREPARE);
    fired.await.unwrap();
    let (automation, run) = settled(&t.client, "daily", AutomationRunStatus::Cancelled).await;
    assert_eq!(run.error.as_deref(), Some("Its session was deleted."));
    assert_eq!(run.path, None);
    assert_eq!(automation.failure, None);
    assert!(t.flow.fake.starts().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn b12_ac1_a_new_chat_run_succeeds_on_its_own_session_with_full_access() {
    let flow = Flow::start(&[HELLO]);
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let mut chat = definition("chat", "Chat", "Say hello", &project.cwd, "");
    chat.as_object_mut().unwrap().remove("targetSessionId");
    upsert(&client, chat).await.unwrap();
    run_now(&client, "run-1", "chat").await.unwrap();
    let (automation, run) = settled(&client, "chat", AutomationRunStatus::Succeeded).await;
    assert_eq!(run.path, Some(AutomationRunPath::NewSession));
    let row = summary(&client, &project, run.session_id.as_deref().unwrap()).await;
    assert_eq!(row.parent_session_id, None);
    assert_eq!(row.runtime_mode, RuntimeMode::FullAccess);
    assert_eq!(automation.failure, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn b13_a_new_chat_whose_turn_fails_records_the_failure_without_a_second_alert() {
    let flow = Flow::start(&[OVERLOADED]);
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let mut chat = definition("chat", "Chat", "Say hello", &project.cwd, "");
    chat.as_object_mut().unwrap().remove("targetSessionId");
    chat["fallbackModels"] = json!([]);
    upsert(&client, chat).await.unwrap();
    run_now(&client, "run-1", "chat").await.unwrap();
    let (automation, run) = settled(&client, "chat", AutomationRunStatus::Failed).await;
    assert_eq!(run.path, Some(AutomationRunPath::NewSession));
    assert_eq!(automation.failure.unwrap().run_id, run.id);
    assert!(followups(&flow).is_empty());
    let list = alerts(&client, |list| {
        list.iter()
            .any(|row| row.kind == NotificationKind::Finished)
    })
    .await;
    assert!(automation_alerts(&list).is_empty(), "{list:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn b14_n3_the_third_failure_in_a_row_pauses_with_one_alert_for_the_pause() {
    let t = target(&[], &[UNDELIVERED], true).await;
    let mut ids = Vec::new();
    for n in 1..=3 {
        fire(&t.client, &format!("run-{n}"), "daily").await;
        let automation = until(&t.client, "daily", |automation| {
            automation.failed_in_a_row == n && !automation.run_in_progress
        })
        .await;
        ids.push(automation.failure.unwrap().run_id);
    }
    let automation = until(&t.client, "daily", |_| true).await;
    assert!(!automation.definition.enabled);
    assert_eq!(automation.next_run_at, None);
    assert_eq!(
        automation.pause_cause,
        Some(AutomationPauseCause::RepeatedFailures)
    );
    assert_eq!(automation.status, AutomationStatus::Paused);
    let list = alerts(&t.client, |list| automation_alerts(list).len() == 3).await;
    let mut alerted: Vec<String> = automation_alerts(&list)
        .iter()
        .map(|row| row.id.clone())
        .collect();
    alerted.sort();
    let paused = alerted
        .iter()
        .find(|id| id.starts_with("automation-paused:daily:"))
        .cloned()
        .unwrap();
    assert!(!alerted.contains(&format!("automation-failed:{}", ids[2])));
    assert!(alerted.contains(&format!("automation-failed:{}", ids[0])));
    assert!(alerted.contains(&format!("automation-failed:{}", ids[1])));
    let pause = list.iter().find(|row| row.id == paused).unwrap();
    assert_eq!(pause.body.as_deref(), Some("Paused after 3 failed runs"));
    fire(&t.client, "run-4", "daily").await;
    until(&t.client, "daily", |automation| {
        automation.failed_in_a_row == 4 && !automation.run_in_progress
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn b15_a_lost_create_reply_recovers_the_run_session_and_never_also_delivers_directly() {
    let lost = ("MINICODE_TEST_FAULT", "automations.run_session.reply_lost");
    let t = target(&[HELLO, REPORT], &[lost], false).await;
    run_now(&t.client, "run-1", "daily").await.unwrap();
    let (_, run) = settled(&t.client, "daily", AutomationRunStatus::Succeeded).await;
    assert_eq!(run.path, Some(AutomationRunPath::RunSession));
    let value = reported(&t).await;
    assert_eq!(reports(&value).len(), 1);
    assert_eq!(texts(&value, "user").len(), 1, "no direct delivery");
    assert_eq!(children(&t.client, &t.project, &t.session).await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn b15_an_unrecovered_create_fails_the_run_without_direct_delivery() {
    let lost = (
        "MINICODE_TEST_FAULT",
        "automations.run_session.reply_lost,automations.run_session.unrecovered",
    );
    let t = target(&[], &[lost], false).await;
    fire(&t.client, "run-1", "daily").await;
    let (automation, run) = settled(&t.client, "daily", AutomationRunStatus::Failed).await;
    assert_ne!(run.path, Some(AutomationRunPath::Direct));
    assert_eq!(automation.failure.unwrap().run_id, run.id);
    let value = Follower::new(&t.client, &t.session).await.value;
    assert!(texts(&value, "user").is_empty(), "no direct delivery");
    assert!(t.flow.fake.starts().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn b16_a_report_cut_off_by_a_crash_reaches_the_target_once() {
    const LAUNCH: &str = "automations.held_launch";
    let mut t = target(
        &[HELLO, "automations/targeted-held-launch.jsonl", REPORT],
        &[("MINICODE_TEST_PAUSE", LAUNCH)],
        false,
    )
    .await;
    run_now(&t.client, "run-1", "daily").await.unwrap();
    reached(&t.flow, LAUNCH);
    t.flow.daemon.kill9();
    t.flow.daemon.restart();
    let client = t.flow.daemon.connect_desktop(None).await;
    let mut follower = Follower::new(&client, &t.session).await;
    let value = follower
        .until("the target took the report", |value| {
            idle(value) && texts(value, "assistant") == ["Done."]
        })
        .await
        .clone();
    let [report] = reports(&value).try_into().unwrap();
    assert_eq!(report.body, "Hello.");
    let (_, run) = settled(&client, "daily", AutomationRunStatus::Succeeded).await;
    assert_eq!(runs(&client, "daily").await.len(), 1);
    assert_eq!(run.path, Some(AutomationRunPath::RunSession));
}

#[tokio::test(flavor = "multi_thread")]
async fn b18_a_run_leaving_history_deletes_its_run_session_but_not_a_new_chat() {
    let mut t = target(&[HELLO, REPORT, HELLO, HELLO, REPORT, HELLO], &[], false).await;
    let mut chat = definition("chat", "Chat", "Say hello", &t.project.cwd, "");
    chat.as_object_mut().unwrap().remove("targetSessionId");
    upsert(&t.client, chat).await.unwrap();
    run_now(&t.client, "run-daily-1", "daily").await.unwrap();
    let (_, first) = settled(&t.client, "daily", AutomationRunStatus::Succeeded).await;
    reported(&t).await;
    run_now(&t.client, "run-chat-1", "chat").await.unwrap();
    let (_, chat_run) = settled(&t.client, "chat", AutomationRunStatus::Succeeded).await;
    let (r, n) = (first.session_id.unwrap(), chat_run.session_id.unwrap());
    t.flow.daemon.stop();
    for id in ["daily", "chat"] {
        fill_history(&t.flow, id);
    }
    t.flow.daemon.restart();
    let client = t.flow.daemon.connect_desktop(None).await;
    let mut follower = Follower::new(&client, &t.session).await;
    run_now(&client, "run-daily-2", "daily").await.unwrap();
    follower
        .until("the target took the second report", |value| {
            idle(value) && texts(value, "assistant").len() == 2
        })
        .await;
    run_now(&client, "run-chat-2", "chat").await.unwrap();
    until(&client, "chat", |automation| {
        !automation.run_in_progress && automation.last_run_at > Some(chat_run.created_at + 100)
    })
    .await;
    let history = runs(&client, "daily").await;
    assert_eq!(history.len(), 100);
    assert!(history.iter().all(|run| run.id != first.id));
    let listed = listed_until(&client, &t.project, |rows| !rows.contains_key(&r)).await;
    assert!(listed.contains_key(&n), "the new chat stays");
    let below = listed
        .values()
        .filter(|row| row.parent_session_id.as_deref() == Some(t.session.as_str()))
        .count();
    assert_eq!(below, 1, "only the newest run session stays");
}
