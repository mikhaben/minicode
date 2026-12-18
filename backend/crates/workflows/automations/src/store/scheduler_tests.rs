use rusqlite::Connection;
use serde_json::{Value, json};

use super::*;
use crate::schedule::{due_occurrences, reanchored, validate_trigger};
use minicode_protocol::HarnessId;

const HOUR_MS: i64 = 3_600_000;
const FIRST: i64 = 497_500 * HOUR_MS;

fn ms(text: &str) -> i64 {
    text.parse::<Timestamp>().unwrap().as_millisecond()
}

pub(super) fn database() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(minicode_sessions::SCHEMA).unwrap();
    conn.execute_batch(crate::SCHEMA).unwrap();
    conn
}

fn automation(fields: Value) -> Automation {
    let mut definition = json!({
        "id": "a1", "name": "Hourly", "prompt": "Check", "harness": "claude",
        "model": "claude:sonnet-5", "cwd": "/tmp/project", "workspaceMode": "current",
        "scheduleKind": "hourly", "minute": 0, "time": "09:00",
        "dayOfWeek": 1, "missedRunGraceMinutes": 0, "enabled": true, "nextRunAt": FIRST,
        "app": "minicode", "createdAt": 0, "updatedAt": 0,
    });
    for (key, value) in fields.as_object().unwrap() {
        definition[key] = value.clone();
    }
    if !fields.as_object().unwrap().contains_key("triggers") {
        definition["triggers"] = json!([{
            "id": "time", "kind": "time", "scheduleKind": definition["scheduleKind"],
            "minute": definition["minute"], "time": definition["time"],
            "dayOfWeek": definition["dayOfWeek"],
        }]);
    }
    serde_json::from_value(definition).unwrap()
}

fn tick(tx: &Transaction<'_>, zone: &TimeZone, now: i64) -> Option<AutomationRun> {
    let automation = get(tx, "a1").unwrap();
    let expected = automation.next_run_at?;
    let triggers = automation_triggers(&automation.definition);
    let due = due_occurrences(&triggers, zone, expected, now).unwrap()?;
    claim_due(tx, "a1", expected, &due, now, zone).unwrap()
}

fn statuses(tx: &Transaction<'_>) -> Vec<(AutomationRunStatus, i64)> {
    let mut found: Vec<_> = runs(tx, "a1", None)
        .unwrap()
        .into_iter()
        .map(|run| (run.status, run.scheduled_for))
        .collect();
    found.sort_by_key(|(_, at)| *at);
    found
}

#[test]
fn a_run_failed_after_an_overlap_skip_remains_the_last_run_summary() {
    let mut conn = database();
    let tx = conn.transaction().unwrap();
    let nine = ms("2026-10-10T09:00:00Z");
    let ten = ms("2026-10-10T10:00:00Z");
    write_automation(&tx, &automation(json!({ "nextRunAt": nine }))).unwrap();
    let first = tick(&tx, &TimeZone::UTC, nine).unwrap();
    transition(
        &tx,
        &first.id,
        &[AutomationRunStatus::Pending],
        AutomationRunStatus::Running,
        Some("s1"),
        None,
        nine,
    )
    .unwrap();
    let skipped = tick(&tx, &TimeZone::UTC, ten).unwrap();
    assert_eq!(skipped.status, AutomationRunStatus::Skipped);
    assert_eq!(skipped.error.as_deref(), Some(PREVIOUS_RUN_ACTIVE));
    assert_eq!(
        get(&tx, "a1").unwrap().last_run_status,
        Some(AutomationRunStatus::Running)
    );
    transition(
        &tx,
        &first.id,
        &[AutomationRunStatus::Running],
        AutomationRunStatus::Failed,
        None,
        Some("The session create failed."),
        ms("2026-10-10T10:30:00Z"),
    )
    .unwrap();
    let saved = list(&tx).unwrap().remove(0);
    assert_eq!(saved.last_run_at, Some(nine));
    assert_eq!(saved.last_run_status, Some(AutomationRunStatus::Failed));
    assert_eq!(
        saved.last_run_error.as_deref(),
        Some("The session create failed.")
    );
    assert_eq!(saved.last_session_id.as_deref(), Some("s1"));

    let late = tick(&tx, &TimeZone::UTC, ms("2026-10-10T11:02:00Z")).unwrap();
    assert_eq!(late.status, AutomationRunStatus::Skipped);
    assert_ne!(late.error.as_deref(), Some(PREVIOUS_RUN_ACTIVE));
    assert_eq!(get(&tx, "a1").unwrap().last_run_at, Some(late.created_at));

    tx.execute("DELETE FROM automation_runs WHERE id != ?1", [&skipped.id])
        .unwrap();
    let newer = AutomationRun {
        id: "newer-overlap".into(),
        created_at: ms("2026-10-10T12:00:00Z"),
        ..skipped
    };
    write_run(&tx, &newer).unwrap();
    let mut saved = get(&tx, "a1").unwrap();
    summarize(&tx, &mut saved).unwrap();
    assert_eq!(get(&tx, "a1").unwrap().last_run_at, Some(newer.created_at));
    assert_eq!(
        get(&tx, "a1").unwrap().last_run_status,
        Some(AutomationRunStatus::Skipped)
    );
    assert_eq!(
        get(&tx, "a1").unwrap().last_run_error.as_deref(),
        Some(PREVIOUS_RUN_ACTIVE)
    );
}

