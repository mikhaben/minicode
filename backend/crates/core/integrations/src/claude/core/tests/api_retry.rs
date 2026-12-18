use super::*;

use std::time::Duration;

fn api_retry(attempt: u64, status: Value) -> Value {
    json!({"type":"system","subtype":"api_retry","attempt":attempt,"max_retries":10,
        "retry_delay_ms":526,"error_status":status,"error":"unknown","session_id":SID})
}

fn status_texts(fx: &Effects) -> Vec<String> {
    fx.signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::Status { text }) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn retrying_core() -> (Core, Instant) {
    let mut core = running(SID);
    feed(&mut core, &[cli_state("running"), main_init()]);
    let start = Instant::now();
    let mut fx = Effects::default();
    core.line(&api_retry(1, Value::Null), start, &mut fx);
    (core, start)
}

fn failed_message(fx: &Effects) -> Option<String> {
    fx.signals.iter().find_map(|signal| match signal {
        HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Failed { message, .. },
        } => Some(message.clone()),
        _ => None,
    })
}

#[test]
fn an_unreachable_api_is_reported_instead_of_a_silent_turn() {
    let mut core = running(SID);
    feed(&mut core, &[cli_state("running"), main_init()]);
    let transport = feed(&mut core, &[api_retry(1, Value::Null)]);
    assert_eq!(
        status_texts(&transport),
        ["Can't reach Claude. Check your internet connection; retrying."]
    );
    let limited = feed(&mut core, &[api_retry(2, json!(429))]);
    assert_eq!(
        status_texts(&limited),
        ["Claude is rate limited; retrying."]
    );
    let server = feed(&mut core, &[api_retry(3, json!(529))]);
    assert_eq!(status_texts(&server), ["Claude API error 529; retrying."]);
}

#[test]
fn a_turn_stuck_retrying_fails_when_the_retry_window_ends() {
    let (mut core, start) = retrying_core();
    assert_eq!(
        core.retry_deadline(),
        Some(start + Duration::from_secs(600))
    );
    let mut early = Effects::default();
    core.tick(start + Duration::from_secs(599), &mut early);
    assert_eq!(failed_message(&early), None);
    let mut late = Effects::default();
    core.tick(start + Duration::from_secs(600), &mut late);
    let message = failed_message(&late).expect("the turn fails at the window");
    assert!(message.contains("retry_window=10m"), "{message}");
    assert!(
        late.writes.iter().any(
            |line| line.pointer("/request/subtype").and_then(Value::as_str) == Some("interrupt")
        ),
        "{:?}",
        late.writes
    );
    assert_eq!(core.retry_deadline(), None);
}

#[test]
fn a_turn_that_recovers_is_not_failed_by_the_old_window() {
    let (mut core, start) = retrying_core();
    feed(
        &mut core,
        &[
            json!({"type":"assistant","session_id":SID,"parent_tool_use_id":null,
            "message":{"model":"claude-haiku-5-5","id":"msg_1","role":"assistant",
            "content":[{"type":"text","text":"back"}]}}),
        ],
    );
    assert_eq!(core.retry_deadline(), None);
    let mut fx = Effects::default();
    core.tick(start + Duration::from_secs(700), &mut fx);
    assert_eq!(failed_message(&fx), None);
}

#[test]
fn a_settled_turn_leaves_no_retry_window_behind() {
    let (mut core, _) = retrying_core();
    let mut fx = Effects::default();
    core.exited(TurnOutcome::Cancelled, &mut fx);
    assert_eq!(core.retry_deadline(), None);
}
