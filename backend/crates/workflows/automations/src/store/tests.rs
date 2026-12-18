use rusqlite::Connection;
use serde_json::json;

use super::*;
use crate::schedule::due_occurrences;

const HOUR_MS: i64 = 3_600_000;
const FIRST: i64 = 497_500 * HOUR_MS;

fn hourly() -> Automation {
    serde_json::from_value(json!({
        "id": "a1", "name": "Hourly", "prompt": "Check", "harness": "claude",
        "model": "claude:sonnet-5", "cwd": "/tmp/project", "workspaceMode": "current",
        "scheduleKind": "hourly", "minute": 0, "time": "09:00",
        "dayOfWeek": 1, "missedRunGraceMinutes": 0, "enabled": true, "nextRunAt": FIRST,
        "app": "minicode", "createdAt": 0, "updatedAt": 0,
        "triggers": [{"id": "hourly", "kind": "time", "scheduleKind": "hourly",
            "minute": 0, "time": "09:00", "dayOfWeek": 1}],
    }))
    .unwrap()
}

#[test]
fn renaming_keeps_the_pending_run_even_after_its_scheduled_time() {
    let mut conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(crate::SCHEMA).unwrap();
    let tx = conn.transaction().unwrap();
    let saved = upsert(
        &tx,
        hourly().definition,
        AppId::MINICODE,
        false,
        FIRST - 1,
        &TimeZone::UTC,
    )
    .unwrap();
    assert_eq!(saved.next_run_at, Some(FIRST));
    let mut edit = saved.definition;
    edit.name = "Renamed".into();
    let renamed = upsert(&tx, edit, AppId::MINICODE, true, FIRST + 1, &TimeZone::UTC).unwrap();
    assert_eq!(renamed.next_run_at, Some(FIRST));
    assert_eq!(get(&tx, "a1").unwrap().next_run_at, Some(FIRST));
}

#[test]
fn an_automation_stays_in_its_own_apps_sessions_and_hands() {
    let mut conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(crate::SCHEMA).unwrap();
    conn.execute_batch(
        "CREATE TABLE sessions (id TEXT PRIMARY KEY, app TEXT NOT NULL);
             INSERT INTO sessions VALUES ('mine', 'minicode'), ('theirs', 'minibot');",
    )
    .unwrap();
    let tx = conn.transaction().unwrap();
    write_automation(&tx, &hourly()).unwrap();
    let minibot = AppId::new("minibot");
    let pending = manual(&tx, "a1", AppId::MINICODE, FIRST, &Reach::Any).unwrap();
    let running = [AutomationRunStatus::Pending];
    transition(
        &tx,
        &pending.id,
        &running,
        AutomationRunStatus::Running,
        None,
        None,
        FIRST,
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        reserve_session(&tx, &pending.id, "theirs", FIRST).unwrap(),
        Reservation::Taken
    );
    assert_eq!(
        reserve_session(&tx, &pending.id, "mine", FIRST).unwrap(),
        Reservation::Reserved
    );

    assert_eq!(owned(&tx, "a1", minibot).unwrap(), None);
    let refused = manual(&tx, "a1", minibot, FIRST, &Reach::Any).unwrap_err();
    assert_eq!(refused.reason.as_deref(), Some("automation_not_found"));
    let mut edit = hourly().definition;
    edit.name = "Taken over".into();
    for must_exist in [false, true] {
        let refused = upsert(
            &tx,
            edit.clone(),
            minibot,
            must_exist,
            FIRST,
            &TimeZone::UTC,
        )
        .unwrap_err();
        assert_eq!(refused.reason.as_deref(), Some("automation_not_found"));
    }
    assert!(!delete(&tx, "a1", minibot).unwrap());
    let kept = get(&tx, "a1").unwrap();
    assert_eq!(
        (kept.app, kept.definition.name.as_str()),
        (AppId::MINICODE, "Hourly")
    );
}

#[test]
fn run_now_does_not_consume_the_pending_scheduled_occurrence() {
    let mut conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(crate::SCHEMA).unwrap();
    let tx = conn.transaction().unwrap();
    write_automation(&tx, &hourly()).unwrap();
    let explicit = manual(&tx, "a1", AppId::MINICODE, FIRST - 1, &Reach::Any).unwrap();
    assert_eq!(explicit.trigger, AutomationRunTrigger::Manual);
    assert_eq!(explicit.status, AutomationRunStatus::Pending);
    assert_eq!(get(&tx, "a1").unwrap().next_run_at, Some(FIRST));
    assert_eq!(stored_next(&tx), Some(FIRST));
    assert_eq!(due(&tx, FIRST).unwrap().len(), 1);
}

