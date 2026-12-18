use std::collections::HashSet;

use jiff::civil::date;
use jiff::tz::TimeZone;
use minicode_app_client::rules::session_filters::{
    ActivityRow, SessionSidebarFilters, SessionStatusFilter, SessionTimeFilter, StatusSets,
    harnesses_in_sessions, keeps_archive, keeps_harness, keeps_status, keeps_time, project_working,
    time_filter_start,
};
use minicode_protocol::HarnessId;
use minicode_protocol::sessions::HostSessionSummary;
use serde_json::json;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

fn summary(id: &str, harness: &str, updated_at: i64, archived: bool) -> HostSessionSummary {
    serde_json::from_value(json!({
        "id": id, "projectId": "p1", "revision": 1, "status": "idle", "createdAt": 1,
        "updatedAt": updated_at, "title": id, "harness": harness, "cwd": "/tmp/project",
        "model": "", "runtimeMode": "supervised", "archived": archived,
    }))
    .expect("a valid summary")
}

fn zone() -> TimeZone {
    TimeZone::get("Europe/Prague").expect("the bundled zone")
}

fn local_ms(year: i16, month: i8, day: i8, hour: i8) -> i64 {
    date(year, month, day)
        .at(hour, 0, 0, 0)
        .to_zoned(zone())
        .expect("a local time")
        .timestamp()
        .as_millisecond()
}

fn ids(rows: &[HostSessionSummary], keep: impl Fn(&HostSessionSummary) -> bool) -> Vec<&str> {
    rows.iter()
        .filter(|row| keep(row))
        .map(|row| row.id.as_str())
        .collect()
}

fn set(ids: &[&str]) -> HashSet<String> {
    ids.iter().map(|id| (*id).to_owned()).collect()
}

mod session_filters {
    use super::*;

    #[test]
    fn hidden_harnesses_leave_the_list() {
        let rows = [
            summary("a1", "codex", 1, false),
            summary("a2", "claude", 1, false),
        ];
        let hidden = [HarnessId::new("codex")];
        assert_eq!(ids(&rows, |row| keeps_harness(row, &hidden)), ["a2"]);
    }

    #[test]
    fn today_keeps_rows_updated_since_local_midnight() {
        let now = local_ms(2026, 8, 25, 15);
        let rows = [
            summary("a1", "codex", now - 60_000, false),
            summary("a2", "codex", now - 8 * DAY_MS, false),
        ];
        let start = time_filter_start(SessionTimeFilter::Today, now, &zone());
        assert_eq!(start, local_ms(2026, 8, 25, 0));
        assert_eq!(
            ids(&rows, |row| keeps_time(
                row,
                SessionTimeFilter::Today,
                start
            )),
            ["a1"]
        );
    }

    #[test]
    fn the_last_seven_days_keep_a_six_day_old_row() {
        let now = local_ms(2026, 8, 25, 15);
        let rows = [
            summary("a1", "codex", now - 6 * DAY_MS, false),
            summary("a2", "codex", now - 10 * DAY_MS, false),
        ];
        let start = time_filter_start(SessionTimeFilter::LastWeek, now, &zone());
        assert_eq!(
            ids(&rows, |row| keeps_time(
                row,
                SessionTimeFilter::LastWeek,
                start
            )),
            ["a1"]
        );
        assert!(keeps_time(&rows[1], SessionTimeFilter::All, start));
    }

    #[test]
    fn status_filters_match_any_selected_status() {
        let rows = [
            summary("a1", "codex", 1, false),
            summary("a2", "codex", 1, false),
            summary("a3", "codex", 1, false),
        ];
        let (busy, approval, done) = (set(&["a1"]), set(&["a2"]), set(&["a3"]));
        let sets = StatusSets {
            busy: &busy,
            approval: &approval,
            done: &done,
        };
        let working = SessionStatusFilter {
            working: true,
            ..SessionStatusFilter::default()
        };
        assert_eq!(ids(&rows, |row| keeps_status(row, working, &sets)), ["a1"]);
        let either = SessionStatusFilter {
            needs_approval: true,
            ..working
        };
        assert_eq!(
            ids(&rows, |row| keeps_status(row, either, &sets)),
            ["a1", "a2"]
        );
        assert_eq!(
            ids(&rows, |row| keeps_status(
                row,
                SessionStatusFilter::default(),
                &sets
            )),
            ["a1", "a2", "a3"]
        );
    }

    #[test]
    fn archived_rows_show_only_when_asked_for() {
        let rows = [
            summary("live", "codex", 1, false),
            summary("old", "codex", 1, true),
        ];
        assert_eq!(ids(&rows, |row| keeps_archive(row, false)), ["live"]);
        assert_eq!(ids(&rows, |row| keeps_archive(row, true)), ["old"]);
    }

