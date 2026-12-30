use std::path::PathBuf;

use serde_json::{Value, json};

use super::*;
use minicode_harness::api::{HarnessError, HarnessEvent, HarnessSignal, TurnOutcome};
use minicode_harness::shared::jsonrpc::RpcError;
use minicode_protocol::sessions::RuntimeMode;

const SESSION: &str = "51e56653-d939-475f-8c08-a0420be065e0";

fn ready_core() -> (Core, u64) {
    let mut core = Core::new(RuntimeMode::FullAccess, PathBuf::from("/work"));
    core.bind(SESSION.into(), None, None);
    let _ = core.take_outbox();
    let seq = core.begin();
    (core, seq)
}

fn chunk(kind: &str, text: &str) -> Value {
    json!({
        "sessionId": SESSION,
        "update": {
            "sessionUpdate": kind,
            "content": {"type": "text", "text": text}
        }
    })
}

fn deltas(signals: &[HarnessSignal]) -> String {
    signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::MessageDelta { text }) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn settled(signals: &[HarnessSignal]) -> Vec<&TurnOutcome> {
    signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::TurnSettled { outcome } => Some(outcome),
            _ => None,
        })
        .collect()
}

#[test]
fn finding6_warning_frames_fail_the_turn_and_unanchored_model_prose_stays_assistant_text() {
    for (warning, needle) in [
        (
            "\u{26a0} There was a network issue connecting to the server, please try again.",
            "network issue",
        ),
        (
            "\u{26a0} failed to construct executor: missing credentials",
            "failed to construct executor",
        ),
        (
            "\u{26a0} request failed (code 503): Service Unavailable",
            "request failed (code 503)",
        ),
        (
            "\u{26a0} request failed (code 429)",
            "request failed (code 429)",
        ),
        (
            "\u{26a0} VALIDATION_REQUIRED (code 403): Account verification required",
            "verification",
        ),
        (
            "\u{26a0} PERMISSION_DENIED (code 403): VALIDATION_REQUIRED",
            "verification",
        ),
    ] {
        let (mut core, seq) = ready_core();
        core.update(&chunk("agent_message_chunk", warning), 1_000);
        let _ = core.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), 2_000);
        let out = core.take_outbox();
        assert!(
            deltas(&out).is_empty(),
            "warning leaked as prose for {warning:?}: {out:#?}"
        );
        assert!(
            matches!(
                settled(&out)[..],
                [TurnOutcome::FailedBy { message, .. }]
                    if message.to_ascii_lowercase().contains(&needle.to_ascii_lowercase())
            ),
            "expected FailedBy containing {needle:?} for {warning:?}, got {out:#?}"
        );
    }

    for prose in [
        "There was a network issue connecting to the server, please try again.",
        "failed to construct executor: missing credentials",
        "request failed (code 503): Service Unavailable",
        "Model produced invalid output.",
        "\u{26a0} Your app logged request failed (code 503): Service Unavailable",
        "\u{26a0} There was a network issue connecting to the server, please try again.\nHere is why.",
        "\u{26a0} Model produced invalid output.\nExplained below.",
    ] {
        let (mut core, seq) = ready_core();
        core.update(&chunk("agent_message_chunk", prose), 1_000);
        let _ = core.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), 2_000);
        let out = core.take_outbox();
        assert_eq!(
            deltas(&out),
            prose,
            "prose was wrongly suppressed: {prose:?}"
        );
        assert_eq!(
            settled(&out),
            [&TurnOutcome::Completed],
            "prose wrongly failed the turn: {prose:?}"
        );
    }
}

#[test]
fn invalid_output_retry_notice_is_suppressed_and_recovery_succeeds() {
    let (mut core, seq) = ready_core();
    core.update(
        &chunk(
            "agent_message_chunk",
            "\u{26a0} Model produced invalid output.",
        ),
        1_000,
    );
    core.update(&chunk("agent_message_chunk", "Here is the answer."), 1_500);
    let _ = core.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), 2_000);
    let out = core.take_outbox();
    assert_eq!(deltas(&out), "Here is the answer.");
    assert_eq!(settled(&out), [&TurnOutcome::Completed]);
}