#[test]
fn scheduled_overlap_folds_skips_but_manual_runs_still_start() {
    let mut conn = database();
    let tx = conn.transaction().unwrap();
    write_automation(&tx, &automation(json!({}))).unwrap();
    let active = manual(&tx, "a1", AppId::MINICODE, FIRST - 1_000, &Reach::Any).unwrap();
    transition(
        &tx,
        &active.id,
        &[AutomationRunStatus::Pending],
        AutomationRunStatus::Running,
        Some("s1"),
        None,
        FIRST - 1_000,
    )
    .unwrap();
    let first = tick(&tx, &TimeZone::UTC, FIRST + 1_000).unwrap();
    assert_eq!(first.status, AutomationRunStatus::Skipped);
    assert_eq!(
        first.error.as_deref(),
        Some("The previous run was still running.")
    );
    let second = tick(&tx, &TimeZone::UTC, FIRST + HOUR_MS + 1_000).unwrap();
    assert_eq!(second.id, first.id);
    assert_eq!(
        second.missed,
        Some(MissedRuns {
            count: 2,
            capped: false,
            first: FIRST,
            last: FIRST + HOUR_MS
        })
    );
    assert_eq!(runs(&tx, "a1", None).unwrap().len(), 2);
    assert_eq!(
        get(&tx, "a1").unwrap().next_run_at,
        Some(FIRST + 2 * HOUR_MS)
    );
    let explicit = manual(
        &tx,
        "a1",
        AppId::MINICODE,
        FIRST + HOUR_MS + 2_000,
        &Reach::Any,
    )
    .unwrap();
    assert_eq!(explicit.status, AutomationRunStatus::Pending);
    let third = tick(&tx, &TimeZone::UTC, FIRST + 2 * HOUR_MS + 1_000).unwrap();
    assert_ne!(third.id, first.id);
    assert_eq!(third.missed.unwrap().count, 1);
}

#[test]
fn overlapping_catch_up_counts_every_slot_and_caps_folded_skips() {
    let mut conn = database();
    let tx = conn.transaction().unwrap();
    write_automation(&tx, &automation(json!({}))).unwrap();
    manual(&tx, "a1", AppId::MINICODE, FIRST - 1, &Reach::Any).unwrap();
    let skipped = tick(&tx, &TimeZone::UTC, FIRST + 99 * HOUR_MS + 1_000).unwrap();
    assert_eq!(skipped.status, AutomationRunStatus::Skipped);
    assert_eq!(skipped.missed.unwrap().count, 100);
    let folded = tick(&tx, &TimeZone::UTC, FIRST + 100 * HOUR_MS + 1_000).unwrap();
    assert_eq!(folded.id, skipped.id);
    assert_eq!(
        folded.missed,
        Some(MissedRuns {
            count: 100,
            capped: true,
            first: FIRST,
            last: FIRST + 100 * HOUR_MS
        })
    );
}

