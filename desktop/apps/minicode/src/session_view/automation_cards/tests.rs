use serde_json::{Value, json};

use super::*;

fn automation(id: &str, extra: Value) -> Automation {
    let mut base = json!({
        "id": id, "name": format!("Job {id}"), "prompt": "Summarise",
        "harness": "claude", "model": "opus", "cwd": "/w/atlas",
        "workspaceMode": "current", "runtimeMode": "full-access", "scheduleKind": "daily",
        "minute": 0, "time": "09:00", "dayOfWeek": 1, "missedRunGraceMinutes": 720,
        "triggers": [{ "kind": "time", "scheduleKind": "daily", "time": "09:00" }],
        "targetSessionId": "t1", "app": "minicode", "createdAt": 1, "updatedAt": 1
    });
    base.as_object_mut()
        .expect("an object")
        .extend(extra.as_object().expect("an object").clone());
    serde_json::from_value(base).expect("a synthetic automation")
}

fn lost(id: &str) -> Automation {
    automation(
        id,
        json!({ "enabled": false, "pauseCause": "targetLost", "status": "brokenArchived" }),
    )
}

#[test]
fn an_archived_target_draws_one_card_naming_every_automation_paused_by_its_loss() {
    let rows = [
        lost("a"),
        lost("b"),
        automation("c", json!({ "enabled": false })),
        automation(
            "elsewhere",
            json!({ "targetSessionId": "t2", "enabled": false, "pauseCause": "targetLost" }),
        ),
    ];
    let SessionCards::Lost(card) = session_cards(&rows, "t1", true) else {
        panic!("one archived card")
    };
    assert_eq!(card.head, CardHead::SeveralPaused(2));
    assert_eq!(
        card.automations,
        [
            ("a".to_owned(), "Job a".to_owned()),
            ("b".to_owned(), "Job b".to_owned())
        ],
        "a hand-paused automation and another session's are not named"
    );
    let SessionCards::Lost(one) = session_cards(&rows[..1], "t1", true) else {
        panic!("one archived card")
    };
    assert_eq!(one.head, CardHead::Paused("Job a".into()));
}

#[test]
fn a_live_target_draws_one_card_per_undismissed_failure_and_none_once_healthy() {
    let failed = automation(
        "a",
        json!({ "status": "failed",
            "failure": { "runId": "r1", "at": 5, "reason": "Model overloaded", "sessionId": "run-1" } }),
    );
    let undelivered = automation(
        "b",
        json!({ "status": "failed",
            "failure": { "runId": "r2", "at": 6, "reason": "The run finished, but its result couldn\u{2019}t be added to Release prep: the session was busy", "undelivered": true } }),
    );
    let SessionCards::Failures(cards) = session_cards(
        &[failed.clone(), undelivered, automation("c", json!({}))],
        "t1",
        false,
    ) else {
        panic!("failure cards")
    };
    assert_eq!(cards.len(), 2);
    assert_eq!(cards[0].head, CardHead::Failed("Job a".into()));
    assert_eq!(cards[0].run_session.as_deref(), Some("run-1"));
    assert_eq!(cards[1].head, CardHead::NotArrived("Job b".into()));
    assert_eq!(
        failure_body(&cards[1], "today at 09:00"),
        "Its run today at 09:00 finished, but its result couldn\u{2019}t be added here. the session was busy The agent here didn\u{2019}t see it."
    );
    assert_eq!(
        session_cards(&[failed], "t1", true),
        SessionCards::None,
        "an archived target shows only the paused card"
    );
    assert_eq!(
        session_cards(&[automation("c", json!({}))], "t1", false),
        SessionCards::None
    );
}

#[test]
fn a_time_in_a_sentence_lowers_its_day_word_but_keeps_the_clock_and_a_month() {
    use crate::automations::spoken_time;
    assert_eq!(
        spoken_time("Yesterday at 4:00 PM", true),
        "yesterday at 4:00 PM"
    );
    assert_eq!(
        spoken_time("Yesterday at 4:00 PM", false),
        "Yesterday at 4:00 PM"
    );
    assert_eq!(spoken_time("Oct 8, 1:54 PM", true), "Oct 8, 1:54 PM");
}
