use super::*;

pub(super) fn running() -> Core {
    let mut core = Core::new(PathBuf::from("/w"), false, BOUND);
    core.bind(THREAD.into(), None, None, None);
    start(&mut core, "turn_1");
    core
}

pub(super) fn start(core: &mut Core, native: &str) {
    let seq = core.begin_turn(false, &TurnConfig::default());
    core.accepted(seq, Some(native));
    core.take_outbox();
}

pub(super) fn notify(core: &mut Core, method: &str, params: Value) -> Vec<HarnessEvent> {
    let mut fx = Effects::default();
    core.notification(method, params, &mut fx);
    events(signals(fx))
}

pub(super) fn events(signals: Vec<HarnessSignal>) -> Vec<HarnessEvent> {
    signals
        .into_iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(event) => Some(event),
            _ => None,
        })
        .collect()
}

pub(super) fn deltas(events: &[HarnessEvent]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::MessageDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

pub(super) fn message_delta(item: &str, delta: &str) -> Value {
    json!({"threadId": THREAD, "itemId": item, "delta": delta})
}

pub(super) fn message_completed(item: &str, text: &str) -> Value {
    json!({"threadId": THREAD, "item": {"id": item, "type": "agentMessage", "text": text}})
}

pub(super) fn turn_completed(native: &str) -> Value {
    json!({"threadId": THREAD, "turn": {"id": native, "status": "completed"}})
}

#[test]
pub(super) fn a_final_answer_is_sent_once_however_much_streamed() {
    let commentary = "I'll inspect the workspace first.\n\n";
    let answer = "Here is the final answer.";
    for chunks in [
        &["Here is the ", "final answer."][..],
        &["Here is the "][..],
        &[][..],
    ] {
        let mut core = running();
        let mut seen = notify(
            &mut core,
            "item/agentMessage/delta",
            message_delta("commentary", commentary),
        );
        seen.extend(notify(
            &mut core,
            "item/completed",
            message_completed("commentary", commentary),
        ));
        for chunk in chunks {
            seen.extend(notify(
                &mut core,
                "item/agentMessage/delta",
                message_delta("final", chunk),
            ));
        }
        for _ in 0..2 {
            seen.extend(notify(
                &mut core,
                "item/completed",
                message_completed("final", answer),
            ));
        }
        assert_eq!(
            deltas(&seen).concat(),
            format!("{commentary}{answer}"),
            "{chunks:?}"
        );
    }
}

#[test]
pub(super) fn each_item_keeps_its_own_history_and_tokens_repeat() {
    let mut core = running();
    let mut seen = notify(
        &mut core,
        "item/completed",
        message_completed("first", "Earlier commentary.\n\n"),
    );
    for delta in ["very ", "very ", "good."] {
        seen.extend(notify(
            &mut core,
            "item/agentMessage/delta",
            message_delta("second", delta),
        ));
    }
    for (item, text) in [
        ("first", "Earlier commentary.\n\n"),
        ("second", "very very good."),
        ("third", "Earlier commentary.\n\n"),
    ] {
        seen.extend(notify(
            &mut core,
            "item/completed",
            message_completed(item, text),
        ));
    }
    assert_eq!(
        deltas(&seen),
        [
            "Earlier commentary.\n\n",
            "very ",
            "very ",
            "good.",
            "Earlier commentary.\n\n"
        ]
    );
}

#[test]
pub(super) fn reasoning_completions_are_deduplicated_per_item() {
    let mut core = running();
    let mut seen = Vec::new();
    for (item, text) in [
        ("reason_1", "First thought."),
        ("reason_2", "Next thought."),
    ] {
        seen.extend(notify(
            &mut core,
            "item/reasoning/summaryTextDelta",
            json!({"threadId": THREAD, "itemId": item, "summaryIndex": 0, "delta": text}),
        ));
        seen.extend(notify(
            &mut core,
            "item/completed",
            json!({"threadId": THREAD, "item": {"id": item, "type": "reasoning",
                    "summary": [{"type": "summary_text", "text": text}]}}),
        ));
    }
    let reasoning: Vec<&str> = seen
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::ReasoningDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(reasoning, ["First thought.", "Next thought."]);
}

#[test]
pub(super) fn text_tracking_starts_over_each_turn() {
    let mut core = running();
    let text = "The answer.";
    let mut seen = notify(
        &mut core,
        "item/agentMessage/delta",
        message_delta("reused_item", text),
    );
    seen.extend(notify(
        &mut core,
        "item/completed",
        message_completed("reused_item", text),
    ));
    notify(&mut core, "turn/completed", turn_completed("turn_1"));
    start(&mut core, "turn_2");
    seen.extend(notify(
        &mut core,
        "item/completed",
        message_completed("reused_item", text),
    ));
    assert_eq!(deltas(&seen), [text, text]);
}
