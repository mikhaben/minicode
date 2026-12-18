use std::sync::Arc;

use minicode_app_client::rules::session_turns::{Turn, Turns, group_turns};
use minicode_protocol::sessions::{Block, Session};
use serde_json::json;

fn block(value: serde_json::Value) -> Arc<Block> {
    Arc::new(serde_json::from_value(value).expect("a block"))
}

fn session(busy: bool) -> Session {
    serde_json::from_value(json!({
        "id": "s", "cwd": "/w", "harness": "claude", "model": "claude:opus-5-5",
        "modelSettings": {}, "runtimeMode": "supervised", "title": "T", "busy": busy,
    }))
    .expect("a session")
}

fn same(a: &Turn, b: &Turn) -> bool {
    match (a, b) {
        (Turn::User(a), Turn::User(b)) => Arc::ptr_eq(a, b),
        (Turn::Agent(a), Turn::Agent(b)) => Arc::ptr_eq(a, b),
        _ => false,
    }
}

fn ids(turns: &Turns) -> Vec<&str> {
    turns.list().iter().map(Turn::id).collect()
}

mod session_turns {
    use super::*;

    #[test]
    fn an_unchanged_transcript_keeps_its_turn_list() {
        let blocks = vec![
            block(
                json!({ "id": "u1", "role": "user", "text": "One", "turn": { "runId": "r1", "state": "settled" } }),
            ),
            block(json!({ "id": "a1", "role": "assistant", "text": "Done one." })),
        ];
        let turns = group_turns(&blocks, &session(false), None);
        let again = group_turns(&blocks.clone(), &session(false), Some(&turns));
        assert!(Arc::ptr_eq(turns.list(), again.list()));
    }

    #[test]
    fn an_append_replaces_only_the_turn_it_touches() {
        let mut blocks = vec![
            block(
                json!({ "id": "u1", "role": "user", "text": "One", "turn": { "runId": "r1", "state": "settled" } }),
            ),
            block(json!({ "id": "a1", "role": "assistant", "text": "Done one." })),
            block(
                json!({ "id": "u2", "role": "user", "text": "Two", "turn": { "runId": "r2", "state": "running" } }),
            ),
            block(json!({ "id": "a2", "role": "assistant", "text": "Working", "streaming": true })),
        ];
        let turns = group_turns(&blocks, &session(true), None);
        blocks[3] = block(
            json!({ "id": "a2", "role": "assistant", "text": "Working on it", "streaming": true }),
        );
        let next = group_turns(&blocks, &session(true), Some(&turns));
        assert!(!Arc::ptr_eq(turns.list(), next.list()));
        assert_eq!(ids(&next), ["user:u1", "agent:u1", "user:u2", "agent:u2"]);
        for index in 0..3 {
            assert!(
                same(&turns.list()[index], &next.list()[index]),
                "turn {index}"
            );
        }
        assert!(!same(&turns.list()[3], &next.list()[3]));
        let settled = group_turns(&blocks, &session(false), Some(&next));
        assert!(same(&settled.list()[0], &next.list()[0]));
        assert!(!same(&settled.list()[3], &next.list()[3]));
    }

    #[test]
    fn a_steer_keeps_the_segments_it_did_not_touch() {
        let mut blocks = vec![
            block(
                json!({ "id": "ask", "role": "user", "text": "Build it", "turn": { "runId": "r", "state": "running" } }),
            ),
            block(json!({ "id": "a1", "role": "assistant", "text": "Starting." })),
            block(json!({ "id": "steer", "role": "user", "text": "Smaller" })),
            block(
                json!({ "id": "a2", "role": "assistant", "text": "Switching", "streaming": true }),
            ),
        ];
        let turns = group_turns(&blocks, &session(true), None);
        assert_eq!(
            ids(&turns),
            ["user:ask", "agent:ask", "user:steer", "agent:steer"]
        );
        let again = group_turns(&blocks, &session(true), Some(&turns));
        assert!(Arc::ptr_eq(turns.list(), again.list()));
        blocks[3] = block(
            json!({ "id": "a2", "role": "assistant", "text": "Switching now", "streaming": true }),
        );
        let next = group_turns(&blocks, &session(true), Some(&turns));
        assert!(same(&turns.list()[0], &next.list()[0]));
        assert!(same(&turns.list()[2], &next.list()[2]));
        assert!(!same(&turns.list()[3], &next.list()[3]));
    }
}

mod usage_limit_turns {
    use super::*;
    use minicode_app_client::rules::accounts::{LimitMessage, TurnUsageLimit, turn_usage_limit};

