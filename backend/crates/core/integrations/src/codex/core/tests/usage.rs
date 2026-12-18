use super::*;

pub(super) fn usage(native: &str, used: u64) -> Value {
    json!({"threadId": THREAD, "turnId": native, "tokenUsage": {
            "total": {"totalTokens": used}, "last": {"totalTokens": used, "inputTokens": used,
            "cachedInputTokens": 0, "outputTokens": 1}, "modelContextWindow": 448_400}})
}

#[test]
pub(super) fn a_turns_metrics_add_up_its_requests() {
    let metrics = |seen: Vec<HarnessEvent>| {
        seen.into_iter()
            .filter_map(|event| match event {
                HarnessEvent::TurnMetrics(metrics) => {
                    Some((metrics.input_tokens, metrics.output_tokens))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let mut core = running();
    let reading = |turn: &str, input: u64, total: u64| {
        json!({"threadId": THREAD, "turnId": turn, "tokenUsage": {
                "total": {"totalTokens": total},
                "last": {"totalTokens": input + 100, "inputTokens": input, "outputTokens": 100}}})
    };
    let mut seen = notify(
        &mut core,
        "thread/tokenUsage/updated",
        reading("turn_1", 1_000, 1_100),
    );
    seen.extend(notify(
        &mut core,
        "thread/tokenUsage/updated",
        reading("turn_1", 2_000, 3_200),
    ));
    assert_eq!(
        metrics(seen),
        [(Some(1_000), Some(100)), (Some(3_000), Some(200))]
    );
    notify(&mut core, "turn/completed", turn_completed("turn_1"));
    start(&mut core, "turn_2");
    assert_eq!(
        metrics(notify(
            &mut core,
            "thread/tokenUsage/updated",
            reading("turn_2", 4_000, 7_300)
        )),
        [(Some(4_000), Some(100))]
    );
}

#[test]
pub(super) fn a_new_turn_skips_the_previous_turns_repeated_reading() {
    let mut core = running();
    let reading = |turn: &str, input: u64, total: u64| {
        json!({"threadId": THREAD, "turnId": turn, "tokenUsage": {
                "total": {"totalTokens": total},
                "last": {"totalTokens": input + 100, "inputTokens": input, "outputTokens": 100}}})
    };
    notify(
        &mut core,
        "thread/tokenUsage/updated",
        reading("turn_1", 2_000, 3_200),
    );
    notify(&mut core, "turn/completed", turn_completed("turn_1"));
    start(&mut core, "turn_2");
    let mut seen = notify(
        &mut core,
        "thread/tokenUsage/updated",
        reading("turn_2", 2_000, 3_200),
    );
    seen.extend(notify(
        &mut core,
        "thread/tokenUsage/updated",
        reading("turn_2", 4_000, 7_300),
    ));
    let metrics: Vec<_> = seen
        .into_iter()
        .filter_map(|event| match event {
            HarnessEvent::TurnMetrics(metrics) => {
                Some((metrics.input_tokens, metrics.output_tokens))
            }
            _ => None,
        })
        .collect();
    assert_eq!(metrics, [(Some(4_000), Some(100))]);
}

#[test]
pub(super) fn the_context_outside_a_running_turn_is_still_reported() {
    let context = HarnessEvent::Context {
        used: Some(21_100),
        window: Some(448_400),
    };
    let mut core = Core::new(PathBuf::from("/w"), false, BOUND);
    let mut fx = Effects::default();
    core.notification(
        "thread/tokenUsage/updated",
        usage("old_turn", 21_100),
        &mut fx,
    );
    assert!(signals(fx).is_empty(), "held until the thread is bound");
    core.bind(THREAD.into(), None, None, None);
    assert_eq!(events(core.take_outbox()), std::slice::from_ref(&context));
    assert_eq!(
        notify(
            &mut core,
            "thread/tokenUsage/updated",
            usage("old_turn", 21_100)
        ),
        [context]
    );
    let mut core = running();
    core.cancel(Instant::now()).expect("stop");
    assert_eq!(
        notify(
            &mut core,
            "thread/tokenUsage/updated",
            usage("turn_1", 30_000)
        ),
        [HarnessEvent::Context {
            used: Some(30_000),
            window: Some(448_400),
        }]
    );
}

#[test]
pub(super) fn a_two_part_reasoning_summary_shows_once() {
    let mut core = running();
    let part = |index: u64, delta: &str| {
        json!({"threadId": THREAD, "turnId": "turn_1", "itemId": "rs_1",
                "summaryIndex": index, "delta": delta})
    };
    let mut seen = notify(
        &mut core,
        "item/reasoning/summaryTextDelta",
        part(0, "Reading."),
    );
    seen.extend(notify(
        &mut core,
        "item/reasoning/summaryPartAdded",
        part(1, ""),
    ));
    seen.extend(notify(
        &mut core,
        "item/reasoning/summaryTextDelta",
        part(1, "Planning."),
    ));
    seen.extend(notify(
        &mut core,
        "item/completed",
        json!({"threadId": THREAD, "turnId": "turn_1", "item": {"id": "rs_1",
                "type": "reasoning", "summary": ["Reading.", "Planning."]}}),
    ));
    let reasoning: String = seen
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::ReasoningDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(reasoning, "Reading.\nPlanning.");
}

fn quota_failure(message: &str) -> Value {
    json!({"threadId": THREAD, "turn": {"id": "turn_1", "status": "failed",
        "error": {"message": message, "codexErrorInfo": "usageLimitExceeded"}}})
}

fn refusals(events: &[HarnessEvent]) -> Vec<HarnessEvent> {
    events
        .iter()
        .filter(|event| {
            matches!(
                event,
                HarnessEvent::AccountBlocked { .. } | HarnessEvent::UsageLimited { .. }
            )
        })
        .cloned()
        .collect()
}

#[test]
pub(super) fn a_refusal_named_only_by_turn_completion_blocks_the_account() {
    let mut core = running();
    let seen = notify(
        &mut core,
        "turn/completed",
        quota_failure("Your workspace is out of credits."),
    );
    assert_eq!(
        refusals(&seen),
        [HarnessEvent::AccountBlocked {
            reason: minicode_protocol::accounts::UsageFailureReason::CreditsExhausted
        }]
    );
}

#[test]
pub(super) fn completion_keeps_an_earlier_refusal_and_a_stop_reports_none() {
    let mut core = running();
    let mut seen = notify(
        &mut core,
        "error",
        json!({"threadId": THREAD, "turnId": "turn_1", "willRetry": false,
            "error": {"message": "You hit your spend cap", "codexErrorInfo": "usageLimitExceeded"}}),
    );
    seen.extend(notify(
        &mut core,
        "turn/completed",
        quota_failure("You've hit your usage limit."),
    ));
    assert_eq!(
        refusals(&seen),
        [HarnessEvent::AccountBlocked {
            reason: minicode_protocol::accounts::UsageFailureReason::CreditsExhausted
        }]
    );
    let mut core = running();
    core.turn.as_mut().expect("turn").cancelled = true;
    let seen = notify(
        &mut core,
        "turn/completed",
        quota_failure("Your workspace is out of credits."),
    );
    assert!(refusals(&seen).is_empty(), "{seen:?}");
}
