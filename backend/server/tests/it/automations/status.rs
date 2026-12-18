use std::collections::BTreeMap;

use minicode_kernel::error::ErrorCode;
use minicode_protocol::automations::{
    Automation, AutomationPauseCause, AutomationRun, AutomationRunPath, AutomationRunStatus,
    AutomationStatus, AutomationTargetState, AutomationsDismissFailure,
    AutomationsDismissFailureParams, AutomationsGrant, AutomationsGrantParams, AutomationsLinks,
    AutomationsLinksParams,
};
use minicode_protocol::sessions::{Actor, HostProject, SessionsCreate};
use minicode_protocol::settings::{SettingKey, SettingsSet, SettingsSetParams};
use serde_json::{Value, json};

use super::delivery::{
    HELD, HELLO, HOLD, REPORT, REPORTS, UNDELIVERED, alerts, automation_alerts, fire, followups,
    listed_until, runs, session_delete, session_update, settled, spawn_fire, target,
};
use super::targets::{DAY, age, definition, refused, run_now, until, upsert, write_stopped};
use crate::flow::agents::{HELD_TURNS, cli, reached, release};
use crate::flow::{Flow, command, create, summary};
use crate::support::daemon::TestClient;
use crate::support::fake::Fake;
use crate::support::logs::wait_in_folder;

fn new_chat(id: &str, project: &HostProject) -> Value {
    let mut chat = definition(id, "Chat", "Say hello", &project.cwd, "");
    chat.as_object_mut().unwrap().remove("targetSessionId");
    chat
}

fn enabled(mut automation: Value) -> Value {
    automation["enabled"] = json!(true);
    automation
}

async fn current(client: &TestClient, id: &str) -> Automation {
    until(client, id, |_| true).await
}

async fn by_session(client: &TestClient, id: &str) -> BTreeMap<String, AutomationRun> {
    runs(client, id)
        .await
        .into_iter()
        .filter_map(|run| Some((run.session_id.clone()?, run)))
        .collect()
}

