use minicode_connection::testing::run_terminal_input_trace;
use serde_json::{Value, json};

fn trace(steps: Value) -> Vec<Vec<Value>> {
    serde_json::from_value(run_terminal_input_trace(&steps).expect("trace runs")).expect("effects")
}

fn sent(effects: &[Value]) -> Vec<(u64, String)> {
    effects
        .iter()
        .filter_map(|effect| {
            let input = effect.get("input")?;
            Some((input["seq"].as_u64()?, input["text"].as_str()?.to_owned()))
        })
        .collect()
}

fn opened() -> Value {
    json!([
        { "do": "subscribe", "id": "v", "terminal": "t" },
        { "do": "snapshot", "id": "v", "applied": 0, "started": true },
    ])
}

fn with(steps: Value) -> Value {
    let mut all = opened().as_array().cloned().unwrap_or_default();
    all.extend(steps.as_array().cloned().unwrap_or_default());
    Value::Array(all)
}

#[test]
fn writes_across_a_disconnect_reach_the_shell_once_and_in_order() {
    let effects = trace(with(json!([
        { "do": "write", "id": "v", "text": "a" },
        { "do": "write", "id": "v", "text": "b" },
        { "do": "snapshot", "id": "v", "applied": 1 },
    ])));
    assert_eq!(sent(&effects[4]), vec![(2, "b".into())]);
}

#[test]
fn a_forgotten_stream_reports_unknown_after_replay_and_resends_nothing() {
    let effects = trace(with(json!([
        { "do": "write", "id": "v", "text": "ls" },
        { "do": "snapshot", "id": "v", "applied": 0, "started": true },
        { "do": "snapshot", "id": "v", "generation": 2, "applied": 0, "started": true, "replayBytes": 2 },
        { "do": "replay", "id": "v", "text": "$ " },
    ])));
    assert!(
        effects[4]
            .iter()
            .all(|effect| effect.get("input").is_none())
    );
    assert_eq!(
        effects[5],
        vec![
            json!({ "replay": { "id": "v", "text": "$ " } }),
            json!({ "lost": { "id": "v", "fate": "unknown", "bytes": 2 } }),
        ]
    );
}

#[test]
fn a_gone_terminal_reports_undelivered_now_and_for_later_writes() {
    let effects = trace(with(json!([
        { "do": "write", "id": "v", "text": "a" },
        { "do": "event", "id": "v", "ack": { "seq": 1, "applied": 0 }, "refused": { "code": "not_found", "message": "gone", "retryable": false, "uncertain": false } },
        { "do": "write", "id": "v", "text": "bc" },
    ])));
    assert_eq!(
        effects[3],
        vec![json!({ "lost": { "id": "v", "fate": "undelivered", "bytes": 1 } })]
    );
    assert_eq!(
        effects[4],
        vec![json!({ "lost": { "id": "v", "fate": "undelivered", "bytes": 2 } })]
    );
}

#[test]
fn a_replaced_attachments_events_are_ignored() {
    let effects = trace(with(json!([
        { "do": "write", "id": "v", "text": "a" },
        { "do": "snapshot", "id": "v", "applied": 0, "started": true },
        { "do": "event", "id": "v", "generation": 1, "exit": { "code": 0, "signal": null } },
    ])));
    assert!(effects[4].is_empty());
}

#[test]
fn a_gap_resends_at_once_and_another_refusal_waits_a_second() {
    let refusal = |reason: &str| json!({ "code": "conflict", "reason": reason, "message": "m", "retryable": false, "uncertain": false });
    let effects = trace(with(json!([
        { "do": "write", "id": "v", "text": "a" },
        { "do": "write", "id": "v", "text": "b" },
        { "do": "event", "id": "v", "ack": { "seq": 2, "applied": 1 }, "refused": refusal("input_gap") },
        { "do": "event", "id": "v", "ack": { "seq": 2, "applied": 1 }, "refused": refusal("busy") },
        { "do": "tick", "ms": 999 },
        { "do": "tick", "ms": 1 },
    ])));
    assert_eq!(sent(&effects[4]), vec![(2, "b".into())]);
    assert!(effects[5].is_empty() && effects[6].is_empty());
    assert_eq!(sent(&effects[7]), vec![(2, "b".into())]);
}

#[test]
fn a_reply_while_disconnected_is_dropped_for_good() {
    let effects = trace(json!([
        { "do": "subscribe", "id": "v", "terminal": "t" },
        { "do": "reply", "id": "v", "text": "early" },
        { "do": "snapshot", "id": "v", "applied": 0, "started": true },
    ]));
    assert!(effects[1].is_empty() && effects[2].iter().all(|e| e.get("input").is_none()));
}

#[test]
fn snapshot_replay_and_exit_keep_their_order() {
    let effects = trace(json!([
        { "do": "subscribe", "id": "v", "terminal": "t" },
        { "do": "snapshot", "id": "v", "applied": 0, "started": true, "replayBytes": 1 },
        { "do": "replay", "id": "v", "text": "x" },
        { "do": "event", "id": "v", "exit": { "code": 0, "signal": null } },
    ]));
    let kinds: Vec<&str> = effects[1..]
        .iter()
        .flatten()
        .filter_map(|e| e.as_object()?.keys().next().map(String::as_str))
        .collect();
    assert_eq!(kinds, ["snapshot", "replay", "event"]);
}

#[test]
fn forget_cancels_a_pending_retry() {
    let effects = trace(with(json!([
        { "do": "write", "id": "v", "text": "a" },
        { "do": "event", "id": "v", "ack": { "seq": 1, "applied": 0 }, "refused": { "code": "busy", "message": "m", "retryable": false, "uncertain": false } },
        { "do": "forget", "terminal": "t" },
        { "do": "tick", "ms": 5000 },
    ])));
    assert!(effects[5].is_empty());
}

#[test]
fn a_five_mebibyte_write_fails_naming_the_limit_and_the_ask() {
    let effects = trace(with(
        json!([{ "do": "write", "id": "v", "size": 5_242_880 }]),
    ));
    let limit = &effects[2][0]["refused"]["limit"];
    assert_eq!(limit["name"], "terminal_write_bytes");
    assert_eq!(limit["max"], 4_194_304);
    assert_eq!(limit["actual"], 5_242_880);
}