#[test]
fn launch_cancels_deleted_and_disabled_definitions_before_effects() {
    let mut conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    conn.execute_batch(crate::SCHEMA).unwrap();
    let tx = conn.transaction().unwrap();
    write_automation(&tx, &hourly()).unwrap();
    let mut pending = manual(&tx, "a1", AppId::MINICODE, FIRST, &Reach::Any).unwrap();
    pending.trigger = AutomationRunTrigger::Scheduled;
    write_run(&tx, &pending).unwrap();
    let mut off = hourly();
    off.definition.enabled = false;
    write_automation(&tx, &off).unwrap();
    let (definition, cancelled) = prepare_launch(&tx, &pending, FIRST + 1).unwrap();
    assert!(definition.is_none());
    assert_eq!(cancelled.status, AutomationRunStatus::Cancelled);
    assert_eq!(
        cancelled.error.as_deref(),
        Some("The automation was turned off.")
    );
    assert_eq!(
        run(&tx, &pending.id).unwrap().status,
        AutomationRunStatus::Cancelled
    );
    let explicit = manual(&tx, "a1", AppId::MINICODE, FIRST + 2, &Reach::Any).unwrap();
    assert!(
        prepare_launch(&tx, &explicit, FIRST + 3)
            .unwrap()
            .0
            .is_some()
    );
    delete(&tx, "a1", AppId::MINICODE).unwrap();
    let (definition, cancelled) = prepare_launch(&tx, &explicit, FIRST + 4).unwrap();
    assert!(definition.is_none());
    assert_eq!(cancelled.status, AutomationRunStatus::Cancelled);
    assert_eq!(
        cancelled.error.as_deref(),
        Some("The automation was deleted.")
    );
    assert_eq!(cancelled.session_id, None);
    assert!(runs(&tx, "a1", None).unwrap().is_empty());
}

#[test]
fn launch_refreshes_scheduled_and_manual_prompts_but_keeps_event_text() {
    let mut conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(crate::SCHEMA).unwrap();
    let tx = conn.transaction().unwrap();
    write_automation(&tx, &hourly()).unwrap();
    let snapshot = manual(&tx, "a1", AppId::MINICODE, FIRST, &Reach::Any).unwrap();
    let mut edited = hourly();
    edited.definition.prompt = "Updated".into();
    write_automation(&tx, &edited).unwrap();
    for trigger in [
        AutomationRunTrigger::Scheduled,
        AutomationRunTrigger::Manual,
        AutomationRunTrigger::Event,
    ] {
        let input = AutomationRun {
            trigger,
            ..snapshot.clone()
        };
        let (_, prepared) = prepare_launch(&tx, &input, FIRST + 1).unwrap();
        assert_eq!(
            prepared.prompt.as_deref(),
            Some(if trigger == AutomationRunTrigger::Event {
                "Check"
            } else {
                "Updated"
            })
        );
    }
}

#[test]
fn changing_the_time_recomputes_the_next_run_in_the_daemon_zone() {
    let mut conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(crate::SCHEMA).unwrap();
    let tx = conn.transaction().unwrap();
    let mut input = hourly().definition;
    input.schedule_kind = minicode_protocol::automations::AutomationScheduleKind::Daily;
    input.triggers[0].schedule_kind = input.schedule_kind;
    let zone = TimeZone::fixed(jiff::tz::offset(-7));
    let saved = upsert(&tx, input, AppId::MINICODE, false, 0, &zone).unwrap();
    assert_eq!(saved.next_run_at, Some(16 * HOUR_MS));
    let mut edit = saved.definition;
    edit.triggers[0].time = "10:00".into();
    let changed = upsert(&tx, edit, AppId::MINICODE, true, 0, &zone).unwrap();
    assert_eq!(changed.next_run_at, Some(17 * HOUR_MS));
    assert_eq!(get(&tx, "a1").unwrap().next_run_at, Some(17 * HOUR_MS));
}

