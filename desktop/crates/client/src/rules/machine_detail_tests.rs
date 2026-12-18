use super::*;

fn machine(connection: &str, problem: Option<&str>, protocol: Option<u32>) -> Machine {
    serde_json::from_value(serde_json::json!({
        "id": "m1",
        "name": "Atlas",
        "ssh": { "target": "me@atlas" },
        "environmentId": "env-atlas",
        "target": "linux-x64",
        "createdAt": 1,
        "connection": connection,
        "protocol": protocol,
        "problem": problem.map(|kind| serde_json::json!({ "kind": kind, "message": "SSH said no" })),
    }))
    .expect("a machine")
}

fn note(state: DetailState, paired: bool, message: Option<&str>) -> Option<DetailNote> {
    detail_note(&NoteInput {
        state,
        paired,
        message,
        job: None,
        hub_name: "Studio",
        machine_name: "Atlas",
    })
}

#[test]
fn an_ssh_login_refusal_offers_reconnect_while_the_machine_stays_connected_to_the_bridge() {
    let refused = machine("offline", Some("host_key_refused"), None);
    assert_eq!(ssh_detail_state(&refused, true), DetailState::SignInRefused);
    assert_eq!(
        note(DetailState::SignInRefused, false, Some("SSH said no")),
        Some(DetailNote {
            text: "SSH said no".into(),
            tone: DetailTone::Bad,
            action: Some(DetailAction::Reconnect),
        })
    );
    let asks = machine("offline", Some("auth_refused"), None);
    assert_eq!(ssh_detail_state(&asks, true), DetailState::NeedsSignIn);
    assert_eq!(
        note(DetailState::NeedsSignIn, false, Some("SSH said no"))
            .map(|note| (note.tone, note.action)),
        Some((DetailTone::Warn, Some(DetailAction::Reconnect)))
    );
}

#[test]
fn ssh_states_follow_the_hub_disconnection_and_protocol_order() {
    assert_eq!(
        ssh_detail_state(&machine("disconnected", Some("auth_refused"), None), false),
        DetailState::Disconnected
    );
    assert_eq!(
        ssh_detail_state(&machine("connected", None, None), false),
        DetailState::Unavailable
    );
    assert_eq!(
        ssh_detail_state(&machine("offline", Some("protocol_mismatch"), None), true),
        DetailState::UpdateRequired
    );
    assert_eq!(
        ssh_detail_state(
            &machine("connected", None, Some(PROTOCOL_GENERATION + 1)),
            true
        ),
        DetailState::UpdateRequired
    );
    assert_eq!(
        ssh_detail_state(&machine("connected", None, Some(PROTOCOL_GENERATION)), true),
        DetailState::Connected
    );
    assert_eq!(
        ssh_detail_state(&machine("offline", None, None), true),
        DetailState::Offline
    );
}

#[test]
fn a_failed_or_reconnecting_paired_machine_offers_retry_with_its_reason() {
    let failed = LinkState::Failed {
        reason: "unavailable".into(),
        message: "No route to host".into(),
    };
    let (state, message) = peer_detail_state(true, Some(&failed));
    assert_eq!(state, DetailState::Unavailable);
    assert_eq!(
        note(state, true, message.as_deref()),
        Some(DetailNote {
            text: "No route to host".into(),
            tone: DetailTone::Bad,
            action: Some(DetailAction::Retry),
        })
    );
    let again = LinkState::Reconnecting {
        attempt: 3,
        message: "Connection reset!".into(),
    };
    let (state, message) = peer_detail_state(true, Some(&again));
    assert_eq!(state, DetailState::Reconnecting);
    assert_eq!(message.as_deref(), Some("Reconnecting: Connection reset."));
    assert_eq!(
        note(state, true, message.as_deref()).map(|note| (note.tone, note.action)),
        Some((DetailTone::Warn, Some(DetailAction::Retry)))
    );
    let older = LinkState::Failed {
        reason: "protocol_mismatch".into(),
        message: "Update this app".into(),
    };
    assert_eq!(
        peer_detail_state(true, Some(&older)).0,
        DetailState::UpdateRequired
    );
    assert_eq!(
        peer_detail_state(false, Some(&failed)).0,
        DetailState::Disconnected
    );
    assert_eq!(
        peer_detail_state(true, Some(&LinkState::Open)).0,
        DetailState::Connected
    );
}

#[test]
fn the_note_prefers_a_running_job_then_the_reason_then_the_state_text() {
    assert_eq!(
        note(DetailState::Unavailable, false, None).map(|note| (note.text, note.action)),
        Some((
            "SSH machines connect through Studio’s backend, which is not running.".into(),
            Some(DetailAction::StartBackend)
        ))
    );
    assert_eq!(
        note(DetailState::UpdateRequired, false, None).map(|note| note.action),
        Some(Some(DetailAction::Update))
    );
    assert_eq!(
        note(DetailState::UpdateRequired, true, None).map(|note| note.text),
        Some("Update Minicode on Atlas".into())
    );
    let job = detail_note(&NoteInput {
        state: DetailState::NeedsSignIn,
        paired: false,
        message: Some("SSH said no"),
        job: Some("Connecting through SSH…"),
        hub_name: "Studio",
        machine_name: "Atlas",
    });
    assert_eq!(
        job.map(|note| note.text),
        Some("Connecting through SSH…".into())
    );
    assert_eq!(note(DetailState::Disconnected, false, Some("gone")), None);
    assert_eq!(note(DetailState::Connected, false, None), None);
    assert_eq!(
        note(DetailState::Offline, false, Some("Timed out")).map(|note| (note.tone, note.action)),
        Some((DetailTone::Plain, None))
    );
}
