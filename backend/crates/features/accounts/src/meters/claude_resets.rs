use serde_json::{Map, Value};

use minicode_protocol::accounts::UsageReset;

use super::{id_or, number, record, reset_time, string};

const UNTITLED: &str = "Limit reset";

pub(super) fn resets(raw: Option<&Value>, now: i64) -> Vec<UsageReset> {
    let Some(block) = raw.and_then(record) else {
        return Vec::new();
    };
    if block.get("eligible") != Some(&Value::Bool(true)) {
        if let Some(reason) = ineligible_reason(block) {
            tracing::warn!(
                event = "accounts.reset_inventory",
                subsystem = "accounts",
                outcome = "ineligible",
                reason = reason.as_str(),
                "Claude offers this client no limit resets: {reason}"
            );
        }
        return Vec::new();
    }
    let Some(grants) = block.get("grants").and_then(Value::as_array) else {
        return Vec::new();
    };
    grants
        .iter()
        .enumerate()
        .filter_map(|(index, grant)| offered(block, record(grant)?, index, now))
        .collect()
}

fn ineligible_reason(block: &Map<String, Value>) -> Option<String> {
    string(block, "ineligible_reason")
}

fn offered(
    block: &Map<String, Value>,
    grant: &Map<String, Value>,
    index: usize,
    now: i64,
) -> Option<UsageReset> {
    let left = number(grant, "resets_left").filter(|left| *left >= 1.0)?;
    if grant.get("paused") == Some(&Value::Bool(true)) {
        return None;
    }
    let starts_at = bound(grant, "starts_at")?;
    let expires_at = bound(grant, "ends_at")?;
    if starts_at.is_some_and(|at| at > now) || expires_at.is_some_and(|at| at <= now) {
        return None;
    }
    let label = string(grant, "label").unwrap_or_else(|| UNTITLED.to_owned());
    let title = if left >= 2.0 {
        format!("{label} · {} left", left.trunc())
    } else {
        label
    };
    let usable = grant.get("usable_now") == Some(&Value::Bool(true));
    Some(UsageReset {
        id: id_or(grant, &format!("grant-{index}")),
        title,
        expires_at,
        unavailable: (!usable).then(|| held_back_reason(block, grant).to_owned()),
    })
}

fn bound(grant: &Map<String, Value>, key: &str) -> Option<Option<i64>> {
    match grant.get(key).filter(|value| !value.is_null()) {
        None => Some(None),
        Some(value) => reset_time(value).map(Some),
    }
}