#[test]
fn reconciliation_cancels_only_a_confirmed_missing_local_session() {
    let mut conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(crate::SCHEMA).unwrap();
    let tx = conn.transaction().unwrap();
    write_automation(&tx, &hourly()).unwrap();
    let pending = manual(&tx, "a1", AppId::MINICODE, FIRST, &Reach::Any).unwrap();
    let running = transition(
        &tx,
        &pending.id,
        &[AutomationRunStatus::Pending],
        AutomationRunStatus::Running,
        Some("s1"),
        None,
        FIRST,
    )
    .unwrap()
    .unwrap();
    assert!(!reconcile_local_run(&tx, &running, Some(true), FIRST + 1).unwrap());
    assert!(!reconcile_local_run(&tx, &running, None, FIRST + 1).unwrap());
    assert_eq!(
        run(&tx, &pending.id).unwrap().status,
        AutomationRunStatus::Running
    );
    let mut stale = running.clone();
    stale.session_id = Some("other".into());
    assert!(!reconcile_local_run(&tx, &stale, Some(false), FIRST + 1).unwrap());
    assert!(reconcile_local_run(&tx, &running, Some(false), FIRST + 2).unwrap());
    let ended = run(&tx, &pending.id).unwrap();
    assert_eq!(ended.status, AutomationRunStatus::Cancelled);
    assert_eq!(
        ended.error.as_deref(),
        Some("The run's session was deleted.")
    );
    assert_eq!(get(&tx, "a1").unwrap().failure, None);
    assert!(!reconcile_local_run(&tx, &running, Some(false), FIRST + 3).unwrap());
    let remote = manual(&tx, "a1", AppId::MINICODE, FIRST + 4, &Reach::Any).unwrap();
    transition(
        &tx,
        &remote.id,
        &[AutomationRunStatus::Pending],
        AutomationRunStatus::Running,
        Some("s1"),
        None,
        FIRST + 4,
    )
    .unwrap();
    freeze_environment(&tx, &remote.id, "remote").unwrap();
    assert!(
        !reconcile_local_run(&tx, &run(&tx, &remote.id).unwrap(), Some(false), FIRST + 5).unwrap()
    );
    assert_eq!(
        run(&tx, &remote.id).unwrap().status,
        AutomationRunStatus::Running
    );
}