#[test]
fn two_ticks_claim_one_occurrence_once() {
    let mut conn = database();
    let tx = conn.transaction().unwrap();
    write_automation(&tx, &automation(json!({}))).unwrap();
    let triggers = automation_triggers(&automation(json!({})).definition);
    let now = FIRST + 1_000;
    let due = due_occurrences(&triggers, &TimeZone::UTC, FIRST, now)
        .unwrap()
        .unwrap();
    let first = claim_due(&tx, "a1", FIRST, &due, now, &TimeZone::UTC).unwrap();
    assert_eq!(
        first.map(|run| (run.status, run.scheduled_for)),
        Some((AutomationRunStatus::Pending, FIRST))
    );
    assert_eq!(
        claim_due(&tx, "a1", FIRST, &due, now, &TimeZone::UTC).unwrap(),
        None
    );
    let later = FIRST + HOUR_MS + 1_000;
    let stale = due_occurrences(&triggers, &TimeZone::UTC, FIRST, later)
        .unwrap()
        .unwrap();
    assert_eq!(
        claim_due(&tx, "a1", FIRST, &stale, later, &TimeZone::UTC).unwrap(),
        None
    );
    assert_eq!(statuses(&tx), [(AutomationRunStatus::Pending, FIRST)]);
    assert_eq!(get(&tx, "a1").unwrap().next_run_at, Some(FIRST + HOUR_MS));
}

#[test]
fn a_sleep_runs_only_the_latest_occurrence_and_only_within_its_grace() {
    let mut conn = database();
    let tx = conn.transaction().unwrap();
    let latest = FIRST + 5 * HOUR_MS;

    write_automation(&tx, &automation(json!({}))).unwrap();
    let ran = tick(&tx, &TimeZone::UTC, latest + 10_000).unwrap();
    assert_eq!(
        (ran.status, ran.scheduled_for),
        (AutomationRunStatus::Pending, latest)
    );
    let skipped = runs(&tx, "a1", None)
        .unwrap()
        .into_iter()
        .find(|run| run.status == AutomationRunStatus::Skipped)
        .unwrap();
    assert_eq!(
        skipped.missed,
        Some(MissedRuns {
            count: 5,
            capped: false,
            first: FIRST,
            last: FIRST + 4 * HOUR_MS,
        })
    );
    delete(&tx, "a1", AppId::MINICODE).unwrap();

    write_automation(&tx, &automation(json!({}))).unwrap();
    let late = tick(&tx, &TimeZone::UTC, latest + 61_000).unwrap();
    assert_eq!(late.status, AutomationRunStatus::Skipped);
    assert_eq!(
        late.missed.map(|missed| (missed.count, missed.last)),
        Some((6, latest))
    );
    assert!(
        !statuses(&tx)
            .iter()
            .any(|(status, _)| *status == AutomationRunStatus::Pending)
    );
    assert_eq!(get(&tx, "a1").unwrap().next_run_at, Some(latest + HOUR_MS));
    delete(&tx, "a1", AppId::MINICODE).unwrap();

    write_automation(&tx, &automation(json!({ "missedRunGraceMinutes": 5 }))).unwrap();
    let graced = tick(&tx, &TimeZone::UTC, latest + 61_000).unwrap();
    assert_eq!(
        (graced.status, graced.scheduled_for),
        (AutomationRunStatus::Pending, latest)
    );
}

#[test]
fn a_restart_interrupts_the_running_run_and_claims_nothing_twice() {
    let mut conn = database();
    let tx = conn.transaction().unwrap();
    write_automation(&tx, &automation(json!({}))).unwrap();
    let due = due_occurrences(
        &automation_triggers(&automation(json!({})).definition),
        &TimeZone::UTC,
        FIRST,
        FIRST + 1_000,
    )
    .unwrap()
    .unwrap();
    let claimed = claim_due(&tx, "a1", FIRST, &due, FIRST + 1_000, &TimeZone::UTC)
        .unwrap()
        .unwrap();
    transition(
        &tx,
        &claimed.id,
        &[AutomationRunStatus::Pending],
        AutomationRunStatus::Running,
        Some("s1"),
        None,
        FIRST + 2_000,
    )
    .unwrap()
    .unwrap();
    let waiting = manual(&tx, "a1", AppId::MINICODE, FIRST + 3_000, &Reach::Any).unwrap();

    recover(&tx, FIRST + 10 * HOUR_MS).unwrap();
    let interrupted = run(&tx, &claimed.id).unwrap();
    assert_eq!(
        (interrupted.status, interrupted.error.as_deref()),
        (
            AutomationRunStatus::Interrupted,
            Some("Run was interrupted by a backend restart.")
        )
    );
    assert_eq!(
        run(&tx, &waiting.id).unwrap().status,
        AutomationRunStatus::Pending
    );
    assert_eq!(
        claim_due(&tx, "a1", FIRST, &due, FIRST + 10 * HOUR_MS, &TimeZone::UTC).unwrap(),
        None
    );
}

