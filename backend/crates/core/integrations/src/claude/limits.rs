use serde_json::{Map, Value};

use super::wire::str_field;
use minicode_display::usage_limit::says_usage_limit;

use minicode_protocol::accounts::LimitWindowKind;
use minicode_protocol::sessions::TurnMetrics;

pub(crate) fn turn_metrics(rec: &Value) -> Option<TurnMetrics> {
    let usage = rec.get("usage").filter(|u| u.is_object())?;
    let tokens = |key| number(Some(usage), key);
    let (input, output) = (tokens("input_tokens"), tokens("output_tokens"));
    let (cache_read, cache_write) = (
        tokens("cache_read_input_tokens"),
        tokens("cache_creation_input_tokens"),
    );
    let cache_reported = usage.get("cache_read_input_tokens").is_some()
        || usage.get("cache_creation_input_tokens").is_some();
    minicode_harness::api::turn_metrics(input, output, cache_read, cache_write, cache_reported)
}

pub(crate) fn assistant_context(rec: &Value) -> Option<u64> {
    let usage = rec.get("message").and_then(|m| m.get("usage"))?;
    Some(context_used(Some(usage))).filter(|used| *used > 0)
}

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct MainModel<'a> {
    pub init: Option<&'a str>,
    pub response: Option<&'a str>,
}

pub(crate) fn result_context(rec: &Value, main: MainModel<'_>) -> (Option<u64>, Option<u64>) {
    let usage = rec.get("usage").filter(|u| u.is_object());
    let last = usage
        .and_then(|u| u.get("iterations"))
        .and_then(Value::as_array)
        .and_then(|iterations| iterations.last())
        .filter(|last| last.is_object());
    let used = context_used(last.or(usage));
    let window = rec
        .get("modelUsage")
        .and_then(Value::as_object)
        .and_then(|models| main_window(models, main));
    (Some(used).filter(|used| *used > 0), window)
}

fn main_window(models: &Map<String, Value>, main: MainModel<'_>) -> Option<u64> {
    let entries: Vec<(&str, u64, Option<&str>)> = models
        .iter()
        .filter_map(|(key, usage)| {
            let window = number(Some(usage), "contextWindow");
            (window > 0).then(|| (key.as_str(), window, str_field(usage, "canonicalModel")))
        })
        .collect();
    let init = match (main.init, main.response) {
        (Some(init), Some(response)) if base_model(init) != base_model(response) => None,
        (init, _) => init,
    };
    let largest = |pool: Vec<u64>| pool.into_iter().max();
    if let Some(init) = init
        && let Some(window) = largest(
            entries
                .iter()
                .filter(|(key, ..)| *key == init)
                .map(|(_, window, _)| *window)
                .collect(),
        )
    {
        return Some(window);
    }
    if let Some(name) = main.response.or(init).map(base_model)
        && let Some(window) = largest(
            entries
                .iter()
                .filter(|(key, _, canonical)| {
                    base_model(key) == name || canonical.is_some_and(|c| base_model(c) == name)
                })
                .map(|(_, window, _)| *window)
                .collect(),
        )
    {
        return Some(window);
    }
    match entries.as_slice() {
        [(_, window, _)] => Some(*window),
        _ => None,
    }
}

fn base_model(model: &str) -> String {
    let model = model.trim();
    let bare = match model.rfind('[') {
        Some(at) if model.ends_with(']') => &model[..at],
        _ => model,
    };
    bare.trim().to_lowercase()
}

pub(crate) fn reported_context(payload: &Value) -> (Option<u64>, Option<u64>) {
    let positive = |key| Some(number(Some(payload), key)).filter(|n| *n > 0);
    (
        positive("totalTokens"),
        positive("rawMaxTokens").or_else(|| positive("maxTokens")),
    )
}

fn context_used(usage: Option<&Value>) -> u64 {
    [
        "input_tokens",
        "cache_creation_input_tokens",
        "cache_read_input_tokens",
        "output_tokens",
    ]
    .iter()
    .map(|key| number(usage, key))
    .sum()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub resets_at: Option<i64>,
    pub window: Option<LimitWindowKind>,
}

