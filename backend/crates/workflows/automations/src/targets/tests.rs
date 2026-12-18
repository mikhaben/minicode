use rusqlite::Connection;
use serde_json::json;

use super::*;

const AT: i64 = 1_000_000;

fn hourly(enabled: bool) -> Automation {
    serde_json::from_value(json!({
        "id": "a1", "name": "Hourly", "prompt": "Check", "harness": "claude",
        "model": "claude:sonnet-5", "cwd": "/tmp/project", "workspaceMode": "current",
        "scheduleKind": "hourly", "minute": 0, "time": "09:00",
        "dayOfWeek": 1, "missedRunGraceMinutes": 0, "enabled": enabled, "nextRunAt": AT,
        "app": "minicode", "createdAt": 0, "updatedAt": 0,
        "triggers": [{"id": "hourly", "kind": "time", "scheduleKind": "hourly",
            "minute": 0, "time": "09:00", "dayOfWeek": 1}],
    }))
    .unwrap()
}

fn running(id: &str, created_at: i64) -> AutomationRun {
    serde_json::from_value(json!({
        "id": id, "automationId": "a1", "trigger": "manual", "scheduledFor": created_at,
        "createdAt": created_at, "status": "running",
    }))
    .unwrap()
}

fn database() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(minicode_sessions::SCHEMA).unwrap();
    conn.execute_batch(crate::SCHEMA).unwrap();
    conn
}