    #[test]
    fn the_defaults_are_inactive_and_any_set_filter_is_active() {
        assert!(!SessionSidebarFilters::default().is_active());
        let week = SessionSidebarFilters {
            time: SessionTimeFilter::LastWeek,
            ..SessionSidebarFilters::default()
        };
        assert!(week.is_active());
    }

    #[test]
    fn keeps_applies_every_filter_together() {
        let now = local_ms(2026, 8, 25, 15);
        let rows = [
            summary("kept", "claude", now, false),
            summary("archived", "claude", now, true),
            summary("hidden", "codex", now, false),
            summary("stale", "claude", now - 2 * DAY_MS, false),
        ];
        let filters = SessionSidebarFilters {
            hidden_harnesses: vec![HarnessId::new("codex")],
            time: SessionTimeFilter::Today,
            ..SessionSidebarFilters::default()
        };
        let empty = HashSet::new();
        let sets = StatusSets {
            busy: &empty,
            approval: &empty,
            done: &empty,
        };
        let start = time_filter_start(filters.time, now, &zone());
        assert_eq!(ids(&rows, |row| filters.keeps(row, start, &sets)), ["kept"]);
    }

    #[test]
    fn harnesses_in_sessions_follow_the_harness_order() {
        let rows = [
            summary("a", "pi", 1, false),
            summary("b", "claude", 1, false),
            summary("c", "pi", 1, false),
        ];
        let found = harnesses_in_sessions(&rows);
        let found: Vec<&str> = found.iter().map(|harness| harness.as_str()).collect();
        assert_eq!(found, ["claude", "pi"]);
    }

    #[test]
    fn time_filters_round_trip_their_stored_words() {
        for filter in SessionTimeFilter::ALL {
            assert_eq!(SessionTimeFilter::parse(filter.as_str()), Some(filter));
        }
        assert_eq!(SessionTimeFilter::parse("1y"), None);
    }
}

fn tree_row(id: &str, parent: Option<&str>, extra: serde_json::Value) -> HostSessionSummary {
    let mut row = json!({
        "id": id, "projectId": "p1", "revision": 1, "status": "idle", "createdAt": 1,
        "updatedAt": 1, "title": id, "harness": "claude", "cwd": "/tmp/project",
        "model": "", "runtimeMode": "supervised", "parentSessionId": parent,
    });
    row.as_object_mut()
        .expect("an object")
        .extend(extra.as_object().expect("extra fields").clone());
    serde_json::from_value(row).expect("a valid summary")
}

#[test]
fn a_project_works_while_a_listed_root_or_any_agent_below_it_works_without_waiting_on_you() {
    let working = |rows: &[HostSessionSummary]| {
        let all: Vec<&HostSessionSummary> = rows.iter().collect();
        project_working(rows, &[], &all)
    };
    let idle_parent = tree_row("parent", None, json!({}));
    let child = |extra| tree_row("child", Some("parent"), extra);
    let grandchild = tree_row("grandchild", Some("child"), json!({ "status": "running" }));
    assert!(!working(&[idle_parent.clone(), child(json!({}))]));
    assert!(working(&[
        idle_parent.clone(),
        child(json!({ "status": "running" }))
    ]));
    assert!(working(&[
        idle_parent.clone(),
        child(json!({})),
        grandchild
    ]));
    assert!(working(&[
        idle_parent.clone(),
        child(json!({ "backgroundTasks": 1 }))
    ]));
    assert!(!working(&[
        idle_parent.clone(),
        child(json!({ "status": "running", "needsInput": true }))
    ]));
    assert!(working(&[tree_row(
        "solo",
        None,
        json!({ "backgroundTasks": 2 })
    )]));
}

#[test]
fn an_agent_only_the_machines_active_feed_holds_still_keeps_its_project_working() {
    let parent = tree_row("parent", None, json!({}));
    let rows = [parent.clone()];
    let all: Vec<&HostSessionSummary> = rows.iter().collect();
    let agent = |at_work, revision| ActivityRow {
        id: "agent".into(),
        revision,
        parent_session_id: Some("parent".into()),
        at_work,
    };
    assert!(!project_working(&rows, &[], &all));
    assert!(project_working(&rows, &[agent(true, 1)], &all));
    assert!(!project_working(&rows, &[agent(false, 1)], &all));
    let stale = ActivityRow {
        id: "parent".into(),
        revision: 0,
        parent_session_id: None,
        at_work: true,
    };
    assert!(
        !project_working(&rows, &[stale], &all),
        "an older active row never overrides the listed one"
    );
}
