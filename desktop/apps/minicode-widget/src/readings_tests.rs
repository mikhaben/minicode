use std::collections::{BTreeMap, HashMap};

use minicode_app_client::rules::accounts::{self as rules, LoginProvider};
use minicode_protocol::accounts::{AccountsSnapshot, UsageReport};
use serde_json::json;

use super::*;

const NOW: i64 = 100_000_000_000;
const HOUR: i64 = 3_600_000;

fn account(
    id: &str,
    places: &[&str],
    status: &str,
    email: Option<&str>,
    name: Option<&str>,
) -> serde_json::Value {
    json!({
        "id": id, "provider": "claude", "kind": "oauth", "identityKey": format!("key-{id}"),
        "identity": { "email": email, "name": name, "plan": "default_claude_max_20x" },
        "placeIds": places, "createdAt": 0, "pooled": true, "status": status,
    })
}

fn place(id: &str, holds: &str) -> serde_json::Value {
    json!({
        "id": id, "provider": "claude", "path": format!("/Users/u/{id}"), "native": true,
        "liveSessions": 0, "login": { "kind": "oauth", "accountId": holds },
        "harness": "claude", "label": id, "spawnable": true,
    })
}

fn snapshot(places: Vec<serde_json::Value>, accounts: Vec<serde_json::Value>) -> AccountsSnapshot {
    serde_json::from_value(json!({
        "places": places, "accounts": accounts, "manager": { "status": "managing" },
    }))
    .expect("snapshot fixture")
}

fn report(
    windows: serde_json::Value,
    failure: Option<(&str, &str)>,
    fetched_at: i64,
) -> UsageReport {
    serde_json::from_value(json!({
        "windows": windows, "resets": [],
        "failure": failure.map(|(reason, message)| json!({ "reason": reason, "message": message })),
        "fetchedAt": fetched_at,
    }))
    .expect("report fixture")
}

fn windows() -> serde_json::Value {
    json!([
        { "kind": "weekly", "label": "Weekly", "usedPercent": 70.0, "windowMinutes": 10080 },
        { "kind": "modelWeekly", "model": "Fable", "label": "Fable weekly", "usedPercent": 90.0, "windowMinutes": 10080 },
        { "kind": "session", "label": "5-hour", "usedPercent": 40.0, "windowMinutes": 300 },
    ])
}

fn readings(
    snapshot: &AccountsSnapshot,
    usage: &[(&str, UsageReport)],
    labels: &[(&str, &str)],
    connected: bool,
) -> Vec<Reading> {
    let usage: HashMap<String, UsageReport> = usage
        .iter()
        .map(|(account, report)| (format!("claude:pool:{account}"), report.clone()))
        .collect();
    let labels: BTreeMap<String, String> = labels
        .iter()
        .map(|(id, label)| (rules::account_label_key(id), (*label).to_owned()))
        .collect();
    let view = rules::provider_logins_view(LoginProvider::Claude, Some(snapshot), &usage, &labels);
    collect(&view, NOW, connected)
}

#[test]
fn readings_name_logins_as_minicode_does() {
    let snapshot = snapshot(
        Vec::new(),
        vec![
            account("a", &[], "ok", Some("me@example.com"), Some("Me")),
            account("b", &[], "ok", Some("b@example.com"), None),
        ],
    );
    let read = readings(&snapshot, &[], &[("a", "Work")], true);
    assert_eq!(read[0].name, "Work");
    assert_eq!(read[0].email.as_deref(), Some("me@example.com"));
    assert_eq!(read[0].plan.as_deref(), Some("Ultra"));
    assert_eq!(read[1].name, "b@example.com");
    assert_eq!(read[1].email, None);
    assert_eq!(read[0].key.to_string(), "claude:a");
}

