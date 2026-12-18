use minicode_connection::client_requests::{ClientRequests, Effect, Respond, Run};
use minicode_protocol::backend::{ClientReply, PendingClientRequest, PendingClientRequests};
use minicode_protocol::{ErrorCode, WireError};
use serde_json::json;

fn pending(ids: &[(&str, i64)]) -> PendingClientRequests {
    PendingClientRequests {
        requests: ids
            .iter()
            .map(|(id, expires_at)| PendingClientRequest {
                request_id: (*id).to_owned(),
                kind: "editorPreflight".into(),
                params: json!({ "paths": [] }),
                expires_at: *expires_at,
            })
            .collect(),
    }
}

fn runs(effects: Vec<Effect>) -> Vec<Run> {
    effects
        .into_iter()
        .map(|effect| match effect {
            Effect::Run(run) => run,
            Effect::Respond(respond) => panic!("expected a run, got {respond:?}"),
        })
        .collect()
}

fn respond(effect: Option<Effect>) -> Respond {
    match effect {
        Some(Effect::Respond(respond)) => respond,
        other => panic!("expected a respond, got {other:?}"),
    }
}

fn refusal() -> WireError {
    WireError {
        code: ErrorCode::BadRequest,
        reason: Some("invalid_result".into()),
        message: "result does not fit".into(),
        retryable: false,
        uncertain: false,
        limit: None,
        current: None,
    }
}

#[test]
fn an_expired_request_is_never_answered() {
    let mut requests = ClientRequests::new();
    requests.handle("editorPreflight", 9_500);
    let started = runs(requests.update(pending(&[("old", 9_000), ("edge", 9_500)]), 9_500));
    assert!(started.is_empty(), "{started:?}");
    let started = runs(requests.update(pending(&[("old", 9_000), ("live", 9_600)]), 9_500));
    assert_eq!(
        started
            .iter()
            .map(|run| run.ticket.request_id.as_str())
            .collect::<Vec<_>>(),
        ["live"]
    );
}

#[test]
fn a_refused_result_reruns_the_handler_with_the_refusal() {
    let mut requests = ClientRequests::new();
    requests.handle("editorPreflight", 0);
    let run = runs(requests.update(pending(&[("r1", 10)]), 0)).remove(0);
    assert_eq!(run.refused, None);
    let sent = respond(requests.handled(&run.ticket, Ok(json!({ "blockers": "wrong" }))));
    let rerun = runs(requests.responded(&sent.ticket, Err(refusal()), 0)).remove(0);
    assert_eq!(rerun.refused, Some(refusal()));
}

#[test]
fn a_reconnect_mid_answer_never_responds_on_the_new_generation() {
    let mut requests = ClientRequests::new();
    requests.handle("editorPreflight", 0);
    let first = runs(requests.update(pending(&[("r1", 10)]), 0)).remove(0);
    requests.dropped();
    assert!(requests.opened(0).is_empty());
    let again = runs(requests.update(pending(&[("r1", 10)]), 0)).remove(0);
    assert_eq!(requests.handled(&first.ticket, Ok(json!({}))), None);
    let sent = respond(requests.handled(&again.ticket, Ok(json!({ "blockers": [] }))));
    assert_eq!(sent.reply, ClientReply::Result(json!({ "blockers": [] })));
}

#[test]
fn a_withdrawn_request_ignores_its_late_answer() {
    let mut requests = ClientRequests::new();
    requests.handle("editorPreflight", 0);
    let run = runs(requests.update(pending(&[("r1", 10)]), 0)).remove(0);
    requests.update(pending(&[]), 0);
    let readded = runs(requests.update(pending(&[("r1", 10)]), 0));
    assert_eq!(readded.len(), 1);
    assert_eq!(requests.handled(&run.ticket, Ok(json!({}))), None);
}
