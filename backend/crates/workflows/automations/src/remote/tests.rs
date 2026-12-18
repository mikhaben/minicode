use super::*;

fn turn(id: &str, run: &str, state: &str, continued_as: Option<&str>) -> Value {
    let model = |id: &str| json!({ "harness": "claude", "id": id, "name": id });
    let fallback = continued_as.map(|next| {
        json!({ "reason": "overloaded", "from": model("claude:sonnet-5"),
                "to": model("claude:haiku-5-5"), "continuedAs": next })
    });
    json!({ "role": "user", "id": id, "text": "Say hello",
            "turn": { "runId": run, "state": state, "fallback": fallback } })
}

fn session(blocks: Vec<Value>, queued: &[String]) -> Session {
    let queued: Vec<Value> = queued
        .iter()
        .map(|id| json!({ "id": id, "text": "Continue from where you left off." }))
        .collect();
    serde_json::from_value(json!({
        "id": "s1", "harness": "claude", "model": "claude:haiku-5-5", "modelSettings": {},
        "runtimeMode": "supervised", "title": "Daily", "cwd": "/project",
        "blocks": blocks, "queuedMessages": queued,
    }))
    .unwrap()
}

#[test]
fn a_look_follows_the_continue_to_its_end() {
    let session = session(
        vec![
            turn("send", "r1", "failed", Some("continue")),
            turn("continue", "r2", "settled", None),
        ],
        &[],
    );
    let Look::Continued(links, end) = followed(&session, "send") else {
        panic!("the look didn't follow the fallback");
    };
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].0.continued_as, "continue");
    assert_eq!(links[0].1, fallback_continue_id("s1", "r1"));
    assert!(matches!(*end, Look::Ended(TurnState::Settled, None)));
}

#[test]
fn a_queued_continue_keeps_the_run_running() {
    let queued = fallback_continue_id("s1", "r1");
    let anchor = queued_turn_anchor("s1", &queued);
    let session = session(vec![turn("send", "r1", "failed", Some(&anchor))], &[queued]);
    let Look::Continued(_, end) = followed(&session, "send") else {
        panic!("the look didn't follow the fallback");
    };
    assert!(matches!(*end, Look::Running));
}

#[test]
fn a_continue_still_queued_after_the_run_moved_to_it_keeps_the_run_running() {
    let queued = fallback_continue_id("s1", "r1");
    let anchor = queued_turn_anchor("s1", &queued);
    let session = session(vec![turn("send", "r1", "failed", Some(&anchor))], &[queued]);
    assert!(matches!(followed(&session, &anchor), Look::Running));
}

#[test]
fn a_continue_gone_from_the_queue_is_unobservable() {
    let session = session(vec![turn("send", "r1", "failed", Some("continue"))], &[]);
    let Look::Continued(_, end) = followed(&session, "send") else {
        panic!("the look didn't follow the fallback");
    };
    assert!(matches!(*end, Look::Unobservable(_)));
}

#[test]
fn a_looping_chain_ends() {
    let session = session(
        vec![
            turn("send", "r1", "failed", Some("continue")),
            turn("continue", "r2", "failed", Some("send")),
        ],
        &[],
    );
    let Look::Continued(links, end) = followed(&session, "send") else {
        panic!("the look didn't follow the fallback");
    };
    assert_eq!(links.len(), 2);
    assert!(matches!(*end, Look::Ended(TurnState::Failed, None)));
}
