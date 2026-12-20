use super::*;

const RPC: u64 = 7;

fn compacting() -> (Core, u64) {
    let mut core = bound(RuntimeMode::Supervised);
    let seq = core.begin_compact();
    core.compact_sent(RPC);
    (core, seq)
}

fn ended(core: &mut Core, seq: u64, stop: &str) -> Vec<HarnessSignal> {
    core.prompt_done_rpc(seq, RPC, Ok(json!({"stopReason": stop})), NOW);
    events(core)
}

fn failure(signals: &[HarnessSignal]) -> (&str, Option<FallbackReason>) {
    match settled(signals)[..] {
        [
            TurnOutcome::Failed {
                message,
                unavailable,
                ..
            },
        ] => (message, *unavailable),
        ref other => panic!("not one failure: {other:?}"),
    }
}

fn context_is_unknown(signals: &[HarnessSignal]) -> bool {
    signals
        .iter()
        .any(|signal| matches!(signal, HarnessSignal::Event(HarnessEvent::ContextUnknown)))
}

#[test]
fn a_compaction_drops_the_old_context_and_never_shows_the_summary_cost_as_the_new_one() {
    let (mut core, seq) = compacting();
    assert_eq!(core.state(seq), TurnState::Acked);
    core.update(
        &update("usage_update", json!({"used": 27952, "size": 1_000_000})),
        NOW,
    );
    let out = ended(&mut core, seq, "end_turn");
    assert_eq!(settled(&out), [&TurnOutcome::Completed]);
    assert!(context_is_unknown(&out));
    assert!(
        !out.iter()
            .any(|signal| matches!(signal, HarnessSignal::Event(HarnessEvent::Context { .. }))),
        "{out:?}"
    );
    assert!(core.take_compacted());
    assert!(!core.take_compacted());
}

#[test]
fn a_compaction_stopped_by_quota_or_capacity_fails_though_agy_ends_the_turn_normally() {
    for (notice, reason) in [
        (
            "\n\u{26a0} Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 39h17m41s.\n",
            FallbackReason::UsageLimit,
        ),
        (
            "\u{26a0} agent executor error: MODEL_CAPACITY_EXHAUSTED",
            FallbackReason::Overloaded,
        ),
    ] {
        let (mut core, seq) = compacting();
        core.update(&text("agent_message_chunk", notice), NOW);
        let out = ended(&mut core, seq, "end_turn");
        let (message, unavailable) = failure(&out);
        assert!(message.contains("was not compacted"), "{message}");
        assert_eq!(unavailable, Some(reason));
        assert!(!context_is_unknown(&out));
        assert!(!core.take_compacted());
    }
}

#[test]
fn a_model_reply_to_the_compact_command_is_a_failed_compaction_not_a_message() {
    let (mut core, seq) = compacting();
    core.update(&text("agent_message_chunk", "`/compact` is a sl"), NOW);
    core.update(&text("agent_message_chunk", "ash command"), NOW);
    let out = ended(&mut core, seq, "end_turn");
    let (message, unavailable) = failure(&out);
    assert!(
        message.contains("`/compact` is a slash command"),
        "{message}"
    );
    assert_eq!(unavailable, None);
    assert!(!out.iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::MessageDelta { .. })
    )));
}

#[test]
fn a_stopped_compaction_keeps_the_known_context_and_the_next_turn_is_ordinary() {
    let (mut core, seq) = compacting();
    assert!(core.prompting_run("any run"));
    assert!(core.steerable().is_err());
    core.cancel(Instant::now());
    let out = ended(&mut core, seq, "cancelled");
    assert_eq!(settled(&out), [&TurnOutcome::Cancelled]);
    assert!(!context_is_unknown(&out));
    core.begin();
    assert!(!core.prompting_run("any run"));
    core.update(&text("agent_message_chunk", "Hello"), NOW);
    assert!(events(&mut core).iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::MessageDelta { text }) if text == "Hello"
    )));
}