fn plan(conn: &Connection, query: &str) -> String {
    conn.prepare(&format!("EXPLAIN QUERY PLAN {query}"))
        .unwrap()
        .query_map(params![AppId::MINICODE.as_str(), "s1"], |row| {
            row.get::<_, String>(3)
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
        .join("; ")
}

#[test]
fn p2_finding_the_automations_of_a_session_uses_the_target_index() {
    let conn = database();
    for query in [DELIVERED_INTO, DELIVERING_INTO] {
        let plan = plan(&conn, query);
        assert!(plan.contains("USING INDEX automations_target"), "{plan}");
    }
}

#[test]
fn p4_a_paused_automation_is_never_due() {
    let mut conn = database();
    let tx = conn.transaction().unwrap();
    store::write_automation(&tx, &hourly(false)).unwrap();
    assert!(store::due(&tx, AT + 1).unwrap().is_empty());
    store::write_automation(&tx, &hourly(true)).unwrap();
    assert_eq!(store::due(&tx, AT + 1).unwrap().len(), 1);
}

fn ended(tx: &Transaction<'_>, id: &str, status: AutomationRunStatus, now: i64) -> AutomationRun {
    store::transition(
        tx,
        id,
        &[AutomationRunStatus::Running],
        status,
        None,
        Some("boom"),
        now,
    )
    .unwrap()
    .unwrap()
}

#[test]
fn b17_a_late_failure_of_an_older_run_never_overwrites_a_newer_success() {
    let mut conn = database();
    let tx = conn.transaction().unwrap();
    store::write_automation(&tx, &hourly(true)).unwrap();
    store::write_run(&tx, &running("run-1", AT)).unwrap();
    store::write_run(&tx, &running("run-2", AT + 1)).unwrap();
    ended(&tx, "run-2", AutomationRunStatus::Succeeded, AT + 2);
    ended(&tx, "run-1", AutomationRunStatus::Failed, AT + 3);
    let automation = store::get(&tx, "a1").unwrap();
    assert_eq!(automation.failure, None);
    assert_eq!(automation.failed_in_a_row, 0);
}

#[test]
fn b17_a_late_success_of_an_older_run_keeps_the_newer_failure() {
    let mut conn = database();
    let tx = conn.transaction().unwrap();
    store::write_automation(&tx, &hourly(true)).unwrap();
    store::write_run(&tx, &running("run-1", AT)).unwrap();
    store::write_run(&tx, &running("run-2", AT + 1)).unwrap();
    ended(&tx, "run-2", AutomationRunStatus::Failed, AT + 2);
    ended(&tx, "run-1", AutomationRunStatus::Succeeded, AT + 3);
    let automation = store::get(&tx, "a1").unwrap();
    assert_eq!(automation.failure.unwrap().run_id, "run-2");
    assert_eq!(automation.failed_in_a_row, 1);
}

#[test]
fn b17_failures_arriving_out_of_order_count_once_each_and_keep_the_newest() {
    let mut conn = database();
    let tx = conn.transaction().unwrap();
    store::write_automation(&tx, &hourly(true)).unwrap();
    store::write_run(&tx, &running("run-1", AT)).unwrap();
    store::write_run(&tx, &running("run-2", AT + 1)).unwrap();
    ended(&tx, "run-2", AutomationRunStatus::Failed, AT + 2);
    ended(&tx, "run-1", AutomationRunStatus::Failed, AT + 3);
    let automation = store::get(&tx, "a1").unwrap();
    assert_eq!(automation.failure.unwrap().run_id, "run-2");
    assert_eq!(automation.failed_in_a_row, 2);
}

#[test]
fn s51_a_definition_without_access_has_full_access_and_an_unknown_mode_is_refused() {
    let mut definition = hourly(true).definition;
    assert_eq!(definition.runtime_mode, RuntimeMode::FullAccess);
    assert!(check_modes(&definition).is_ok());
    definition.runtime_mode = RuntimeMode::Unknown;
    let refused = check_modes(&definition).unwrap_err();
    assert!(refused.message.contains("runtime mode"), "{refused:?}");
    definition.runtime_mode = RuntimeMode::Supervised;
    definition.workspace_mode = AutomationWorkspaceMode::Unknown;
    let refused = check_modes(&definition).unwrap_err();
    assert!(refused.message.contains("workspace mode"), "{refused:?}");
}

#[test]
fn one_unreadable_run_neither_keeps_its_session_from_being_left_nor_hides_the_others() {
    let mut conn = database();
    let tx = conn.transaction().unwrap();
    store::write_automation(&tx, &hourly(true)).unwrap();
    let mut readable = running("run-1", AT);
    readable.session_id = Some("s1".to_owned());
    store::write_run(&tx, &readable).unwrap();
    tx.execute(
        "INSERT INTO automation_runs (id, automation_id, created_at, status, session_id, run) \
         VALUES ('run-2', 'a1', ?1, 'running', 's1', '{not json')",
        [AT + 1],
    )
    .unwrap();
    assert_eq!(running_in(&tx, "s1").unwrap(), ["run-1"]);
}

#[test]
fn one_unreadable_definition_leaves_the_orphan_sweep_to_the_others() {
    let mut conn = database();
    let tx = conn.transaction().unwrap();
    tx.execute_batch(
        "INSERT INTO projects (id, cwd, name) VALUES ('p1', '/tmp/p1', 'p1'); \
         INSERT INTO automations (id, definition, enabled, updated_at, app) \
         VALUES ('broken', '{not json', 1, 0, 'minicode'); \
         INSERT INTO sessions (id, project_id, app, status, revision, created_at, updated_at, \
         title, harness, archived, has_user_message, needs_input, body) \
         VALUES ('s1', 'p1', 'minicode', 'idle', 1, 5, 5, '', 'claude', 0, 0, 0, '{}');",
    )
    .unwrap();
    tx.execute(
        "INSERT INTO session_attributes (session_id, namespace, key, kind, value) \
         VALUES ('s1', ?1, ?2, 'string', 'broken')",
        params![
            minicode_protocol::automations::AUTOMATION_ATTRIBUTES,
            minicode_protocol::automations::RUN_AUTOMATION_ID
        ],
    )
    .unwrap();
    super::super::followups::delete_orphaned_run_sessions(&tx, AT).unwrap();
}