fn names(value: Option<&Value>) -> Vec<&str> {
    value
        .and_then(Value::as_array)
        .map(|list| list.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

fn held_back_reason(block: &Map<String, Value>, grant: &Map<String, Value>) -> &'static str {
    let blocking = names(grant.get("blocking"));
    let gives_back_weekly = grant.get("gives_back_weekly") == Some(&Value::Bool(true));
    let reason = match grant.get("unavailable_reason").and_then(Value::as_str) {
        Some(reason) => reason,
        None if block
            .get("cooldown_until")
            .is_some_and(|until| !until.is_null()) =>
        {
            "cooldown"
        }
        None => blocking
            .iter()
            .find_map(|limit| match *limit {
                "five_hour" => Some("blocked_five_hour"),
                "seven_day" => Some("blocked_seven_day"),
                "seven_day_opus" => Some("blocked_opus"),
                "seven_day_sonnet" => Some("blocked_sonnet"),
                _ => None,
            })
            .or_else(|| (!blocking.is_empty()).then_some("blocked_other"))
            .unwrap_or_else(|| {
                let clears = names(grant.get("clears"));
                let refills = |limit: &&str| {
                    clears.contains(limit) || (*limit == "seven_day" && gives_back_weekly)
                };
                let at_limit = block.get("at_limit") == Some(&Value::Bool(true));
                if at_limit && !names(block.get("exhausted")).iter().any(refills) {
                    "cannot_clear"
                } else if grant.get("use_requires_limit") == Some(&Value::Bool(false)) {
                    "unavailable"
                } else {
                    "needs_limit"
                }
            }),
    };
    match reason {
        "cooldown" => "Can't be used right now · try again in a minute",
        "blocked_five_hour" => "Can't be used while you're at your 5-hour limit",
        "blocked_seven_day" if gives_back_weekly => "No Fable usage this week to give back",
        "blocked_seven_day" => "Can't be used while you're at your weekly limit",
        "blocked_opus" => "Can't be used while you're at your Opus limit",
        "blocked_sonnet" => "Can't be used while you're at your Sonnet limit",
        "blocked_other" => "Can't be used while you're at another limit it doesn't refill",
        "cannot_clear" => "Doesn't refill the limit you've reached",
        "needs_limit" => "Usable once you reach a limit it refills",
        _ => "Can't be used right now",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_791_000_000_000;
    const DAY: i64 = 86_400_000;

    fn offer(grant: Value) -> Vec<UsageReset> {
        resets(Some(&json!({"eligible": true, "grants": [grant]})), NOW)
    }

    fn grant(extra: Value) -> Value {
        let mut grant = json!({"id": "g", "label": "Fable reset", "resets_left": 1,
            "starts_at": NOW - DAY, "ends_at": NOW + DAY, "paused": false, "usable_now": true});
        for (key, value) in extra.as_object().unwrap() {
            grant[key] = value.clone();
        }
        grant
    }

    #[test]
    fn a_claude_reset_counts_as_codexbar_and_codenotch_count_it_unpaused_started_unexpired_whatever_usable_now_says()
     {
        assert_eq!(offer(grant(json!({}))).len(), 1);
        assert!(offer(grant(json!({"paused": true}))).is_empty());
        assert!(offer(grant(json!({"starts_at": NOW + 1}))).is_empty());
        assert!(offer(grant(json!({"ends_at": NOW}))).is_empty());
        assert!(offer(grant(json!({"starts_at": "soon"}))).is_empty());
        let held = offer(grant(json!({"usable_now": false})));
        assert_eq!(held.len(), 1);
        assert_eq!(
            held[0].unavailable.as_deref(),
            Some("Usable once you reach a limit it refills")
        );
        assert_eq!(offer(grant(json!({}))).first().unwrap().unavailable, None);
        assert_eq!(
            offer(grant(json!({"resets_left": 2})))[0].title,
            "Fable reset · 2 left"
        );
    }

    #[test]
    fn a_held_back_claude_reset_says_why_in_claude_code_2_1_329_words() {
        let why = |grant_extra: Value, block_extra: Value| {
            let mut block = json!({"eligible": true,
                "grants": [grant(json!({"usable_now": false}))]});
            for (key, value) in grant_extra.as_object().unwrap() {
                block["grants"][0][key] = value.clone();
            }
            for (key, value) in block_extra.as_object().unwrap() {
                block[key] = value.clone();
            }
            resets(Some(&block), NOW)[0].unavailable.clone().unwrap()
        };
        assert_eq!(
            why(
                json!({"unavailable_reason": "cooldown", "blocking": ["five_hour"]}),
                json!({})
            ),
            "Can't be used right now · try again in a minute"
        );
        assert_eq!(
            why(json!({}), json!({"cooldown_until": "2099-01-01T00:00:00Z"})),
            "Can't be used right now · try again in a minute"
        );
        assert_eq!(
            why(
                json!({"blocking": ["seven_day_cowork", "five_hour"]}),
                json!({})
            ),
            "Can't be used while you're at your 5-hour limit"
        );
        assert_eq!(
            why(
                json!({"blocking": ["seven_day"], "gives_back_weekly": true}),
                json!({})
            ),
            "No Fable usage this week to give back"
        );
        assert_eq!(
            why(json!({"blocking": ["seven_day_cowork"]}), json!({})),
            "Can't be used while you're at another limit it doesn't refill"
        );
        assert_eq!(
            why(
                json!({"clears": ["five_hour"]}),
                json!({"at_limit": true, "exhausted": ["seven_day"]})
            ),
            "Doesn't refill the limit you've reached"
        );
        assert_eq!(
            why(
                json!({"clears": ["seven_day"]}),
                json!({"at_limit": true, "exhausted": ["seven_day"]})
            ),
            "Usable once you reach a limit it refills"
        );
        assert_eq!(
            why(json!({"use_requires_limit": false}), json!({})),
            "Can't be used right now"
        );
    }

    #[test]
    fn an_ineligible_inventory_keeps_claudes_reason() {
        let block = json!({"eligible": false, "ineligible_reason": "cli_version", "grants": []});
        assert!(resets(Some(&block), NOW).is_empty());
        assert_eq!(
            ineligible_reason(record(&block).unwrap()).as_deref(),
            Some("cli_version")
        );
    }
}