#[test]
fn poisoned_conversation_reaches_conversation_lost_before_ack_and_fails_clearly_after_ack() {
    for warning in [
        "\u{26a0} mediaresolve: request inline media budget exceeded",
        "\u{26a0} INVALID_ARGUMENT (code 400): Corrupted thought signature",
        "\u{26a0} Failed to rebuild agent: corrupt history",
    ] {
        let (mut core, seq) = ready_core();
        core.update(&chunk("agent_message_chunk", warning), 1_000);
        let _ = core.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), 2_000);
        let out = core.take_outbox();
        assert!(deltas(&out).is_empty(), "{warning}: {out:#?}");
        assert!(settled(&out).is_empty(), "{warning}: {out:#?}");
        assert!(
            matches!(
                core.state(seq),
                TurnState::Refused(HarnessError::ConversationLost { .. })
            ),
            "expected pre-ack ConversationLost refusal for {warning:?}, got {:?}",
            core.state(seq)
        );
    }

    let (mut rpc_core, rpc_seq) = ready_core();
    let _ = rpc_core.prompt_done(
        rpc_seq,
        Err(RpcError::Remote {
            method: "session/prompt".into(),
            code: Some(-32603),
            message: "Internal error".into(),
            data: Some(Box::new(json!({
                "details": "mediaresolve: request inline media budget exceeded"
            }))),
        }),
        2_000,
    );
    assert!(
        matches!(
            rpc_core.state(rpc_seq),
            TurnState::Refused(HarnessError::ConversationLost { .. })
        ),
        "expected pre-ack RPC ConversationLost refusal"
    );

    let (mut mid_core, mid_seq) = ready_core();
    mid_core.update(&chunk("agent_thought_chunk", "Thinking"), 1_000);
    mid_core.update(
        &chunk(
            "agent_message_chunk",
            "\u{26a0} INVALID_ARGUMENT (code 400): Corrupted thought signature",
        ),
        1_500,
    );
    let _ = mid_core.prompt_done(mid_seq, Ok(json!({"stopReason": "end_turn"})), 2_000);
    let out = mid_core.take_outbox();
    assert!(deltas(&out).is_empty(), "{out:#?}");
    assert!(
        matches!(
            settled(&out)[..],
            [TurnOutcome::FailedBy {
                cause: HarnessError::ConversationLost { .. },
                ..
            }]
        ),
        "expected post-ack FailedBy(ConversationLost), got {out:#?}"
    );
}

#[test]
fn poisoned_warning_followed_by_usage_update_stays_pre_ack_conversation_lost() {
    let (mut core, seq) = ready_core();
    core.update(
        &chunk(
            "agent_message_chunk",
            "\u{26a0} INVALID_ARGUMENT (code 400): Corrupted thought signature",
        ),
        1_000,
    );
    core.update(
        &json!({
            "sessionId": SESSION,
            "update": {
                "sessionUpdate": "usage_update",
                "used": 1200,
                "size": 1_048_576
            }
        }),
        1_500,
    );
    let _ = core.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), 2_000);
    let out = core.take_outbox();
    assert!(deltas(&out).is_empty(), "{out:#?}");
    assert!(settled(&out).is_empty(), "{out:#?}");
    assert!(
        matches!(
            core.state(seq),
            TurnState::Refused(HarnessError::ConversationLost { .. })
        ),
        "usage_update must not acknowledge a poisoned turn: {:?}",
        core.state(seq)
    );
}

#[test]
fn quoted_lost_model_warning_in_split_code_fence_stays_prose_and_keeps_model_selector() {
    let mut core = Core::new(RuntimeMode::FullAccess, PathBuf::from("/work"));
    core.bind(SESSION.into(), None, None);
    core.config = super::acp::SessionConfig::read(&json!({
        "configOptions": [{
            "id": "model",
            "name": "Model",
            "category": "model",
            "type": "select",
            "currentValue": "gemini-3.5-pro",
            "options": [
                {"value": "gemini-3.5-pro", "name": "Gemini 3.5 Pro"},
                {"value": "gemini-3.5-flash", "name": "Gemini 3.5 Flash"}
            ]
        }]
    }));
    let _ = core.take_outbox();
    let seq = core.begin();

    let quoted = "\u{26a0} failed to construct executor: unknown model key MODEL_PLACEHOLDER_M532: model not found";
    core.update(&chunk("agent_message_chunk", "```\n"), 1_000);
    core.update(&chunk("agent_message_chunk", quoted), 1_100);
    core.update(&chunk("agent_message_chunk", "\n```"), 1_200);
    let _ = core.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), 2_000);
    let out = core.take_outbox();
    assert_eq!(deltas(&out), format!("```\n{quoted}\n```"), "{out:#?}");
    assert_eq!(settled(&out), [&TurnOutcome::Completed], "{out:#?}");
    assert_eq!(
        core.config.model.as_ref().map(|m| m.current.as_str()),
        Some("gemini-3.5-pro"),
        "quoted warning must not clear the model selector"
    );

    let seq2 = core.begin();
    core.update(&chunk("agent_message_chunk", quoted), 3_000);
    let _ = core.prompt_done(seq2, Ok(json!({"stopReason": "end_turn"})), 4_000);
    let out2 = core.take_outbox();
    assert!(deltas(&out2).is_empty(), "{out2:#?}");
    assert!(
        matches!(
            settled(&out2)[..],
            [TurnOutcome::FailedBy { message, .. }]
                if message.contains("lost its model setting")
        ),
        "real terminal lost-model warning must still fail clearly: {out2:#?}"
    );
    assert_eq!(
        core.config.model.as_ref().map(|m| m.current.as_str()),
        Some(""),
        "real terminal lost-model warning must clear model selector"
    );
}
