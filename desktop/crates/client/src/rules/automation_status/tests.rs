use jiff::civil::{Date, DateTime, Time};
use serde_json::{Value, json};

use super::*;

struct Plain;

impl DateText for Plain {
    fn date(&self, day: Date, _: bool) -> String {
        format!("{}/{}", day.month(), day.day())
    }
    fn weekday(&self, day: Date, _: bool) -> String {
        format!("{:?}", day.weekday())[..3].to_owned()
    }
    fn clock(&self, time: Time, _: ClockFormat) -> String {
        format!("{:02}:{:02}", time.hour(), time.minute())
    }
    fn date_time(&self, at: DateTime) -> String {
        at.to_string()
    }
}

fn merged(mut base: Value, extra: Value) -> Value {
    base.as_object_mut()
        .expect("an object")
        .extend(extra.as_object().expect("an object").clone());
    base
}

fn automation(extra: Value) -> Automation {
    serde_json::from_value(merged(
        json!({
            "id": "a1", "name": "Nightly triage", "prompt": "Triage",
            "harness": "claude", "model": "opus", "cwd": "/w/atlas",
            "workspaceMode": "current", "runtimeMode": "full-access", "scheduleKind": "daily",
            "minute": 0, "time": "09:00", "dayOfWeek": 1, "missedRunGraceMinutes": 720,
            "triggers": [{ "kind": "time", "scheduleKind": "daily", "time": "09:00" }],
            "app": "minicode", "createdAt": 1, "updatedAt": 1
        }),
        extra,
    ))
    .expect("a synthetic automation")
}

fn run(extra: Value) -> AutomationRun {
    serde_json::from_value(merged(
        json!({
            "id": "r1", "automationId": "a1", "trigger": "scheduled", "scheduledFor": 0,
            "createdAt": 1, "status": "succeeded"
        }),
        extra,
    ))
    .expect("a synthetic run")
}

fn look_of(row: &Automation) -> StatusLook {
    let tz = TimeZone::UTC;
    let text = Plain;
    automation_status_look(
        &StatusFacts::of(row),
        &Now {
            at_ms: 0,
            clock: ClockFormat::TwentyFourHour,
            tz: &tz,
            text: &text,
        },
    )
}

#[test]
fn an_archived_target_offers_unarchive_before_fix_and_a_deleted_one_does_not() {
    let target = |state: &str| {
        json!({ "status": format!("broken{state}"), "targetSessionId": "t1",
            "targetSession": { "sessionId": "t1", "title": "Release prep", "state": state.to_lowercase() } })
    };
    let archived = automation(target("Archived"));
    let banner = automation_banner(&archived, &look_of(&archived)).expect("a banner");
    assert_eq!(banner.title, "Paused: Release prep is archived");
    assert_eq!(
        banner.actions,
        [
            BannerAction::UnarchiveAndResume,
            BannerAction::Fix,
            BannerAction::AskAgent
        ]
    );
    let deleted = automation(target("Deleted"));
    let banner = automation_banner(&deleted, &look_of(&deleted)).expect("a banner");
    assert_eq!(banner.actions, [BannerAction::Fix, BannerAction::AskAgent]);
    assert!(look_of(&deleted).broken, "a lost target blocks Run now");
}

#[test]
fn a_failure_banner_offers_open_run_only_when_the_run_has_a_session() {
    let failed = |session: Value| {
        automation(json!({ "status": "failed",
            "failure": merged(json!({ "runId": "r1", "at": 5, "reason": "Model overloaded" }), session) }))
    };
    let with = failed(json!({ "sessionId": "run-1" }));
    let banner = automation_banner(&with, &look_of(&with)).expect("a banner");
    assert_eq!(banner.tone, AutomationTone::Error);
    assert_eq!(banner.meta, Some(BannerMeta::At(5)));
    assert_eq!(
        banner.actions,
        [BannerAction::OpenRun, BannerAction::AskAgent]
    );
    let without = failed(json!({}));
    let banner = automation_banner(&without, &look_of(&without)).expect("a banner");
    assert_eq!(banner.actions, [BannerAction::AskAgent]);
}