fn window(limit: Option<&str>) -> Option<LimitWindowKind> {
    match limit? {
        "five_hour" => Some(LimitWindowKind::Session),
        "seven_day" => Some(LimitWindowKind::Weekly),
        model if model.starts_with("seven_day_") => Some(LimitWindowKind::ModelWeekly),
        _ => None,
    }
}

pub(crate) fn refused(rec: &Value) -> Option<Refusal> {
    let info = rec.get("rate_limit_info")?;
    if info.get("status").and_then(Value::as_str) != Some("rejected") {
        return None;
    }
    if info.get("isUsingOverage") == Some(&Value::Bool(true)) {
        return None;
    }
    let limit = info.get("rateLimitType").and_then(Value::as_str);
    if limit == Some("overage") {
        return None;
    }
    Some(Refusal {
        resets_at: reset_ms(info.get("resetsAt")),
        window: window(limit),
    })
}

pub(crate) fn is_usage_limit_result(rec: &Value) -> bool {
    if rec.get("is_error") != Some(&Value::Bool(true)) {
        return false;
    }
    if rec.get("terminal_reason").and_then(Value::as_str) == Some("blocking_limit") {
        return true;
    }
    let result = rec.get("result").and_then(Value::as_str);
    let errors = rec
        .get("errors")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    result.into_iter().chain(errors).any(says_usage_limit)
}