#[test]
fn restart_keeps_only_remote_runs_with_both_observation_ids() {
    let mut conn = database();
    let tx = conn.transaction().unwrap();
    write_automation(&tx, &automation(json!({}))).unwrap();
    let mut cases = Vec::new();
    for (remote, session, anchor) in [
        (true, true, true),
        (true, false, false),
        (true, true, false),
        (true, false, true),
        (false, true, true),
    ] {
        let pending = manual(&tx, "a1", AppId::MINICODE, FIRST, &Reach::Any).unwrap();
        transition(
            &tx,
            &pending.id,
            &[AutomationRunStatus::Pending],
            AutomationRunStatus::Running,
            session.then_some("s1"),
            None,
            FIRST,
        )
        .unwrap();
        if remote {
            assert!(freeze_environment(&tx, &pending.id, "remote1").unwrap());
        }
        if anchor {
            tx.execute(
                "UPDATE automation_runs SET send_command_id = 'send1' WHERE id = ?1",
                [&pending.id],
            )
            .unwrap();
        }
        cases.push((pending.id, remote && session && anchor));
    }
    let watched = remote_watches(&tx).unwrap();
    assert_eq!(watched.len(), 1);
    assert_eq!(watched[0].run_id, cases[0].0);
    recover(&tx, FIRST + HOUR_MS).unwrap();
    for (id, observable) in &cases {
        let saved = run(&tx, id).unwrap();
        if *observable {
            assert_eq!(saved.status, AutomationRunStatus::Running);
            assert_eq!(saved.completed_at, None);
            assert_eq!(saved.error, None);
        } else {
            assert_eq!(saved.status, AutomationRunStatus::Interrupted);
            assert_eq!(saved.error.as_deref(), Some(INTERRUPTED_BY_RESTART));
        }
    }
    assert_eq!(remote_watches(&tx).unwrap()[0].run_id, cases[0].0);
}

#[test]
fn a_daily_run_happens_once_across_each_dst_change() {
    let zone = TimeZone::get("America/New_York").unwrap();
    let mut conn = database();
    let tx = conn.transaction().unwrap();

    let first = ms("2026-11-01T05:30:00Z");
    write_automation(
        &tx,
        &automation(json!({ "scheduleKind": "daily", "time": "01:30", "nextRunAt": first })),
    )
    .unwrap();
    assert!(tick(&tx, &zone, first + 1_000).is_some());
    let next = get(&tx, "a1").unwrap().next_run_at.unwrap();
    assert_eq!(next, ms("2026-11-02T06:30:00Z"));
    let repeated = ms("2026-11-01T06:30:00Z") + 1_000;
    assert_eq!(tick(&tx, &zone, repeated), None);
    let triggers = automation_triggers(&get(&tx, "a1").unwrap().definition);
    assert_eq!(reanchored(&triggers, &zone, next, repeated).unwrap(), None);
    assert_eq!(statuses(&tx).len(), 1);
    delete(&tx, "a1", AppId::MINICODE).unwrap();

    let before = ms("2026-03-07T07:30:00Z");
    write_automation(
        &tx,
        &automation(json!({ "scheduleKind": "daily", "time": "02:30", "nextRunAt": before })),
    )
    .unwrap();
    assert!(tick(&tx, &zone, before + 1_000).is_some());
    let shifted = get(&tx, "a1").unwrap().next_run_at.unwrap();
    assert_eq!(shifted, ms("2026-03-08T07:30:00Z"));
    let triggers = automation_triggers(&get(&tx, "a1").unwrap().definition);
    assert_eq!(
        reanchored(&triggers, &zone, shifted, shifted - 1).unwrap(),
        None
    );
    assert!(tick(&tx, &zone, shifted + 1_000).is_some());
    assert_eq!(
        get(&tx, "a1").unwrap().next_run_at,
        Some(ms("2026-03-09T06:30:00Z"))
    );
}