    const CODEX_LIMIT: &str = "You've hit your usage limit. Try again at 7:27 PM.";

    fn limit_of(turn: serde_json::Value, last: serde_json::Value) -> Option<TurnUsageLimit> {
        let blocks = vec![
            block(json!({ "id": "u", "role": "user", "text": "Go", "turn": turn })),
            block(json!({ "id": "a", "role": "assistant", "text": "Reply before the limit." })),
            block(last),
        ];
        let turns = group_turns(&blocks, &session(false), None);
        match &turns.list()[1] {
            Turn::Agent(agent) => turn_usage_limit(agent),
            Turn::User(_) => panic!("an agent turn"),
        }
    }

    fn limited(state: &str) -> serde_json::Value {
        json!({ "runId": "r", "state": state,
                "quota": { "reason": "usageLimit", "resetsAt": 1_900_000_000_000_i64 } })
    }

    fn error_line() -> serde_json::Value {
        json!({ "id": "e", "role": "system", "text": CODEX_LIMIT, "notice": "error" })
    }

    #[test]
    fn the_harness_limit_line_is_the_turn_s_last_block_when_the_daemon_recorded_the_limit() {
        assert_eq!(
            limit_of(limited("settled"), error_line()),
            Some(TurnUsageLimit {
                resets_at: Some(1_900_000_000_000),
                account_id: None,
                window: None,
                message: Some(LimitMessage {
                    block_id: "e".to_owned(),
                    text: CODEX_LIMIT.to_owned(),
                }),
            })
        );
        let claude = json!({ "id": "c", "role": "assistant",
                             "text": "You've hit your limit · resets 3am (Europe/Sofia)" });
        assert_eq!(
            limit_of(limited("settled"), claude)
                .and_then(|limit| limit.message)
                .map(|message| message.block_id),
            Some("c".to_owned())
        );
    }

    #[test]
    fn the_title_names_the_limit_from_the_provider_s_words_then_from_the_recorded_window() {
        let title = |window: serde_json::Value, text: &str| {
            let turn = json!({ "runId": "r", "state": "settled",
                "quota": { "reason": "usageLimit", "window": window } });
            let last = json!({ "id": "c", "role": "assistant", "text": text });
            limit_of(turn, last).expect("a limit").title()
        };
        let worded = |name: &str| format!("You've hit your {name}limit · resets 3am");
        for (window, text, expected) in [
            (json!(null), worded("5-hour "), "5-hour limit reached"),
            (
                json!("modelWeekly"),
                worded("Fable "),
                "Fable limit reached",
            ),
            (json!("weekly"), worded(""), "Weekly limit reached"),
            (json!("session"), worded("usage "), "5-hour limit reached"),
            (json!(null), worded(""), "Usage limit reached"),
        ] {
            assert_eq!(title(window, &text), expected, "{text}");
        }
    }

    #[test]
    fn a_long_real_answer_that_mentions_the_limit_wording_stays_the_turn_s_reply() {
        let answer = json!({ "id": "f", "role": "assistant", "text":
            "The banner now shows when usage limit reached comes back from the provider.\n\n\
             I added a test for the reset line and checked the footer colours." });
        let limit =
            limit_of(limited("settled"), answer).expect("the recorded limit keeps its card");
        assert_eq!(limit.message, None);
        let one_long_line = json!({ "id": "f", "role": "assistant",
            "text": format!("Usage limit reached handling: {}", "details ".repeat(30)) });
        let limit = limit_of(limited("settled"), one_long_line).expect("the card stays");
        assert_eq!(limit.message, None);
    }

    #[test]
    fn a_real_final_answer_on_a_limited_turn_stays_the_turn_s_reply() {
        let answer = json!({ "id": "f", "role": "assistant",
                             "text": "All tests pass; the fix is in place." });
        let limit =
            limit_of(limited("settled"), answer).expect("the recorded limit keeps its card");
        assert_eq!(limit.message, None);
    }

    #[test]
    fn limit_wording_without_the_daemon_s_limit_record_stays_ordinary_text() {
        let unlimited = json!({ "runId": "r", "state": "settled" });
        assert_eq!(limit_of(unlimited, error_line()), None);
        let blocked = json!({ "runId": "r", "state": "settled",
                              "quota": { "reason": "accountBlocked" } });
        assert_eq!(limit_of(blocked, error_line()), None);
        assert_eq!(limit_of(limited("failed"), error_line()), None);
    }
}