fn reset_ms(value: Option<&Value>) -> Option<i64> {
    let number = match value? {
        Value::Number(n) => n.as_f64()?,
        Value::String(text) => text.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    if !number.is_finite() || number <= 0.0 {
        return None;
    }
    let ms = if number > 10_000_000_000.0 {
        number
    } else {
        number * 1000.0
    };
    Some(ms as i64)
}

fn number(value: Option<&Value>, key: &str) -> u64 {
    value
        .and_then(|v| v.get(key))
        .and_then(Value::as_u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn result_context_uses_the_last_iteration_and_the_window() {
        let rec = json!({
            "usage": {"input_tokens": 900, "output_tokens": 90,
                      "iterations": [{"input_tokens": 100}, {"input_tokens": 300, "cache_read_input_tokens": 50, "output_tokens": 20}]},
            "modelUsage": {"claude-sonnet-5": {"contextWindow": 200000}, "claude-haiku-4-5": {"contextWindow": 100000}},
        });
        let main = MainModel {
            init: Some("claude-sonnet-5"),
            response: None,
        };
        assert_eq!(result_context(&rec, main), (Some(370), Some(200_000)));
        assert_eq!(result_context(&json!({}), main), (None, None));
    }

    #[test]
    fn the_window_is_the_main_models_not_the_largest() {
        let usage = |models: Value| json!({"usage": {"input_tokens": 10}, "modelUsage": models});
        let window =
            |rec: &Value, init, response| result_context(rec, MainModel { init, response }).1;
        let subagent = usage(json!({
            "claude-sonnet-5": {"contextWindow": 200000},
            "claude-opus-5-5": {"contextWindow": 1000000},
        }));
        assert_eq!(
            window(&subagent, Some("claude-sonnet-5"), Some("claude-sonnet-5")),
            Some(200_000)
        );
        let one_m = usage(json!({
            "claude-opus-5-5": {"contextWindow": 200000},
            "claude-opus-5-5[1m]": {"contextWindow": 1000000},
            "claude-haiku-4-5": {"contextWindow": 200000},
        }));
        assert_eq!(
            window(&one_m, Some("claude-opus-5-5[1m]"), Some("claude-opus-5-5")),
            Some(1_000_000)
        );
        let plan = usage(json!({
            "claude-sonnet-5": {"contextWindow": 200000},
            "claude-opus-5-5[1m]": {"contextWindow": 1000000},
        }));
        assert_eq!(
            window(&plan, Some("claude-sonnet-5"), Some("claude-opus-5-5")),
            Some(1_000_000)
        );
        let dated = usage(json!({
            "claude-haiku-4-5-20251001": {"contextWindow": 100000, "canonicalModel": "claude-haiku-4-5"},
            "claude-sonnet-5": {"contextWindow": 200000},
        }));
        assert_eq!(
            window(&dated, None, Some("claude-haiku-4-5")),
            Some(100_000)
        );
        let lone = usage(json!({"claude-sonnet-5": {"contextWindow": 200000}}));
        assert_eq!(window(&lone, Some("claude-opus-5-5"), None), Some(200_000));
        assert_eq!(window(&subagent, Some("claude-haiku-4-5"), None), None);
        assert_eq!(window(&subagent, None, None), None);
    }

    #[test]
    fn the_cli_report_names_the_used_count_and_the_window() {
        let current = json!({"totalTokens": 45900, "maxTokens": 500000, "rawMaxTokens": 500000});
        assert_eq!(reported_context(&current), (Some(45_900), Some(500_000)));
        let older = json!({"totalTokens": 12000, "maxTokens": 967000, "rawMaxTokens": 1000000});
        assert_eq!(reported_context(&older), (Some(12_000), Some(1_000_000)));
        let no_raw = json!({"totalTokens": 12000, "maxTokens": 200000, "rawMaxTokens": 0});
        assert_eq!(reported_context(&no_raw), (Some(12_000), Some(200_000)));
        assert_eq!(reported_context(&json!({})), (None, None));
    }

    #[test]
    fn turn_metrics_report_what_the_result_counts() {
        let cached = turn_metrics(&json!({"usage": {
            "input_tokens": 1000, "output_tokens": 20,
            "cache_read_input_tokens": 4000, "cache_creation_input_tokens": 0,
        }}))
        .expect("metrics");
        assert_eq!(
            (
                cached.input_tokens,
                cached.output_tokens,
                cached.cache_read_tokens,
                cached.cache_write_tokens
            ),
            (Some(1000), Some(20), Some(4000), None)
        );
        assert_eq!(cached.cache_hit_percent, Some(80.0));
        let plain = turn_metrics(&json!({"usage": {"input_tokens": 12, "output_tokens": 5}}))
            .expect("metrics");
        assert_eq!(plain.cache_hit_percent, None);
        assert_eq!(turn_metrics(&json!({"usage": {}})), None);
        assert_eq!(turn_metrics(&json!({})), None);
    }

    #[test]
    fn rate_limit_events_and_results() {
        let refusal =
            |info: Value| refused(&json!({"type": "rate_limit_event", "rate_limit_info": info}));
        let resets = |window| Refusal {
            resets_at: Some(1_800_000_000_000),
            window,
        };
        assert_eq!(
            refusal(json!({"status": "rejected", "resetsAt": 1_800_000_000})),
            Some(resets(None))
        );
        for (limit, window) in [
            ("five_hour", Some(LimitWindowKind::Session)),
            ("seven_day", Some(LimitWindowKind::Weekly)),
            ("seven_day_opus", Some(LimitWindowKind::ModelWeekly)),
            ("another_limit", None),
        ] {
            assert_eq!(
                refusal(
                    json!({"status": "rejected", "resetsAt": 1_800_000_000, "rateLimitType": limit})
                ),
                Some(resets(window)),
                "{limit}"
            );
        }
        assert_eq!(
            refusal(json!({"status": "rejected", "resetsAt": 1_800_000_000_000_i64})),
            Some(resets(None))
        );
        assert_eq!(
            refusal(json!({"status": "rejected"})),
            Some(Refusal::default())
        );
        assert_eq!(
            refusal(json!({"status": "rejected", "isUsingOverage": true})),
            None
        );
        assert_eq!(
            refusal(json!({
                "status": "rejected",
                "resetsAt": 1_793_491_200,
                "rateLimitType": "overage",
                "overageStatus": "rejected",
                "overageDisabledReason": "out_of_credits",
                "isUsingOverage": false
            })),
            None
        );
        assert_eq!(refusal(json!({"status": "allowed"})), None);
        let limit = json!({"is_error": true, "result": "You've hit your limit · resets 3am (Europe/Sofia)"});
        assert!(is_usage_limit_result(&limit));
        let rate = json!({"is_error": true, "api_error_status": 429, "result": "API Error: 429 rate_limit_error"});
        assert!(!is_usage_limit_result(&rate));
        assert!(is_usage_limit_result(
            &json!({"is_error": true, "terminal_reason": "blocking_limit"})
        ));
    }
}