#[test]
fn moving_the_next_run_is_a_compare_and_swap() {
    let mut conn = database();
    let tx = conn.transaction().unwrap();
    write_automation(&tx, &automation(json!({}))).unwrap();
    let moved_to = FIRST + 7 * HOUR_MS;
    assert!(!reanchor(&tx, "a1", FIRST + 1, moved_to).unwrap());
    assert_eq!(get(&tx, "a1").unwrap().next_run_at, Some(FIRST));
    assert!(reanchor(&tx, "a1", FIRST, moved_to).unwrap());
    assert_eq!(get(&tx, "a1").unwrap().next_run_at, Some(moved_to));
    let triggers = automation_triggers(&automation(json!({})).definition);
    let due = due_occurrences(&triggers, &TimeZone::UTC, FIRST, FIRST + 1_000)
        .unwrap()
        .unwrap();
    assert_eq!(
        claim_due(&tx, "a1", FIRST, &due, FIRST + 1_000, &TimeZone::UTC).unwrap(),
        None
    );
}

#[test]
fn an_event_is_claimed_once_even_after_its_run_is_trimmed() {
    let mut conn = database();
    let tx = conn.transaction().unwrap();
    write_automation(
        &tx,
        &automation(json!({
            "triggers": [{ "kind": "github", "event": "pull_request.opened" }],
        })),
    )
    .unwrap();
    let claim = EventClaim {
        key: "github:o/r:pr:1:opened".to_owned(),
        source: AutomationTriggerKind::Github,
        event: "pull_request.opened".to_owned(),
        at: FIRST,
        prompt: "Review it".to_owned(),
        linked_work_item: None,
    };
    let first = claim_event(&tx, "a1", &claim, FIRST).unwrap().unwrap();
    let again = claim_event(&tx, "a1", &claim, FIRST + 1_000)
        .unwrap()
        .unwrap();
    assert_eq!(again.id, first.id);
    assert_eq!(runs(&tx, "a1", None).unwrap().len(), 1);

    tx.execute("DELETE FROM automation_runs WHERE id = ?1", [&first.id])
        .unwrap();
    assert_eq!(claim_event(&tx, "a1", &claim, FIRST + 2_000).unwrap(), None);
    assert!(runs(&tx, "a1", None).unwrap().is_empty());
}

fn on_events(tx: &Transaction<'_>) {
    write_automation(
        tx,
        &automation(json!({
            "triggers": [{"id": "e", "kind": "github", "event": "issue_opened"}],
            "nextRunAt": null,
        })),
    )
    .unwrap();
}

fn claim_issue(tx: &Transaction<'_>, number: u64, now: i64) -> AutomationRun {
    let claim = EventClaim {
        key: format!("github:issue:o/r:{number}"),
        source: AutomationTriggerKind::Github,
        event: "issue_opened".to_owned(),
        at: now,
        prompt: format!("Issue {number}"),
        linked_work_item: None,
    };
    claim_event(tx, "a1", &claim, now).unwrap().unwrap()
}

fn issue_of(run: &AutomationRun) -> u64 {
    let key = run.event_key.as_deref().unwrap();
    key.rsplit(':').next().unwrap().parse().unwrap()
}

fn in_status(tx: &Transaction<'_>, status: AutomationRunStatus) -> Vec<u64> {
    let mut issues: Vec<u64> = runs(tx, "a1", None)
        .unwrap()
        .iter()
        .filter(|run| run.status == status)
        .map(issue_of)
        .collect();
    issues.sort_unstable();
    issues
}

fn end(tx: &Transaction<'_>, run: &AutomationRun, status: AutomationRunStatus, now: i64) {
    transition(
        tx,
        &run.id,
        &[AutomationRunStatus::Pending, AutomationRunStatus::Running],
        status,
        None,
        None,
        now,
    )
    .unwrap()
    .unwrap();
}