fn seed_archive(flow: &Flow, session: &str, by: Value) {
    let by = by.to_string();
    write_stopped(
        flow,
        "UPDATE sessions SET archived = 1, body = json_set(body, '$.archived', json('true'), \
         '$.archivedAt', 1, '$.archivedBy', json(?2)) WHERE id = ?1",
        &[session, by.as_str()],
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a1_e8_a_deleted_target_breaks_the_automation_and_takes_its_run_sessions_only() {
    let t = target(&[HELLO, REPORT, HELLO], &[], true).await;
    upsert(&t.client, new_chat("chat", &t.project))
        .await
        .unwrap();
    run_now(&t.client, "run-1", "daily").await.unwrap();
    let (_, run) = settled(&t.client, "daily", AutomationRunStatus::Succeeded).await;
    let r = run.session_id.unwrap();
    let mut follower = crate::flow::Follower::new(&t.client, &t.session).await;
    follower
        .until("the report", |value| {
            crate::flow::idle(value) && !crate::flow::texts(value, "assistant").is_empty()
        })
        .await;
    run_now(&t.client, "run-chat", "chat").await.unwrap();
    let (_, chat_run) = settled(&t.client, "chat", AutomationRunStatus::Succeeded).await;
    let n = chat_run.session_id.unwrap();

    let reply = session_delete(&t.client, "delete-t", &t.project, &t.session)
        .await
        .unwrap();
    assert_eq!(
        reply["pausedAutomations"],
        json!([{ "id": "daily", "name": "Daily" }])
    );
    let automation = current(&t.client, "daily").await;
    assert_eq!(automation.status, AutomationStatus::BrokenDeleted);
    assert_eq!(
        automation.pause_cause,
        Some(AutomationPauseCause::TargetLost)
    );
    let listed = listed_until(&t.client, &t.project, |rows| !rows.contains_key(&r)).await;
    assert!(listed.contains_key(&n), "a new chat stays");

    let error = refused(run_now(&t.client, "run-2", "daily").await);
    assert_eq!(
        error.reason.as_deref(),
        Some("automation_target_lost"),
        "{error:?}"
    );
    let resume = enabled(definition(
        "daily",
        "Daily",
        "Say hello",
        &t.project.cwd,
        &t.session,
    ));
    let error = refused(upsert(&t.client, resume).await);
    assert_eq!(
        error.reason.as_deref(),
        Some("automation_target_lost"),
        "{error:?}"
    );
    let renamed = definition("daily", "Renamed", "Say hello", &t.project.cwd, &t.session);
    upsert(&t.client, renamed).await.unwrap();
    let mut retargeted = new_chat("daily", &t.project);
    retargeted["enabled"] = json!(true);
    let saved: Automation =
        serde_json::from_value(upsert(&t.client, retargeted).await.unwrap()).unwrap();
    assert_eq!(saved.status, AutomationStatus::Ok);
    assert_eq!(saved.pause_cause, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a2_a4_e6_e7_s12_an_archived_target_breaks_until_restored_then_resumes_on_enable() {
    let t = target(&[], &[], true).await;
    let reply = session_update(&t.client, "archive-t", &t.project, &t.session, true)
        .await
        .unwrap();
    assert_eq!(
        reply["pausedAutomations"],
        json!([{ "id": "daily", "name": "Daily" }])
    );
    let automation = current(&t.client, "daily").await;
    assert_eq!(automation.status, AutomationStatus::BrokenArchived);
    let target = automation.target_session.unwrap();
    assert_eq!(target.state, AutomationTargetState::Archived);
    assert_eq!(target.archived_by, None);
    let error = refused(run_now(&t.client, "run-1", "daily").await);
    assert_eq!(
        error.reason.as_deref(),
        Some("automation_target_lost"),
        "{error:?}"
    );
    let resume = enabled(definition(
        "daily",
        "Daily",
        "Say hello",
        &t.project.cwd,
        &t.session,
    ));
    let error = refused(upsert(&t.client, resume.clone()).await);
    assert_eq!(error.code, ErrorCode::Conflict, "{error:?}");

    let reply = session_update(&t.client, "restore-t", &t.project, &t.session, false)
        .await
        .unwrap();
    assert_eq!(reply["pausedAutomations"], Value::Null);
    let automation = current(&t.client, "daily").await;
    assert_eq!(automation.status, AutomationStatus::Paused);
    assert_eq!(
        automation.pause_cause,
        Some(AutomationPauseCause::TargetLost)
    );
    assert!(!automation.definition.enabled);

    let saved: Automation =
        serde_json::from_value(upsert(&t.client, resume).await.unwrap()).unwrap();
    assert!(saved.definition.enabled);
    assert_eq!(saved.pause_cause, None);
    assert_eq!(saved.status, AutomationStatus::Ok);
}

#[tokio::test(flavor = "multi_thread")]
async fn a3_a5_a8_a9_paused_and_enabled_automations_report_their_status() {
    let t = target(&[], &[UNDELIVERED], true).await;
    let ok = current(&t.client, "daily").await;
    assert_eq!(ok.status, AutomationStatus::Ok);
    assert!(ok.next_run_at.is_some(), "A8 has a next run");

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
    assert_eq!(saved.status, AutomationStatus::Ok);
    assert_eq!(saved.next_run_at, None, "A9 has no next run");

    let off = definition("off", "Off", "Say hello", &t.project.cwd, &t.session);
    let saved: Automation = serde_json::from_value(upsert(&t.client, off).await.unwrap()).unwrap();
    assert_eq!(saved.status, AutomationStatus::Paused);
    assert_eq!(saved.pause_cause, None, "A5 has no cause");

    for n in 1..=3 {
        fire(&t.client, &format!("run-{n}"), "daily").await;
        until(&t.client, "daily", |automation| {
            automation.failed_in_a_row == n && !automation.run_in_progress
        })
        .await;
    }
    let paused = current(&t.client, "daily").await;
    assert_eq!(paused.status, AutomationStatus::Paused);
    assert_eq!(
        paused.pause_cause,
        Some(AutomationPauseCause::RepeatedFailures)
    );
    let resume = enabled(definition(
        "daily",
        "Daily",
        "Say hello",
        &t.project.cwd,
        &t.session,
    ));
    let resumed: Automation =
        serde_json::from_value(upsert(&t.client, resume).await.unwrap()).unwrap();
    assert!(resumed.definition.enabled);
    assert_eq!(resumed.pause_cause, None);
    assert_eq!(resumed.failed_in_a_row, 0);
    assert_eq!(
        resumed.status,
        AutomationStatus::Failed,
        "A7 until dismissed"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a6_c7_a_run_in_progress_shows_running_and_its_live_run_session() {
    let t = target(&[HELD], &[("MINICODE_TEST_PAUSE", HOLD)], true).await;
    run_now(&t.client, "run-1", "daily").await.unwrap();
    reached(&t.flow, HOLD);
    let automation = until(&t.client, "daily", |automation| automation.run_in_progress).await;
    assert_eq!(automation.status, AutomationStatus::Running);
    let run = runs(&t.client, "daily").await.remove(0);
    assert_eq!(run.status, AutomationRunStatus::Running);
    assert_eq!(run.path, Some(AutomationRunPath::RunSession));
    let session = run.session.unwrap();
    assert_eq!(session.state, AutomationTargetState::Live);
    assert_eq!(Some(session.session_id), run.session_id);
    release(&t.flow, HOLD);
}

#[tokio::test(flavor = "multi_thread")]
async fn a7_a_failure_shows_until_a_client_dismisses_it_and_links_carry_it() {
    let t = target(&[], &[UNDELIVERED], true).await;
    fire(&t.client, "run-1", "daily").await;
    let (automation, run) = settled(&t.client, "daily", AutomationRunStatus::Failed).await;
    assert_eq!(automation.status, AutomationStatus::Failed);
    let links = t
        .client
        .call::<AutomationsLinks>(AutomationsLinksParams {
            session_id: t.session.clone(),
            app: None,
        })
        .await
        .unwrap();
    assert_eq!(links[0].failure.as_ref().unwrap().run_id, run.id);
    let dismiss = |run_id: &str| AutomationsDismissFailureParams {
        id: "daily".to_owned(),
        run_id: run_id.to_owned(),
        app: None,
    };
    t.client
        .call::<AutomationsDismissFailure>(dismiss("another-run"))
        .await
        .unwrap();
    assert!(current(&t.client, "daily").await.failure.is_some());
    t.client
        .call::<AutomationsDismissFailure>(dismiss(&run.id))
        .await
        .unwrap();
    let automation = until(&t.client, "daily", |automation| {
        automation.failure.is_none()
    })
    .await;
    assert_eq!(automation.status, AutomationStatus::Ok);
    assert_eq!(automation.failed_in_a_row, 1, "dismissing keeps the count");
}

#[tokio::test(flavor = "multi_thread")]
async fn c1_to_c5_new_chat_rows_carry_their_sessions_state_and_title() {
    let mut flow = Flow::start(&[HELLO; 5]);
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    upsert(&client, new_chat("chat", &project)).await.unwrap();
    let mut sessions = Vec::new();
    for n in 1..=5 {
        let fired = run_now(&client, &format!("run-{n}"), "chat").await.unwrap();
        until(&client, "chat", |automation| {
            !automation.run_in_progress
                && automation.last_run_at == Some(fired.created_at)
                && automation.last_run_status == Some(AutomationRunStatus::Succeeded)
        })
        .await;
        let run = runs(&client, "chat").await.remove(0);
        sessions.push(run.session_id.unwrap());
    }
    let title = summary(&client, &project, &sessions[4]).await.title;
    session_update(&client, "archive-2", &project, &sessions[1], true)
        .await
        .unwrap();
    session_delete(&client, "delete-5", &project, &sessions[4])
        .await
        .unwrap();
    drop(client);
    flow.daemon.stop();
    seed_archive(&flow, &sessions[2], json!({ "kind": "daemon" }));
    seed_archive(
        &flow,
        &sessions[3],
        json!({ "kind": "agent", "sessionId": "agent-1" }),
    );
    flow.daemon.restart();
    let client = flow.daemon.connect_desktop(None).await;
    let rows = by_session(&client, "chat").await;
    let state = |n: usize| rows[&sessions[n]].session.clone().unwrap();
    assert!(
        rows.values()
            .all(|run| run.path == Some(AutomationRunPath::NewSession))
    );
    assert_eq!(state(0).state, AutomationTargetState::Live);
    assert_eq!(state(1).state, AutomationTargetState::Archived);
    assert_eq!(state(1).archived_by, None);
    assert_eq!(state(2).state, AutomationTargetState::Archived);
    assert_eq!(state(2).archived_by, Some(Actor::daemon()));
    assert_eq!(state(3).archived_by, Some(Actor::agent("agent-1")));
    assert_eq!(state(4).state, AutomationTargetState::Deleted);
    assert_eq!(state(4).title, Some(title));
    assert!(current(&client, "chat").await.pause_cause.is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn c6_c8_c9_e9_run_session_rows_follow_their_sessions_and_leave_the_automation_alone() {
    let t = target(&[HELLO, REPORTS, HELLO, HELLO], &[], true).await;
    let mut follower = crate::flow::Follower::new(&t.client, &t.session).await;
    let mut sessions = Vec::new();
    for n in 1..=3 {
        run_now(&t.client, &format!("run-{n}"), "daily")
            .await
            .unwrap();
        follower
            .until("the report", |value| {
                crate::flow::idle(value) && crate::flow::texts(value, "assistant").len() == n
            })
            .await;
        let run = runs(&t.client, "daily").await.remove(0);
        sessions.push(run.session_id.unwrap());
    }
    let title = summary(&t.client, &t.project, &sessions[2]).await.title;
    session_update(&t.client, "archive-r2", &t.project, &sessions[1], true)
        .await
        .unwrap();
    let reply = session_delete(&t.client, "delete-r3", &t.project, &sessions[2])
        .await
        .unwrap();
    assert_eq!(reply["pausedAutomations"], Value::Null);
    let rows = by_session(&t.client, "daily").await;
    let state = |n: usize| rows[&sessions[n]].session.clone().unwrap();
    assert_eq!(state(0).state, AutomationTargetState::Live);
    assert_eq!(state(1).state, AutomationTargetState::Archived);
    assert_eq!(state(2).state, AutomationTargetState::Deleted);
    assert_eq!(state(2).title, Some(title));
    let automation = current(&t.client, "daily").await;
    assert!(automation.definition.enabled);
    assert_eq!(automation.status, AutomationStatus::Ok);
}

#[tokio::test(flavor = "multi_thread")]
async fn c10_c11_c12_direct_rows_name_the_target_and_its_message() {
    let t = target(
        &["automations/targeted-idle.jsonl"],
        &[super::targets::DIRECT],
        false,
    )
    .await;
    run_now(&t.client, "run-1", "daily").await.unwrap();
    let (_, run) = settled(&t.client, "daily", AutomationRunStatus::Succeeded).await;
    assert_eq!(run.path, Some(AutomationRunPath::Direct));
    assert!(run.message_id.is_some());
    assert_eq!(run.session.unwrap().state, AutomationTargetState::Live);
    let title = summary(&t.client, &t.project, &t.session).await.title;
    session_update(&t.client, "archive-t", &t.project, &t.session, true)
        .await
        .unwrap();
    let run = runs(&t.client, "daily").await.remove(0);
    assert_eq!(run.session.unwrap().state, AutomationTargetState::Archived);
    session_delete(&t.client, "delete-t", &t.project, &t.session)
        .await
        .unwrap();
    let run = runs(&t.client, "daily").await.remove(0);
    let session = run.session.unwrap();
    assert_eq!(session.state, AutomationTargetState::Deleted);
    assert_eq!(session.title, Some(title));
    assert!(run.message_id.is_some(), "C13 keeps the message id");
}

#[tokio::test(flavor = "multi_thread")]
async fn c14_a_run_that_never_reached_a_session_names_its_reason() {
    let t = target(
        &[],
        &[("MINICODE_TEST_PAUSE", "automations.launch.before_prepare")],
        true,
    )
    .await;
    let fired = spawn_fire(&t.flow, "daily").await;
    reached(&t.flow, "automations.launch.before_prepare");
    session_update(&t.client, "archive-t", &t.project, &t.session, true)
        .await
        .unwrap();
    release(&t.flow, "automations.launch.before_prepare");
    fired.await.unwrap();
    let (_, run) = settled(&t.client, "daily", AutomationRunStatus::Cancelled).await;
    assert_eq!(run.session, None);
    assert_eq!(run.error.as_deref(), Some("Its session was archived."));
}

async fn family(
    flow: &mut Flow,
    client: TestClient,
    project: &HostProject,
) -> (TestClient, String, String) {
    let parent = create(&client, "create-parent", project).await;
    let child = create(&client, "create-child", project).await;
    drop(client);
    flow.daemon.stop();
    write_stopped(
        flow,
        "UPDATE sessions SET body = json_set(body, '$.session.parentSessionId', ?1) WHERE id = ?2",
        &[&parent, &child],
    );
    write_stopped(
        flow,
        "INSERT INTO agent_creations (session_id, creator_id, creator_harness, parent_id, kind, \
         depth, may_orchestrate, reports_at_creation) \
         VALUES (?2, ?1, 'claude', ?1, 'attached', 1, 1, 1)",
        &[&parent, &child],
    );
    flow.daemon.restart();
    (flow.daemon.connect_desktop(None).await, parent, child)
}

#[tokio::test(flavor = "multi_thread")]
async fn e1_e11_n2_a_confirmed_archive_pauses_quietly_through_its_whole_cascade() {
    let mut flow = Flow::start(&[]);
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let own = create(&client, "create-own", &project).await;
    let (client, parent, child) = family(&mut flow, client, &project).await;
    let into =
        |id: &str, target: &str| enabled(definition(id, id, "Say hello", &project.cwd, target));
    upsert(&client, into("own", &own)).await.unwrap();
    upsert(&client, into("child", &child)).await.unwrap();

    let reply = session_update(&client, "archive-own", &project, &own, true)
        .await
        .unwrap();
    assert_eq!(
        reply["pausedAutomations"],
        json!([{ "id": "own", "name": "own" }])
    );
    let reply = session_update(&client, "archive-parent", &project, &parent, true)
        .await
        .unwrap();
    assert_eq!(
        reply["pausedAutomations"],
        json!([{ "id": "child", "name": "child" }])
    );
    for id in ["own", "child"] {
        let automation = current(&client, id).await;
        assert_eq!(
            automation.pause_cause,
            Some(AutomationPauseCause::TargetLost),
            "{id}"
        );
        assert_eq!(automation.status, AutomationStatus::BrokenArchived, "{id}");
    }
    assert!(followups(&flow).is_empty(), "{:?}", followups(&flow));
    let list = alerts(&client, |_| true).await;
    assert!(automation_alerts(&list).is_empty(), "{list:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn e4_auto_archive_skips_a_session_an_automation_delivers_into() {
    let mut flow = Flow::start(&[]);
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let kept = create(&client, "create-kept", &project).await;
    let gone = create(&client, "create-gone", &project).await;
    upsert(
        &client,
        definition("paused", "Paused", "Say hello", &project.cwd, &kept),
    )
    .await
    .unwrap();
    client
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::SessionsAutoArchiveDaysMinicode,
            value: json!(1),
        })
        .await
        .unwrap();
    drop(client);
    flow.daemon.stop();
    age(&flow, &kept, 3 * DAY);
    age(&flow, &gone, 2 * DAY);
    flow.daemon.restart();
    wait_in_folder(
        &flow.daemon.data("logs"),
        "sessions.auto_archived",
        |record| record["session"] == gone.as_str(),
    );
    let client = flow.daemon.connect_desktop(None).await;
    assert!(summary(&client, &project, &gone).await.archived);
    assert!(!summary(&client, &project, &kept).await.archived);
}

async fn held(
    flow: &Flow,
    client: &TestClient,
    project: &HostProject,
    mode: &str,
    start: usize,
) -> (String, BTreeMap<String, String>) {
    let params = json!({ "projectId": project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised", "agentMode": mode,
        "initialMessage": { "text": "Tidy every project" } });
    let session = command::<SessionsCreate>(client, &format!("create-held-{start}"), params)
        .await
        .unwrap()
        .session_id;
    reached(flow, HELD_TURNS[start - 1]);
    (session, flow.fake.starts()[start - 1].env.clone())
}

fn agents_flow() -> Flow {
    let fake = Fake::claude(&["agents/operator.jsonl", "agents/operator-second.jsonl"]);
    Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", &HELD_TURNS.join(","))])
}

#[tokio::test(flavor = "multi_thread")]
async fn e2_n2_an_agents_archive_pauses_names_the_automations_and_alerts() {
    let flow = agents_flow();
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let target = create(&client, "create-target", &project).await;
    upsert(
        &client,
        enabled(definition(
            "daily",
            "Daily",
            "Say hello",
            &project.cwd,
            &target,
        )),
    )
    .await
    .unwrap();
    let (operator, env) = held(&flow, &client, &project, "operator", 1).await;
    let (reply, ok) = cli(
        &flow,
        &env,
        "sessions.archive",
        json!({ "sessionId": target }),
        None,
    )
    .await;
    assert!(ok, "{reply}");
    assert_eq!(
        reply["result"]["pausedAutomations"],
        json!([{ "id": "daily", "name": "Daily" }]),
        "{reply}"
    );
    let automation = current(&client, "daily").await;
    assert_eq!(
        automation.pause_cause,
        Some(AutomationPauseCause::TargetLost)
    );
    assert_eq!(
        automation.target_session.unwrap().archived_by,
        Some(Actor::agent(&operator))
    );
    let list = alerts(&client, |list| !automation_alerts(list).is_empty()).await;
    let [alert] = automation_alerts(&list).try_into().unwrap();
    assert!(
        alert.id.starts_with("automation-paused:daily:"),
        "{alert:?}"
    );
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn e10_cl7_a_supervised_session_saves_with_its_own_access_and_says_so() {
    let flow = agents_flow();
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let (_, orchestrate) = held(&flow, &client, &project, "orchestrate", 1).await;
    let save = json!({ "name": "Morning brief", "prompt": "Summarize my inbox",
        "scheduleKind": "weekdays", "time": "08:30", "target": "new" });
    let (saved, ok) = cli(&flow, &orchestrate, "automations.save", save, Some("s1")).await;
    assert!(ok, "{saved}");
    assert_eq!(saved["result"]["runtimeMode"], "supervised", "{saved}");
    let id = saved["result"]["id"].clone();

    let wider = json!({ "id": id, "runtimeMode": "full-access" });
    let (reply, ok) = cli(&flow, &orchestrate, "automations.save", wider, Some("s2")).await;
    assert!(!ok, "{reply}");
    assert_eq!(
        reply["data"]["reason"], "automation_wider_access",
        "{reply}"
    );
    let message = reply["error"].as_str().unwrap();
    assert!(
        message.contains("supervised") && message.contains("full-access"),
        "{reply}"
    );
    let (help, ok) = cli(
        &flow,
        &orchestrate,
        "help",
        json!({ "command": "automations save" }),
        None,
    )
    .await;
    assert!(ok, "{help}");
    let help = help.to_string();
    assert!(
        help.contains("runtimeMode") && help.contains("full-access by default"),
        "{help}"
    );
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn s18_a_run_session_cannot_be_a_target() {
    let t = target(&[HELLO, REPORT], &[], false).await;
    run_now(&t.client, "run-1", "daily").await.unwrap();
    let (_, run) = settled(&t.client, "daily", AutomationRunStatus::Succeeded).await;
    let r = run.session_id.unwrap();
    let error = refused(
        upsert(
            &t.client,
            definition("inner", "Inner", "Say hello", &t.project.cwd, &r),
        )
        .await,
    );
    assert_eq!(error.code, ErrorCode::BadRequest, "{error:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn s21_a_granted_session_unarchives_its_automations_target() {
    let flow = agents_flow();
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let target = create(&client, "create-target", &project).await;
    upsert(
        &client,
        definition("fixme", "Fix me", "Say hello", &project.cwd, &target),
    )
    .await
    .unwrap();
    session_update(&client, "archive-t", &project, &target, true)
        .await
        .unwrap();
    let (repair, env) = held(&flow, &client, &project, "orchestrate", 1).await;
    let unarchive = json!({ "sessionId": target });
    let (reply, ok) = cli(&flow, &env, "sessions.unarchive", unarchive.clone(), None).await;
    assert!(!ok, "no reach before the grant: {reply}");
    client
        .call::<AutomationsGrant>(AutomationsGrantParams {
            id: "fixme".to_owned(),
            session_id: repair,
            app: None,
        })
        .await
        .unwrap();
    let (reply, ok) = cli(&flow, &env, "sessions.unarchive", unarchive, None).await;
    assert!(ok, "{reply}");
    assert!(!summary(&client, &project, &target).await.archived);
    let automation = current(&client, "fixme").await;
    assert_eq!(automation.status, AutomationStatus::Paused);
    release(&flow, HELD_TURNS[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_session_the_user_started_takes_a_grant() {
    let mut flow = Flow::start(&[]);
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let started = create(&client, "create-started", &project).await;
    upsert(
        &client,
        definition("daily", "Daily", "Say hello", &project.cwd, &started),
    )
    .await
    .unwrap();
    drop(client);
    flow.daemon.stop();
    write_stopped(
        &flow,
        "UPDATE sessions SET body = json_set(body, '$.session.automationId', 'daily') \
         WHERE id = ?1",
        &[&started],
    );
    flow.daemon.restart();
    let client = flow.daemon.connect_desktop(None).await;
    let grant = |session: &str| AutomationsGrantParams {
        id: "daily".to_owned(),
        session_id: session.to_owned(),
        app: None,
    };
    let error = refused(client.call::<AutomationsGrant>(grant(&started)).await);
    assert_eq!(error.code, ErrorCode::BadRequest, "{error:?}");
    let error = refused(client.call::<AutomationsGrant>(grant("missing")).await);
    assert_eq!(error.code, ErrorCode::NotFound, "{error:?}");
}