#[test]
fn an_event_claim_failure_rolls_back_only_that_automation_and_keeps_the_other_claim() {
    let mut conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(crate::SCHEMA).unwrap();
    let tx = conn.transaction().unwrap();
    let mut first = hourly();
    first.definition.triggers =
        serde_json::from_value(json!([{ "kind": "github", "event": "issue_opened" }])).unwrap();
    write_automation(&tx, &first).unwrap();
    let mut second = first;
    second.definition.id = "a2".into();
    write_automation(&tx, &second).unwrap();
    tx.execute_batch("CREATE TRIGGER refuse_first_run BEFORE INSERT ON automation_runs WHEN NEW.automation_id = 'a1' BEGIN SELECT RAISE(FAIL, 'claim failed'); END;").unwrap();
    let claim = EventClaim {
        key: "event1".into(),
        source: AutomationTriggerKind::Github,
        event: "issue_opened".into(),
        at: FIRST,
        prompt: "Event".into(),
        linked_work_item: None,
    };
    let claimed = claim_offered(
        &tx,
        &[("a1".into(), claim.clone()), ("a2".into(), claim)],
        FIRST,
    )
    .unwrap();
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].automation_id, "a2");
    assert!(runs(&tx, "a1", None).unwrap().is_empty());
    assert_eq!(
        tx.query_row(
            "SELECT count(*) FROM automation_event_claims WHERE automation_id = 'a1'",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    assert_eq!(runs(&tx, "a2", None).unwrap().len(), 1);
}

#[test]
fn reenable_schedules_from_now_without_backfilling_paused_slots() {
    let mut conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(crate::SCHEMA).unwrap();
    let tx = conn.transaction().unwrap();
    let saved = upsert(
        &tx,
        hourly().definition,
        AppId::MINICODE,
        false,
        FIRST - 1,
        &TimeZone::UTC,
    )
    .unwrap();
    let mut edit = saved.definition;
    edit.enabled = false;
    let paused = upsert(&tx, edit, AppId::MINICODE, true, FIRST - 1, &TimeZone::UTC).unwrap();
    assert_eq!(paused.next_run_at, None);
    assert!(
        serde_json::to_value(&paused)
            .unwrap()
            .get("nextRunAt")
            .is_none()
    );
    assert_eq!(stored_next(&tx), None);
    let mut edit = paused.definition;
    edit.enabled = true;
    let resumed = upsert(
        &tx,
        edit,
        AppId::MINICODE,
        true,
        FIRST + 3 * HOUR_MS,
        &TimeZone::UTC,
    )
    .unwrap();
    assert_eq!(resumed.next_run_at, Some(FIRST + 4 * HOUR_MS));
    assert!(due(&tx, FIRST + 3 * HOUR_MS).unwrap().is_empty());
}

fn stored_next(conn: &Connection) -> Option<i64> {
    conn.query_row(
        "SELECT next_run_at FROM automations WHERE id = 'a1'",
        [],
        |row| row.get(0),
    )
    .unwrap()
}

fn event_only() -> AutomationUpsert {
    AutomationUpsert {
        triggers: serde_json::from_value(json!([
            {"kind": "github", "event": "pull_request.opened"}
        ]))
        .unwrap(),
        ..hourly().definition
    }
}

#[test]
fn event_only_has_no_next_run_and_is_never_due() {
    let mut conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(crate::SCHEMA).unwrap();
    let tx = conn.transaction().unwrap();
    let saved = upsert(
        &tx,
        event_only(),
        AppId::MINICODE,
        false,
        FIRST,
        &TimeZone::UTC,
    )
    .unwrap();
    assert_eq!(saved.next_run_at, None);
    assert_eq!(stored_next(&tx), None);
    assert!(
        serde_json::to_value(saved)
            .unwrap()
            .get("nextRunAt")
            .is_none()
    );
    assert!(due(&tx, i64::MAX).unwrap().is_empty());
    assert_eq!(list(&tx).unwrap()[0].next_run_at, None);
    assert_eq!(get(&tx, "a1").unwrap().next_run_at, None);
    assert_eq!(
        due_occurrences(
            &automation_triggers(&event_only()),
            &TimeZone::UTC,
            FIRST,
            FIRST + HOUR_MS
        )
        .unwrap(),
        None
    );
}

#[test]
fn must_exist_refuses_a_missing_id_without_recreating_it() {
    let mut conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(crate::SCHEMA).unwrap();
    let tx = conn.transaction().unwrap();
    let error = upsert(
        &tx,
        hourly().definition,
        AppId::MINICODE,
        true,
        FIRST - 1,
        &TimeZone::UTC,
    )
    .unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    assert_eq!(error.reason.as_deref(), Some("automation_not_found"));
    assert!(find(&tx, "a1").unwrap().is_none());
}

#[test]
fn scans_isolate_damaged_rows_without_dispatching_or_rewriting_them() {
    let mut conn = super::scheduler_tests::database();
    let tx = conn.transaction().unwrap();
    let healthy = hourly();
    write_automation(&tx, &healthy).unwrap();
    let good = manual(&tx, "a1", AppId::MINICODE, FIRST, &Reach::Any).unwrap();
    let mut broken = hourly();
    broken.definition.id = "broken".into();
    write_automation(&tx, &broken).unwrap();
    let bad = manual(&tx, "broken", AppId::MINICODE, FIRST, &Reach::Any).unwrap();
    tx.execute(
        "UPDATE automations SET definition='not json' WHERE id='broken'",
        [],
    )
    .unwrap();
    tx.execute(
        "UPDATE automation_runs SET run='not json' WHERE id=?1",
        [&bad.id],
    )
    .unwrap();
    assert_eq!(
        scheduled(&tx)
            .unwrap()
            .iter()
            .map(|a| a.definition.id.as_str())
            .collect::<Vec<_>>(),
        ["a1"]
    );
    assert!(find(&tx, "broken").is_err());
    let pending = unfinished(&tx).unwrap();
    assert_eq!(
        pending.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        [good.id.as_str()]
    );
    let damaged: (String, String) = tx
        .query_row(
            "SELECT status,run FROM automation_runs WHERE id=?1",
            [&bad.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(damaged, ("interrupted".into(), "not json".into()));
    assert!(run(&tx, &bad.id).is_err());
    recover(&tx, FIRST).unwrap();
    assert_eq!(unfinished(&tx).unwrap().len(), 1);
    assert_eq!(
        tx.query_row(
            "SELECT definition FROM automations WHERE id='broken'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "not json"
    );
}

#[test]
fn a_late_pending_scheduled_run_is_skipped_at_recovery() {
    let mut conn = super::scheduler_tests::database();
    let tx = conn.transaction().unwrap();
    let automation = hourly();
    write_automation(&tx, &automation).unwrap();
    let triggers = automation_triggers(&automation.definition);
    let now = FIRST + 1_000;
    let due = due_occurrences(&triggers, &TimeZone::UTC, FIRST, now)
        .unwrap()
        .unwrap();
    let claimed = claim_due(&tx, "a1", FIRST, &due, now, &TimeZone::UTC)
        .unwrap()
        .unwrap();
    assert_eq!(claimed.status, AutomationRunStatus::Pending);
    recover(&tx, FIRST + 10 * HOUR_MS).unwrap();
    assert_eq!(
        run(&tx, &claimed.id).unwrap().status,
        AutomationRunStatus::Skipped
    );
}