#[test]
fn a_plain_pause_or_a_healthy_automation_shows_no_banner() {
    for extra in [
        json!({ "status": "paused" }),
        json!({ "status": "ok", "nextRunAt": 60_000 }),
        json!({ "status": "running" }),
    ] {
        let row = automation(extra);
        assert_eq!(automation_banner(&row, &look_of(&row)), None);
    }
}

#[test]
fn a_run_without_a_session_shows_its_reason_and_opens_nothing() {
    let place = run_place(&run(
        json!({ "status": "skipped", "error": "Its session was deleted" }),
    ));
    assert_eq!(place.title, "Its session was deleted");
    assert!(place.reason);
    assert_eq!(place.opens, None);
}

#[test]
fn a_direct_run_opens_its_message_and_a_run_session_opens_the_session() {
    let session = json!({ "sessionId": "t1", "title": "Release prep", "state": "live" });
    let direct = run_place(&run(
        json!({ "path": "direct", "messageId": "m9", "session": session }),
    ));
    assert_eq!(
        direct.opens,
        Some(RunOpen {
            session_id: "t1".into(),
            message_id: Some("m9".into())
        })
    );
    let worked = run_place(&run(json!({ "path": "runSession", "messageId": "m9",
        "session": { "sessionId": "r1s", "title": "Nightly triage", "state": "live" } })));
    assert_eq!(
        worked.opens,
        Some(RunOpen {
            session_id: "r1s".into(),
            message_id: None
        }),
        "only a direct run points at a message"
    );
}

#[test]
fn a_deleted_run_session_is_named_but_not_clickable_and_an_archived_one_still_opens() {
    let deleted = run_place(&run(json!({ "path": "runSession",
        "session": { "sessionId": "s", "title": "Old", "state": "deleted" } })));
    assert_eq!(deleted.hint, Some("Session deleted"));
    assert_eq!(deleted.opens, None);
    let archived = run_place(&run(json!({ "path": "runSession",
        "session": { "sessionId": "s", "title": "Old", "state": "archived", "archivedBy": { "kind": "daemon" } } })));
    assert_eq!(archived.hint, Some("Archived automatically"));
    assert!(archived.opens.is_some());
}

#[test]
fn the_undelivered_run_reads_not_delivered_and_a_skipped_missed_run_reads_missed() {
    let row = automation(json!({ "status": "failed",
        "failure": { "runId": "r1", "at": 5, "reason": "x", "undelivered": true } }));
    assert_eq!(
        RunResult::of(&run(json!({})), row.failure.as_ref()),
        RunResult::NotDelivered
    );
    assert_eq!(
        RunResult::of(&run(json!({ "id": "r2" })), row.failure.as_ref()),
        RunResult::Succeeded,
        "only the failure's own run is undelivered"
    );
    let missed = run(json!({ "status": "skipped",
        "missed": { "count": 2, "capped": false, "first": 1, "last": 2 } }));
    assert_eq!(RunResult::of(&missed, None), RunResult::Missed);
}

#[test]
fn the_rail_dot_follows_the_newest_unseen_issue() {
    let rows = [
        automation(json!({ "issue": { "kind": "failure", "at": 10, "unseen": true } })),
        automation(json!({ "issue": { "kind": "lostTarget", "at": 20, "unseen": true } })),
        automation(json!({ "issue": { "kind": "failure", "at": 30, "unseen": false } })),
    ];
    assert_eq!(
        automations_dot(&rows),
        Some(AutomationIssueKind::LostTarget)
    );
    assert_eq!(
        automations_dot(&rows[2..]),
        None,
        "a seen issue leaves no dot"
    );
}

#[test]
fn a_fix_request_for_several_archived_automations_names_each_and_the_session() {
    let row = |name: &str| {
        automation(json!({ "name": name, "status": "brokenArchived",
            "targetSession": { "sessionId": "t", "title": "Release prep", "state": "archived" } }))
    };
    let (a, b, c) = (row("One"), row("Two"), row("Three"));
    let text = fix_request(&[&a, &b, &c], |_| String::new(), str::to_owned);
    let readable = crate::rules::automation_mentions::readable_text(&text);
    assert!(readable.starts_with("One, Two and Three are paused because Release prep"));
    assert_eq!(
        crate::rules::automation_mentions::mentioned_automations(&text).len(),
        1,
        "each row names its automation by mention; the fixture rows share one id"
    );
}
