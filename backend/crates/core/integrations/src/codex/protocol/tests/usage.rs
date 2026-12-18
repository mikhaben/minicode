use super::*;

#[test]
pub(super) fn codex_input_tokens_are_uncached_input() {
    let metrics = TurnUsage::default().add(
        &mut None,
        &json!({"tokenUsage": {"last": {"totalTokens": 1_300, "inputTokens": 1_200,
                "cachedInputTokens": 1_000, "outputTokens": 100}}}),
    );
    assert_eq!(
        metrics.map(|metrics| (metrics.input_tokens, metrics.cache_read_tokens)),
        Some((Some(200), Some(1_000)))
    );
}

#[test]
pub(super) fn token_usage_reports_the_last_request() {
    let usage = map_notification(
        "thread/tokenUsage/updated",
        &json!({"threadId": "t1", "turnId": "turn1", "tokenUsage": {
                "last": {"totalTokens": 42_000, "inputTokens": 40_000, "cachedInputTokens": 30_000,
                    "cacheWriteInputTokens": 0, "outputTokens": 2_000, "reasoningOutputTokens": 500},
                "total": {"totalTokens": 900_000, "inputTokens": 880_000, "cachedInputTokens": 800_000,
                    "cacheWriteInputTokens": 0, "outputTokens": 20_000, "reasoningOutputTokens": 4_000},
                "modelContextWindow": 272_000}}),
    );
    assert_eq!(
        usage.events,
        [HarnessEvent::Context {
            used: Some(42_000),
            window: Some(272_000),
        }]
    );
    let reading = |usage: Value| {
        map_notification("thread/tokenUsage/updated", &json!({"tokenUsage": usage})).events
    };
    assert_eq!(
        reading(
            json!({"last": {"totalTokens": 10_000}, "total": {"totalTokens": 5_000_000},
                "modelContextWindow": 272_000})
        ),
        [HarnessEvent::Context {
            used: Some(10_000),
            window: Some(272_000),
        }]
    );
    assert_eq!(
        reading(
            json!({"last": {"totalTokens": 10_000}, "total": {"totalTokens": 10_000},
                "modelContextWindow": null})
        ),
        [HarnessEvent::Context {
            used: Some(10_000),
            window: None,
        }]
    );
    assert!(reading(json!({"last": {}, "total": {}})).is_empty());
}

#[test]
pub(super) fn turn_usage_adds_every_request_once() {
    let reading = |last: Value, total: u64| {
        json!({"threadId": "t1", "turnId": "turn1", "tokenUsage": {
                "last": last, "total": {"totalTokens": total}, "modelContextWindow": 272_000}})
    };
    let first = json!({"totalTokens": 41_000, "inputTokens": 40_000,
            "cachedInputTokens": 30_000, "cacheWriteInputTokens": 0, "outputTokens": 1_000});
    let second = json!({"totalTokens": 52_000, "inputTokens": 50_000,
            "cachedInputTokens": 0, "cacheWriteInputTokens": 0, "outputTokens": 2_000});
    let mut usage = TurnUsage::default();
    let mut thread_total = Some(100_000.0);
    assert_eq!(
        usage.add(&mut thread_total, &reading(first.clone(), 141_000)),
        Some(TurnMetrics {
            input_tokens: Some(10_000),
            output_tokens: Some(1_000),
            cache_read_tokens: Some(30_000),
            cache_write_tokens: None,
            cache_hit_percent: Some(75.0),
        })
    );
    assert_eq!(usage.add(&mut thread_total, &reading(first, 141_000)), None);
    assert_eq!(
        usage.add(&mut thread_total, &reading(second, 193_000)),
        Some(TurnMetrics {
            input_tokens: Some(60_000),
            output_tokens: Some(3_000),
            cache_read_tokens: Some(30_000),
            cache_write_tokens: None,
            cache_hit_percent: Some(30_000.0 / 90_000.0 * 100.0),
        })
    );
}