#[test]
fn three_event_runs_are_active_and_each_end_moves_the_oldest_waiting_one() {
    let mut conn = database();
    let tx = conn.transaction().unwrap();
    on_events(&tx);
    let claimed: Vec<AutomationRun> = (1..=10).map(|n| claim_issue(&tx, n, FIRST)).collect();
    assert_eq!(in_status(&tx, AutomationRunStatus::Pending), [1, 2, 3]);
    assert_eq!(
        in_status(&tx, AutomationRunStatus::Waiting),
        [4, 5, 6, 7, 8, 9, 10]
    );
    assert!(
        unfinished(&tx)
            .unwrap()
            .iter()
            .all(|run| run.status == AutomationRunStatus::Pending)
    );

    let again = claim_issue(&tx, 9, FIRST + 1);
    assert_eq!(again.id, claimed[8].id);
    assert_eq!(again.status, AutomationRunStatus::Waiting);
    assert_eq!(runs(&tx, "a1", None).unwrap().len(), 10);

    assert!(
        !promote_all_waiting(&tx, FIRST + 2).unwrap(),
        "no slot is free"
    );
    assert_eq!(in_status(&tx, AutomationRunStatus::Pending), [1, 2, 3]);

    end(&tx, &claimed[0], AutomationRunStatus::Succeeded, FIRST + 3);
    assert_eq!(in_status(&tx, AutomationRunStatus::Pending), [2, 3, 4]);
    end(&tx, &claimed[1], AutomationRunStatus::Failed, FIRST + 4);
    assert_eq!(in_status(&tx, AutomationRunStatus::Pending), [3, 4, 5]);
    let eleventh = claim_issue(&tx, 11, FIRST + 5);
    assert_eq!(eleventh.status, AutomationRunStatus::Waiting);
}

#[test]
fn past_a_hundred_waiting_an_item_records_a_skipped_run_naming_the_limit() {
    let mut conn = database();
    let tx = conn.transaction().unwrap();
    on_events(&tx);
    for number in 1..=103 {
        claim_issue(&tx, number, FIRST);
    }
    assert_eq!(in_status(&tx, AutomationRunStatus::Waiting).len(), 100);
    for number in 104..=107 {
        let skipped = claim_issue(&tx, number, FIRST + 1);
        assert_eq!(skipped.status, AutomationRunStatus::Skipped);
        assert!(skipped.completed_at.is_some());
        let text = skipped.error.unwrap();
        assert!(
            text.ends_with("max_pending_event_runs=100, asked for 101"),
            "{text}"
        );
    }
    assert_eq!(in_status(&tx, AutomationRunStatus::Waiting).len(), 100);
    assert_eq!(in_status(&tx, AutomationRunStatus::Pending).len(), 3);
}

#[test]
fn waiting_event_runs_skip_no_scheduled_occurrence() {
    let mut conn = database();
    let tx = conn.transaction().unwrap();
    write_automation(
        &tx,
        &automation(json!({
            "triggers": [
                {"id": "e", "kind": "github", "event": "issue_opened"},
                {"id": "t", "kind": "time", "scheduleKind": "hourly", "minute": 0,
                 "time": "09:00", "dayOfWeek": 1},
            ],
        })),
    )
    .unwrap();
    let claimed: Vec<AutomationRun> = (1..=4).map(|n| claim_issue(&tx, n, FIRST - 10)).collect();
    for run in &claimed[..3] {
        tx.execute(
            "UPDATE automation_runs SET status = 'succeeded' WHERE id = ?1",
            [&run.id],
        )
        .unwrap();
    }
    assert_eq!(in_status(&tx, AutomationRunStatus::Waiting), [4]);
    let scheduled = tick(&tx, &TimeZone::UTC, FIRST + 1_000).unwrap();
    assert_eq!(scheduled.status, AutomationRunStatus::Pending);
    assert_eq!(scheduled.trigger, AutomationRunTrigger::Scheduled);
}

#[test]
fn a_backlog_keeps_the_finished_runs_in_the_history() {
    let mut conn = database();
    let tx = conn.transaction().unwrap();
    on_events(&tx);
    let first = claim_issue(&tx, 1, FIRST);
    end(&tx, &first, AutomationRunStatus::Failed, FIRST + 1);
    for number in 2..=110 {
        claim_issue(&tx, number, FIRST + 2);
    }
    assert_eq!(in_status(&tx, AutomationRunStatus::Failed), [1]);
    assert_eq!(in_status(&tx, AutomationRunStatus::Waiting).len(), 100);
}

#[test]
fn the_summary_shows_a_failure_with_waiting_runs_behind_it() {
    let mut conn = database();
    let tx = conn.transaction().unwrap();
    on_events(&tx);
    let claimed: Vec<AutomationRun> = (1..=2).map(|n| claim_issue(&tx, n, FIRST)).collect();
    for (at, run) in claimed.iter().enumerate() {
        let at = i64::try_from(at).unwrap();
        end(&tx, run, AutomationRunStatus::Failed, FIRST + 1 + at);
    }
    for number in 3..=9 {
        claim_issue(&tx, number, FIRST + 10);
    }
    let summary = get(&tx, "a1").unwrap();
    assert_eq!(summary.last_run_status, Some(AutomationRunStatus::Failed));
}