#[test]
fn readings_keep_minicode_window_identity_and_pick_the_shortest_account_limit() {
    let snapshot = snapshot(Vec::new(), vec![account("a", &[], "ok", None, None)]);
    let read = readings(&snapshot, &[("a", report(windows(), None, NOW))], &[], true);
    let ids: Vec<&str> = read[0]
        .meters
        .iter()
        .map(|meter| meter.id.as_str())
        .collect();
    assert_eq!(ids, ["weekly:", "modelWeekly:Fable", "session:"]);
    assert_eq!(
        read[0].primary().map(|meter| meter.id.as_str()),
        Some("session:")
    );
    assert_eq!(
        read[0].most_used().map(|meter| meter.id.as_str()),
        Some("modelWeekly:Fable")
    );
    assert_eq!(read[0].state, ReadState::Live);
}

#[test]
fn readings_turn_a_failed_read_stale_only_after_five_hours() {
    let snapshot = snapshot(
        Vec::new(),
        vec![
            account("recent", &[], "ok", None, None),
            account("old", &[], "ok", None, None),
        ],
    );
    let offline = Some(("unreachable", "Offline"));
    let read = readings(
        &snapshot,
        &[
            ("recent", report(windows(), offline, NOW - 4 * HOUR)),
            ("old", report(windows(), offline, NOW - 6 * HOUR)),
        ],
        &[],
        true,
    );
    let recent = read
        .iter()
        .find(|reading| reading.key.account_id == "recent");
    let old = read.iter().find(|reading| reading.key.account_id == "old");
    assert!(recent.is_some_and(|reading| !reading.stale() && !reading.inactive()));
    assert!(old.is_some_and(|reading| reading.stale() && reading.inactive()));
}

#[test]
fn readings_mark_inactive_what_minicode_cannot_read_but_not_a_lost_connection() {
    let snapshot = snapshot(
        Vec::new(),
        vec![
            account("live", &[], "ok", None, None),
            account("unreadable", &[], "ok", None, None),
            account("signed-out", &[], "reconnect", None, None),
            account("restricted", &[], "ok", None, None),
        ],
    );
    let usage = [
        ("live", report(windows(), None, NOW)),
        (
            "unreadable",
            report(json!([]), Some(("unreachable", "Offline")), NOW),
        ),
        ("signed-out", report(windows(), None, NOW)),
        (
            "restricted",
            report(windows(), Some(("accountRestricted", "Restricted")), NOW),
        ),
    ];
    for connected in [true, false] {
        let read = readings(&snapshot, &usage, &[], connected);
        let mut inactive: Vec<&str> = read
            .iter()
            .filter(|reading| reading.inactive())
            .map(|reading| reading.key.account_id.as_str())
            .collect();
        inactive.sort_unstable();
        assert_eq!(inactive, ["restricted", "signed-out", "unreadable"]);
        assert_eq!(read.iter().all(Reading::stale), !connected);
    }
    let read = readings(&snapshot, &usage, &[], true);
    let restricted = read
        .iter()
        .find(|reading| reading.key.account_id == "restricted");
    assert!(restricted.is_some_and(|reading| reading.meters.is_empty()));
}

#[test]
fn readings_read_a_login_through_the_folder_that_runs_it() {
    let snapshot = snapshot(
        vec![place("default", "a")],
        vec![
            account("a", &["default"], "ok", None, None),
            account("b", &[], "ok", None, None),
        ],
    );
    let read = readings(&snapshot, &[], &[], true);
    assert!(read[0].active);
    assert_eq!(read[0].places, ["Claude Code"]);
    assert!(!read[1].active);
    assert_eq!(read[1].places, ["Parked"]);
}

#[test]
fn readings_ring_keys_round_trip_and_refuse_junk() {
    let key: RingKey = "codex:acc-1".parse().expect("ring key");
    assert_eq!(key.provider, LoginProvider::Codex);
    assert_eq!(key.to_string(), "codex:acc-1");
    for junk in ["", "claude", "claude:", "hermes:a"] {
        assert!(junk.parse::<RingKey>().is_err(), "{junk}");
    }
}