#[test]
fn turning_the_automation_off_ends_its_waiting_runs() {
    let mut conn = database();
    let tx = conn.transaction().unwrap();
    on_events(&tx);
    for number in 1..=5 {
        claim_issue(&tx, number, FIRST);
    }
    let definition = AutomationUpsert {
        enabled: false,
        ..get(&tx, "a1").unwrap().definition
    };
    let saved = upsert(
        &tx,
        definition.clone(),
        AppId::MINICODE,
        true,
        FIRST + 1,
        &TimeZone::UTC,
    )
    .unwrap();
    assert!(!saved.definition.enabled);
    assert!(in_status(&tx, AutomationRunStatus::Waiting).is_empty());
    assert_eq!(in_status(&tx, AutomationRunStatus::Cancelled), [4, 5]);

    let on = AutomationUpsert {
        enabled: true,
        ..definition
    };
    upsert(&tx, on, AppId::MINICODE, true, FIRST + 2, &TimeZone::UTC).unwrap();
    assert!(!promote_all_waiting(&tx, FIRST + 3).unwrap());
}

#[test]
fn recovery_fills_free_slots_and_counts_remote_work_still_running() {
    let mut conn = database();
    let tx = conn.transaction().unwrap();
    on_events(&tx);
    let claimed: Vec<AutomationRun> = (1..=6).map(|n| claim_issue(&tx, n, FIRST)).collect();
    for run in &claimed[..3] {
        transition(
            &tx,
            &run.id,
            &[AutomationRunStatus::Pending],
            AutomationRunStatus::Running,
            Some("somewhere"),
            None,
            FIRST,
        )
        .unwrap()
        .unwrap();
    }
    for (run, machine) in claimed[..2].iter().zip(["m1", "m2"]) {
        assert!(freeze_environment(&tx, &run.id, machine).unwrap());
        assert!(record_send(&tx, &run.id, "somewhere", &CommandId("send".to_owned())).unwrap());
    }
    recover(&tx, FIRST + 1).unwrap();
    assert_eq!(in_status(&tx, AutomationRunStatus::Running), [1, 2]);
    assert_eq!(in_status(&tx, AutomationRunStatus::Interrupted), [3]);
    assert_eq!(in_status(&tx, AutomationRunStatus::Pending), [4]);
    assert_eq!(in_status(&tx, AutomationRunStatus::Waiting), [5, 6]);
}

#[test]
fn a_damaged_waiting_row_does_not_fail_the_end_of_a_run() {
    let mut conn = database();
    let tx = conn.transaction().unwrap();
    on_events(&tx);
    let claimed: Vec<AutomationRun> = (1..=4).map(|n| claim_issue(&tx, n, FIRST)).collect();
    tx.execute(
        "UPDATE automation_runs SET run = 'not json' WHERE id = ?1",
        [&claimed[3].id],
    )
    .unwrap();
    end(&tx, &claimed[0], AutomationRunStatus::Succeeded, FIRST + 1);
    let status: String = tx
        .query_row(
            "SELECT status FROM automation_runs WHERE id = ?1",
            [&claimed[3].id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(status, "interrupted");
}

#[tokio::test]
async fn concurrent_claims_keep_to_the_limit() {
    let dir = std::env::temp_dir().join(format!("mc-automations-{}", Uuid::new_v4().simple()));
    std::fs::create_dir(&dir).unwrap();
    let store = Store::open(
        &dir.join("host.db"),
        &[minicode_platform::store::ModuleSchema {
            id: "automations",
            schema: crate::SCHEMA,
            migrations: &[],
        }],
    )
    .unwrap();
    write(&store, |tx| {
        on_events(tx);
        Ok(())
    })
    .await
    .unwrap();
    let claims = (1..=10).map(|number| write(&store, move |tx| Ok(claim_issue(tx, number, FIRST))));
    let claimed = futures::future::join_all(claims).await;
    let pending = claimed
        .iter()
        .filter(|run| run.as_ref().unwrap().status == AutomationRunStatus::Pending)
        .count();
    assert_eq!(pending, 3);
    std::fs::remove_dir_all(&dir).unwrap();
}

fn assert_limit(error: BackendError, message: &str) {
    assert_eq!(error.code, ErrorCode::LimitExceeded, "{}", error.message);
    assert_eq!(error.message, message);
}

#[test]
fn each_automation_limit_refuses_naming_itself() {
    let known = KnownIds {
        harnesses: [HarnessId::new("claude")].into_iter().collect(),
    };
    let base = automation(json!({})).definition;
    let forges =
        minicode_forges::Forges::new(Vec::new(), tokio_util::sync::CancellationToken::new());
    validate_upsert(&base, &known, &forges).unwrap();
    let time = AutomationTrigger {
        kind: AutomationTriggerKind::Time,
        ..serde_json::from_value(json!({ "kind": "time", "scheduleKind": "hourly" })).unwrap()
    };
    let cases = [
        (
            AutomationUpsert {
                name: "n".repeat(201),
                ..base.clone()
            },
            "max_automation_name=200, asked for 201",
        ),
        (
            AutomationUpsert {
                prompt: "p".repeat(256_001),
                ..base.clone()
            },
            "max_automation_prompt=256000, asked for 256001",
        ),
        (
            AutomationUpsert {
                worktree_cwd: "w".repeat(1_001),
                ..base.clone()
            },
            "max_automation_worktree_cwd=1000, asked for 1001",
        ),
        (
            AutomationUpsert {
                session_folder_id: "f".repeat(81),
                ..base.clone()
            },
            "max_automation_folder_id=80, asked for 81",
        ),
        (
            AutomationUpsert {
                trigger_event: "e".repeat(201),
                ..base.clone()
            },
            "max_trigger_event=200, asked for 201",
        ),
        (
            AutomationUpsert {
                triggers: vec![time.clone(); 21],
                ..base.clone()
            },
            "max_automation_triggers=20, asked for 21",
        ),
    ];
    for (input, limit) in cases {
        let error = validate_upsert(&input, &known, &forges).unwrap_err();
        assert_limit(error, &format!("The automation is too large: {limit}"));
    }

    let trigger = |fields: Value| -> AutomationTrigger {
        let mut value = json!({ "kind": "github", "event": "pull_request.opened" });
        for (key, field) in fields.as_object().unwrap() {
            value[key] = field.clone();
        }
        serde_json::from_value(value).unwrap()
    };
    validate_trigger(&trigger(json!({}))).unwrap();
    let cases = [
        (
            json!({ "event": "e".repeat(201) }),
            "max_trigger_event=200, asked for 201",
        ),
        (
            json!({ "repos": vec!["o/r"; 51] }),
            "max_trigger_repos=50, asked for 51",
        ),
        (
            json!({ "repos": ["r".repeat(401)] }),
            "max_trigger_repo=400, asked for 401",
        ),
        (
            json!({ "repo": "r".repeat(401) }),
            "max_trigger_repo=400, asked for 401",
        ),
        (
            json!({ "branch": "b".repeat(401) }),
            "max_trigger_branch=400, asked for 401",
        ),
        (
            json!({ "actor": "a".repeat(201) }),
            "max_trigger_actor=200, asked for 201",
        ),
    ];
    for (fields, limit) in cases {
        let error = validate_trigger(&trigger(fields)).unwrap_err();
        assert_limit(
            error,
            &format!("the automation trigger is too large: {limit}"),
        );
    }
}

#[test]
fn a_command_id_past_128_characters_is_refused_naming_the_limit() {
    let run = |id_chars: usize| AutomationRun {
        automation_id: "a".repeat(id_chars),
        trigger: AutomationRunTrigger::Scheduled,
        scheduled_for: FIRST,
        ..claim_run()
    };
    assert_eq!(
        automation_command_id(&run(92), "")
            .unwrap()
            .0
            .chars()
            .count(),
        128
    );
    assert_limit(
        automation_command_id(&run(93), "").unwrap_err(),
        "The automation's command id is too long: max_command_id=128, asked for 129",
    );
}

fn claim_run() -> AutomationRun {
    let mut conn = database();
    let tx = conn.transaction().unwrap();
    write_automation(&tx, &automation(json!({}))).unwrap();
    manual(&tx, "a1", AppId::MINICODE, FIRST, &Reach::Any).unwrap()
}
