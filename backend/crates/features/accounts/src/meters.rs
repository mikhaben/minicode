use serde_json::{Map, Value};

use minicode_protocol::accounts::{LimitWindow, LimitWindowKind, UsageReset};

mod claude_limits;
mod claude_resets;
mod codex_standing;
pub(crate) use codex_standing::codex_standing;

const SESSION_MINUTES: u64 = 300;
const WEEKLY_MINUTES: u64 = 10_080;
const MONTHLY_MINUTES: u64 = 43_200;

const DURATION_TOLERANCE_MINUTES: f64 = 1.0;

const SECONDS_BELOW: f64 = 10_000_000_000.0;

const DAY_SECONDS: f64 = 86_400.0;

const FLAT_SCOPED_WEEKLY: [(&str, &[&str]); 3] = [
    ("Sonnet", &["seven_day_sonnet"]),
    ("Opus", &["seven_day_opus"]),
    (
        "Fable",
        &["fable_weekly", "fable_seven_day", "seven_day_fable"],
    ),
];

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Meters {
    pub windows: Vec<LimitWindow>,
    pub resets: Vec<UsageReset>,
}

impl Meters {
    pub(crate) fn is_empty(&self) -> bool {
        self.windows.is_empty() && self.resets.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Window {
    used: f64,
    minutes: u64,
    resets_at: Option<i64>,
}

#[derive(Default)]
struct Windows {
    session: Option<Window>,
    weekly: Option<Window>,
    monthly: Option<Window>,
    scoped: Vec<(String, Window)>,
}

impl Windows {
    fn into_list(self) -> Vec<LimitWindow> {
        let mut limits = Vec::new();
        for (kind, label, window) in [
            (LimitWindowKind::Session, "5-hour", self.session),
            (LimitWindowKind::Weekly, "Weekly", self.weekly),
            (LimitWindowKind::Monthly, "Monthly", self.monthly),
        ] {
            if let Some(window) = window {
                limits.push(limit(kind, None, label.to_owned(), window));
            }
        }
        for (model, window) in self.scoped {
            let label = format!("{model} weekly");
            limits.push(limit(
                LimitWindowKind::ModelWeekly,
                Some(model),
                label,
                window,
            ));
        }
        limits
    }
}

fn limit(
    kind: LimitWindowKind,
    model: Option<String>,
    label: String,
    window: Window,
) -> LimitWindow {
    LimitWindow {
        observed_at: None,
        kind,
        model,
        label,
        used_percent: window.used,
        window_minutes: window.minutes,
        resets_at: window.resets_at,
    }
}

pub(crate) fn claude(body: &str, now: i64) -> Result<Meters, &'static str> {
    let Ok(parsed) = serde_json::from_str::<Value>(body) else {
        return Err("Claude usage response was not JSON");
    };
    let Some(rec) = record(&parsed) else {
        return Err("Claude usage response was empty");
    };
    Ok(Meters {
        windows: claude_limits::windows(rec, now),
        resets: claude_resets::resets(rec.get("cedar_ember"), now),
    })
}

fn usage_window(raw: Option<&Value>, minutes: u64) -> Option<Window> {
    let rec = record(raw?)?;
    let used = number(rec, "used_percentage")
        .or_else(|| number(rec, "usedPercent"))
        .or_else(|| number(rec, "utilization"))?;
    Some(Window {
        used: clamp(used),
        minutes,
        resets_at: rec
            .get("resets_at")
            .and_then(reset_time)
            .or_else(|| rec.get("resetsAt").and_then(reset_time)),
    })
}

fn scoped_weekly(rec: &Map<String, Value>) -> Vec<(String, Window)> {
    let mut found: Vec<(String, Window)> = Vec::new();
    let named = |found: &[(String, Window)], model: &str| {
        let model = model.to_lowercase();
        found.iter().any(|(name, _)| name.to_lowercase() == model)
    };
    for raw in rec
        .get("limits")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(limit) = record(raw) else {
            continue;
        };
        if limit.get("kind").and_then(Value::as_str) != Some("weekly_scoped") {
            continue;
        }
        if limit.get("group").is_some_and(|group| !group.is_null())
            && limit.get("group").and_then(Value::as_str) != Some("weekly")
        {
            continue;
        }
        let scope = limit
            .get("scope")
            .and_then(record)
            .and_then(|scope| scope.get("model"))
            .and_then(record);
        let Some(scope) = scope else {
            continue;
        };
        let Some(model) = string(scope, "display_name") else {
            continue;
        };
        let id = string(scope, "id").unwrap_or_default().to_lowercase();
        if named(&found, &model) || all_models(&model) || id.ends_with("all-models") {
            continue;
        }
        let window = Map::from_iter([
            (
                "used_percentage".to_owned(),
                limit.get("percent").cloned().unwrap_or(Value::Null),
            ),
            (
                "resets_at".to_owned(),
                limit.get("resets_at").cloned().unwrap_or(Value::Null),
            ),
        ]);
        if let Some(window) = usage_window(Some(&Value::Object(window)), WEEKLY_MINUTES) {
            found.push((model, window));
        }
    }
    for (model, keys) in FLAT_SCOPED_WEEKLY {
        if named(&found, model) {
            continue;
        }
        if let Some(window) = keys
            .iter()
            .find_map(|key| usage_window(rec.get(*key), WEEKLY_MINUTES))
        {
            found.push((model.to_owned(), window));
        }
    }
    found
}

fn all_models(model: &str) -> bool {
    let model = model.to_lowercase();
    ["allmodels", "all models", "all_models", "all-models"]
        .iter()
        .any(|end| model.ends_with(end))
}

pub(crate) fn codex_cli(result: &Value) -> Meters {
    let rec = record(result);
    let wrapper = rec
        .and_then(|rec| rec.get("rateLimits"))
        .and_then(record)
        .or(rec);
    if wrapper
        .and_then(|rec| rec.get("limitId"))
        .and_then(Value::as_str)
        .is_some_and(|id| id != "codex")
    {
        return Meters::default();
    }
    let snapshot = |key: &str| snapshot(wrapper?.get(key).and_then(record)?);
    let (primary, secondary) = (snapshot("primary"), snapshot("secondary"));
    let mut kinds: [Option<&Snapshot>; 3] = [None, None, None];
    for window in [&primary, &secondary].into_iter().flatten() {
        if let Some(kind) = window_kind(window.minutes)
            && kinds[kind].is_none()
        {
            kinds[kind] = Some(window);
        }
    }
    if kinds[0].is_none()
        && let Some(primary) = primary
            .as_ref()
            .filter(|window| window_kind(window.minutes).is_none())
    {
        kinds[0] = Some(primary);
    }
    if kinds[1].is_none()
        && let Some(secondary) = secondary
            .as_ref()
            .filter(|window| window_kind(window.minutes).is_none())
    {
        kinds[1] = Some(secondary);
    }
    let [session, weekly, monthly] = [
        (kinds[0], SESSION_MINUTES),
        (kinds[1], WEEKLY_MINUTES),
        (kinds[2], MONTHLY_MINUTES),
    ]
    .map(|(window, minutes)| {
        window.map(|window| Window {
            used: clamp(window.used),
            minutes,
            resets_at: window.resets_at.as_ref().and_then(reset_time),
        })
    });
    let credits = rec.and_then(|rec| {
        rec.get("rateLimitResetCredits")
            .filter(|credits| !credits.is_null())
            .or_else(|| rec.get("rate_limit_reset_credits"))
    });
    Meters {
        windows: Windows {
            session,
            weekly,
            monthly,
            scoped: Vec::new(),
        }
        .into_list(),
        resets: cli_credits(credits),
    }
}

struct Snapshot {
    used: f64,
    minutes: Option<f64>,
    resets_at: Option<Value>,
}

fn snapshot(rec: &Map<String, Value>) -> Option<Snapshot> {
    let used = number(rec, "usedPercent")
        .or_else(|| number(rec, "used_percent"))
        .or_else(|| number(rec, "used_percentage"))?;
    let minutes = number(rec, "windowDurationMins").or_else(|| number(rec, "window_duration_mins"));
    let resets_at = rec
        .get("resetsAt")
        .filter(|value| !value.is_null())
        .or_else(|| rec.get("resets_at"))
        .cloned();
    Some(Snapshot {
        used,
        minutes,
        resets_at,
    })
}

fn window_kind(minutes: Option<f64>) -> Option<usize> {
    let minutes = minutes.filter(|minutes| minutes.is_finite())?;
    [SESSION_MINUTES, WEEKLY_MINUTES, MONTHLY_MINUTES]
        .iter()
        .position(|length| (minutes - *length as f64).abs() <= DURATION_TOLERANCE_MINUTES)
}

fn cli_credits(raw: Option<&Value>) -> Vec<UsageReset> {
    let Some(rec) = raw.and_then(record) else {
        return Vec::new();
    };
    if number(rec, "availableCount")
        .or_else(|| number(rec, "available_count"))
        .is_none()
    {
        return Vec::new();
    }
    let Some(credits) = rec.get("credits").and_then(Value::as_array) else {
        return Vec::new();
    };
    credits
        .iter()
        .filter_map(record)
        .filter(|credit| {
            credit
                .get("id")
                .and_then(Value::as_str)
                .is_some_and(|id| !js_trim(id).is_empty())
        })
        .filter(|credit| credit.get("status").and_then(Value::as_str) == Some("available"))
        .map(|credit| UsageReset {
            id: credit
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            title: string(credit, "title").unwrap_or_else(|| "Full reset".to_owned()),
            expires_at: present(credit, "expiresAt")
                .or_else(|| credit.get("expires_at"))
                .and_then(reset_time),
            unavailable: None,
        })
        .collect()
}

pub(crate) fn chatgpt(usage: &Value, credits: &Value, now: i64) -> Result<Meters, &'static str> {
    let Some(limit) = record(usage)
        .and_then(|usage| usage.get("rate_limit"))
        .and_then(record)
    else {
        return Err("Codex usage response was empty");
    };
    let mut windows = Windows::default();
    for key in ["primary_window", "secondary_window"] {
        let Some(raw) = limit.get(key).and_then(record) else {
            continue;
        };
        let Some(used) = raw.get("used_percent").and_then(Value::as_f64) else {
            continue;
        };
        let seconds = raw.get("limit_window_seconds").and_then(Value::as_f64);
        let reset = raw.get("reset_at").and_then(Value::as_f64);
        let weekly = seconds.is_some_and(|seconds| seconds >= DAY_SECONDS);
        let window = Window {
            used: clamp(used),
            minutes: match seconds {
                Some(seconds) => js_round(seconds / 60.0),
                None if weekly => WEEKLY_MINUTES,
                None => SESSION_MINUTES,
            },
            resets_at: reset
                .filter(|reset| *reset > 0.0)
                .map(|reset| (reset * 1000.0) as i64),
        };
        let slot = if weekly {
            &mut windows.weekly
        } else {
            &mut windows.session
        };
        slot.get_or_insert(window);
    }
    if windows.session.is_none() && windows.weekly.is_none() {
        return Err("Codex usage response was unexpected");
    }
    Ok(Meters {
        windows: windows.into_list(),
        resets: chatgpt_credits(usage, credits, now),
    })
}

fn chatgpt_credits(usage: &Value, credits: &Value, now: i64) -> Vec<UsageReset> {
    if let Some(list) = record(credits)
        .and_then(|credits| credits.get("credits"))
        .and_then(Value::as_array)
    {
        let mut live = Vec::new();
        for (index, item) in list.iter().enumerate() {
            let Some(credit) = record(item) else {
                continue;
            };
            if credit.get("status").and_then(Value::as_str) != Some("available")
                || credit.get("is_supported_by_plan") == Some(&Value::Bool(false))
            {
                continue;
            }
            let expires_at = credit.get("expires_at").and_then(reset_time);
            if expires_at.is_some_and(|at| at <= now) {
                continue;
            }
            let title = credit
                .get("title")
                .and_then(Value::as_str)
                .map(js_trim)
                .filter(|title| !title.is_empty())
                .unwrap_or("Limit reset");
            live.push(UsageReset {
                id: id_or(credit, &format!("credit-{index}")),
                title: title.to_owned(),
                expires_at,
                unavailable: None,
            });
        }
        return live;
    }
    let count = record(usage)
        .and_then(|usage| usage.get("rate_limit_reset_credits"))
        .and_then(record)
        .and_then(|credits| credits.get("available_count"))
        .and_then(Value::as_f64);
    if count.is_some_and(|count| count > 0.0) {
        vec![UsageReset {
            id: "summary".to_owned(),
            title: "Limit reset".to_owned(),
            expires_at: None,
            unavailable: None,
        }]
    } else {
        Vec::new()
    }
}

pub(crate) fn opencode_go(body: &str) -> Result<Meters, &'static str> {
    let Ok(parsed) = serde_json::from_str::<Value>(body) else {
        return Err("OpenCode Go response was not JSON");
    };
    let rec = record(&parsed);
    let usage = rec
        .and_then(|rec| rec.get("usage"))
        .and_then(record)
        .or(rec);
    let window = |key: &str, minutes: u64| go_window(usage?.get(key)?, minutes);
    let windows = Windows {
        session: window("rolling", SESSION_MINUTES),
        weekly: window("weekly", WEEKLY_MINUTES),
        monthly: window("monthly", MONTHLY_MINUTES),
        scoped: Vec::new(),
    };
    if windows.session.is_none() && windows.weekly.is_none() && windows.monthly.is_none() {
        return Err("OpenCode Go usage response was unexpected");
    }
    Ok(Meters {
        windows: windows.into_list(),
        resets: Vec::new(),
    })
}

fn go_window(raw: &Value, minutes: u64) -> Option<Window> {
    let rec = record(raw)?;
    let status = rec.get("status").and_then(Value::as_str);
    if !matches!(status, Some("ok" | "rate-limited")) {
        return None;
    }
    let used = number(rec, "percent").or_else(|| number(rec, "usedPercent"))?;
    Some(Window {
        used: clamp(used),
        minutes,
        resets_at: rec
            .get("resetsAt")
            .and_then(reset_time)
            .or_else(|| rec.get("resets_at").and_then(reset_time)),
    })
}

pub(crate) fn exhausted_reset(limits: &[LimitWindow]) -> Option<i64> {
    limits
        .iter()
        .filter(|limit| {
            matches!(
                limit.kind,
                LimitWindowKind::Session | LimitWindowKind::Weekly | LimitWindowKind::Monthly
            ) && limit.used_percent >= 100.0
        })
        .filter_map(|limit| limit.resets_at)
        .max()
}

fn record(value: &Value) -> Option<&Map<String, Value>> {
    value.as_object()
}

fn present<'a>(rec: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    rec.get(key).filter(|value| !value.is_null())
}

fn number(rec: &Map<String, Value>, key: &str) -> Option<f64> {
    let value = match rec.get(key)? {
        Value::Number(number) => number.as_f64()?,
        Value::String(text) if !js_trim(text).is_empty() => js_trim(text).parse().ok()?,
        _ => return None,
    };
    value.is_finite().then_some(value)
}

fn string(rec: &Map<String, Value>, key: &str) -> Option<String> {
    rec.get(key)
        .and_then(Value::as_str)
        .map(js_trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn id_or(rec: &Map<String, Value>, fallback: &str) -> String {
    match rec.get("id").and_then(Value::as_str) {
        Some(id) if !id.is_empty() => id.to_owned(),
        _ => fallback.to_owned(),
    }
}

fn clamp(used: f64) -> f64 {
    if used.is_finite() {
        used.clamp(0.0, 100.0)
    } else {
        0.0
    }
}

fn js_round(minutes: f64) -> u64 {
    let rounded = minicode_display::text::js_round(minutes);
    if rounded.is_finite() && rounded > 0.0 {
        rounded as u64
    } else {
        0
    }
}

pub(crate) fn reset_time(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => epoch_ms(number.as_f64()?),
        Value::String(text) => {
            let text = js_trim(text);
            if text.is_empty() {
                return None;
            }
            match text.parse::<f64>() {
                Ok(number) if number.is_finite() => epoch_ms(number),
                _ => super::usage::parse_time(text),
            }
        }
        _ => None,
    }
}

fn epoch_ms(value: f64) -> Option<i64> {
    if !value.is_finite() || value <= 0.0 {
        return None;
    }
    let ms = if value > SECONDS_BELOW {
        value
    } else {
        value * 1000.0
    };
    Some(ms as i64)
}

fn js_trim(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_791_000_000_000;
    const DAY: i64 = 86_400_000;

    fn labels(meters: &Meters) -> Vec<(&str, f64)> {
        meters
            .windows
            .iter()
            .map(|limit| (limit.label.as_str(), limit.used_percent))
            .collect()
    }

    fn date(text: &str) -> i64 {
        super::super::usage::parse_time(text).unwrap()
    }

    #[test]
    fn claude_windows_read_their_percent_and_reset() {
        let meters = claude(
            r#"{"five_hour":{"used_percentage":58.2,"resets_at":1738425600},
                "seven_day":{"utilization":41,"resets_at":"2026-09-01T00:00:00.000Z"}}"#,
            NOW,
        )
        .unwrap();
        assert_eq!(
            meters.windows,
            [
                LimitWindow {
                    observed_at: None,
                    kind: LimitWindowKind::Session,
                    model: None,
                    label: "5-hour".into(),
                    used_percent: 58.2,
                    window_minutes: 300,
                    resets_at: Some(1_738_425_600_000),
                },
                LimitWindow {
                    observed_at: None,
                    kind: LimitWindowKind::Weekly,
                    model: None,
                    label: "Weekly".into(),
                    used_percent: 41.0,
                    window_minutes: 10_080,
                    resets_at: Some(date("2026-09-01T00:00:00.000Z")),
                },
            ]
        );
        assert_eq!(
            claude("not json", NOW),
            Err("Claude usage response was not JSON")
        );
        assert_eq!(claude("[1]", NOW), Err("Claude usage response was empty"));
    }

    #[test]
    fn a_models_own_weekly_limit_follows_the_shared_windows() {
        let meters = claude(
            &json!({
                "seven_day": { "utilization": 20, "resets_at": "2026-09-01T00:00:00.000Z" },
                "seven_day_opus": { "utilization": 90, "resets_at": "2026-09-02T00:00:00.000Z" },
                "seven_day_fable": { "utilization": 5 },
                "limits": [
                    { "kind": "weekly_scoped", "group": "weekly", "percent": 100,
                      "resets_at": "2026-09-03T00:00:00.000Z",
                      "scope": { "model": { "id": "fable", "display_name": "Fable" } } },
                    { "kind": "weekly_scoped", "group": "weekly", "percent": 30,
                      "scope": { "model": { "id": "all-models", "display_name": "All models" } } },
                    { "kind": "weekly_scoped", "group": "weekly", "percent": 40, "scope": null },
                    { "kind": "five_hour", "group": "session", "percent": 60,
                      "scope": { "model": { "display_name": "Sonnet" } } },
                ],
            })
            .to_string(),
            NOW,
        )
        .unwrap();
        assert_eq!(
            labels(&meters),
            [
                ("Weekly", 20.0),
                ("Fable weekly", 100.0),
                ("Opus weekly", 90.0)
            ]
        );
        let fable = &meters.windows[1];
        assert_eq!(fable.kind, LimitWindowKind::ModelWeekly);
        assert_eq!(fable.model.as_deref(), Some("Fable"));
        assert_eq!(fable.resets_at, Some(date("2026-09-03T00:00:00.000Z")));
        let flat = claude(
            r#"{"five_hour":{"utilization":0},"seven_day":{"utilization":85},
                "seven_day_fable":{"utilization":35}}"#,
            NOW,
        )
        .unwrap();
        assert_eq!(
            labels(&flat),
            [("5-hour", 0.0), ("Weekly", 85.0), ("Fable weekly", 35.0)]
        );
        let none = claude(r#"{"seven_day":{"utilization":1}}"#, NOW).unwrap();
        assert_eq!(labels(&none), [("Weekly", 1.0)]);
    }

    #[test]
    fn claude_free_resets_need_an_eligible_live_grant() {
        let future = NOW + DAY;
        let past = NOW - DAY;
        let usage = |cedar: Value| {
            claude(
                &json!({
                    "five_hour": { "utilization": 12, "resets_at": future / 1000 },
                    "seven_day": { "utilization": 40, "resets_at": future / 1000 },
                    "cedar_ember": cedar,
                })
                .to_string(),
                NOW,
            )
            .unwrap()
        };
        let granted = usage(json!({
            "eligible": true,
            "grants": [
                { "id": "g1", "label": "Free reset", "resets_left": 1, "ends_at": future,
                  "usable_now": true },
                { "id": "g2", "label": "", "resets_left": 1, "ends_at": null },
            ],
        }));
        assert_eq!(
            granted.resets,
            [
                UsageReset {
                    id: "g1".into(),
                    title: "Free reset".into(),
                    expires_at: Some(future),
                    unavailable: None,
                },
                UsageReset {
                    id: "g2".into(),
                    title: "Limit reset".into(),
                    expires_at: None,
                    unavailable: Some("Usable once you reach a limit it refills".into()),
                },
            ]
        );
        assert!(
            usage(json!({ "eligible": false, "grants": [] }))
                .resets
                .is_empty()
        );
        assert!(usage(Value::Null).resets.is_empty());
        let dropped = usage(json!({
            "eligible": true,
            "grants": [
                { "id": "a", "label": "x", "resets_left": 0, "ends_at": future },
                { "id": "b", "label": "y", "resets_left": 1, "ends_at": past },
            ],
        }));
        assert!(dropped.resets.is_empty());
        let malformed = usage(json!({
            "eligible": true,
            "grants": ["nope", { "id": 4, "resets_left": "many" },
                       { "id": "ok", "label": "Reset", "resets_left": 1, "ends_at": future }],
        }));
        assert_eq!(labels(&malformed), [("5-hour", 12.0), ("Weekly", 40.0)]);
        assert_eq!(malformed.resets.len(), 1);
    }

    #[test]
    fn codex_cli_ignores_model_specific_buckets() {
        for wrapped in [false, true] {
            for id in [None, Some("codex"), Some("codex-spark")] {
                let mut snapshot = json!({
                    "primary": {"usedPercent": 52, "windowDurationMins": 300},
                    "secondary": {"usedPercent": 37, "windowDurationMins": 10_080},
                });
                if let Some(id) = id {
                    snapshot["limitId"] = json!(id);
                }
                let result = if wrapped {
                    json!({"rateLimits": snapshot})
                } else {
                    snapshot
                };
                let meters = codex_cli(&result);
                if id == Some("codex-spark") {
                    assert!(
                        meters.is_empty(),
                        "model bucket became account usage: {meters:?}"
                    );
                } else {
                    assert_eq!(labels(&meters), [("5-hour", 52.0), ("Weekly", 37.0)]);
                }
            }
        }
    }

    #[test]
    fn codex_cli_windows_are_kept_by_their_length() {
        let meters = codex_cli(&json!({
            "rateLimits": {
                "primary": { "usedPercent": 52, "windowDurationMins": 300, "resetsAt": 1_738_425_600 },
                "secondary": { "used_percent": 37, "window_duration_mins": 10_080,
                               "resets_at": 1_738_900_000 },
            },
        }));
        assert_eq!(labels(&meters), [("5-hour", 52.0), ("Weekly", 37.0)]);
        assert_eq!(meters.windows[0].resets_at, Some(1_738_425_600_000));
        let free = codex_cli(&json!({
            "rateLimits": {
                "primary": { "usedPercent": 4, "windowDurationMins": 43_200, "resetsAt": 1_792_550_273 },
                "secondary": null,
            },
        }));
        assert_eq!(labels(&free), [("Monthly", 4.0)]);
        assert_eq!(free.windows[0].window_minutes, 43_200);
        assert_eq!(free.windows[0].resets_at, Some(1_792_550_273_000));
        let unknown = codex_cli(&json!({
            "primary": { "usedPercent": 10, "resetsAt": 100 },
            "secondary": { "usedPercent": 20, "resetsAt": 200 },
        }));
        assert_eq!(labels(&unknown), [("5-hour", 10.0), ("Weekly", 20.0)]);
        assert!(codex_cli(&json!({ "rateLimits": {} })).is_empty());
    }

    #[test]
    fn codex_cli_credits_are_the_available_listed_ones() {
        let meters = codex_cli(&json!({
            "rateLimits": { "primary": { "usedPercent": 52, "windowDurationMins": 300 } },
            "rateLimitResetCredits": {
                "availableCount": 2,
                "credits": [
                    { "id": "reset-1", "resetType": "codexRateLimits", "status": "available",
                      "grantedAt": 1_788_768_000, "expiresAt": 1_791_360_000,
                      "title": "Referral reward" },
                    { "id": "reset-2", "status": "available" },
                    { "id": "reset-3", "status": "redeemed", "title": "Spent" },
                    { "id": " ", "status": "available" },
                ],
            },
        }));
        assert_eq!(
            meters.resets,
            [
                UsageReset {
                    id: "reset-1".into(),
                    title: "Referral reward".into(),
                    expires_at: Some(1_791_360_000_000),
                    unavailable: None,
                },
                UsageReset {
                    id: "reset-2".into(),
                    title: "Full reset".into(),
                    expires_at: None,
                    unavailable: None,
                },
            ]
        );
        let count = codex_cli(&json!({
            "rateLimits": { "primary": { "usedPercent": 12, "windowDurationMins": 300 } },
            "rate_limit_reset_credits": { "available_count": "3", "credits": null },
        }));
        assert!(count.resets.is_empty());
    }

    fn wham(now: i64) -> Value {
        json!({
            "rate_limit": {
                "primary_window": { "used_percent": 10, "limit_window_seconds": 18_000,
                                    "reset_at": (now + 3_600_000) / 1000 },
                "secondary_window": { "used_percent": 55, "limit_window_seconds": 604_800,
                                      "reset_at": (now + DAY) / 1000 },
            },
        })
    }

    #[test]
    fn chatgpt_usage_splits_windows_by_length_and_lists_live_credits() {
        let meters = chatgpt(&wham(NOW), &Value::Null, NOW).unwrap();
        assert_eq!(labels(&meters), [("5-hour", 10.0), ("Weekly", 55.0)]);
        assert_eq!(meters.windows[0].window_minutes, 300);
        assert_eq!(meters.windows[1].window_minutes, 10_080);
        assert_eq!(meters.windows[1].resets_at, Some((NOW + DAY) / 1000 * 1000));
        assert!(meters.resets.is_empty());
        let later = (NOW + DAY) / 1000;
        let credits = json!({ "credits": [
            { "id": "a", "title": "Bonus", "status": "available", "expires_at": later },
            { "id": "b", "title": "Used", "status": "redeemed", "expires_at": later },
            { "id": "c", "title": "Late", "status": "available", "expires_at": (NOW - 1000) / 1000 },
            { "id": "d", "title": "Plan", "status": "available", "is_supported_by_plan": false },
            { "title": "  ", "status": "available" },
        ]});
        let live = chatgpt(&wham(NOW), &credits, NOW).unwrap();
        assert_eq!(
            live.resets,
            [
                UsageReset {
                    id: "a".into(),
                    title: "Bonus".into(),
                    expires_at: Some(later * 1000),
                    unavailable: None,
                },
                UsageReset {
                    id: "credit-4".into(),
                    title: "Limit reset".into(),
                    expires_at: None,
                    unavailable: None,
                },
            ]
        );
        let mut summary = wham(NOW);
        summary["rate_limit_reset_credits"] = json!({ "available_count": 3 });
        assert_eq!(
            chatgpt(&summary, &Value::Null, NOW).unwrap().resets,
            [UsageReset {
                id: "summary".into(),
                title: "Limit reset".into(),
                expires_at: None,
                unavailable: None,
            }]
        );
        assert_eq!(
            chatgpt(&json!({}), &Value::Null, NOW),
            Err("Codex usage response was empty")
        );
        assert_eq!(
            chatgpt(&json!({ "rate_limit": {} }), &Value::Null, NOW),
            Err("Codex usage response was unexpected")
        );
    }

    #[test]
    fn opencode_go_counts_only_live_windows() {
        let meters = opencode_go(
            &json!({ "usage": {
                "rolling": { "status": "ok", "percent": 42, "resetsAt": "2026-09-16T16:27:38.287Z" },
                "weekly": { "status": "ok", "percent": 30, "resetsAt": "2026-09-23T00:00:00Z" },
                "monthly": { "status": "ok", "percent": 12, "resetsAt": "2026-10-16T00:00:00Z" },
            }})
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            labels(&meters),
            [("5-hour", 42.0), ("Weekly", 30.0), ("Monthly", 12.0)]
        );
        assert_eq!(
            meters
                .windows
                .iter()
                .map(|limit| limit.window_minutes)
                .collect::<Vec<_>>(),
            [300, 10_080, 43_200]
        );
        assert_eq!(
            meters.windows[0].resets_at,
            Some(date("2026-09-16T16:27:38.287Z"))
        );
        let partial = opencode_go(
            &json!({ "usage": {
                "rolling": { "status": "ok", "percent": 5, "resetsAt": null },
                "weekly": { "status": "expired", "percent": 50, "resetsAt": null },
                "monthly": { "percent": 50, "resetsAt": null },
            }})
            .to_string(),
        )
        .unwrap();
        assert_eq!(labels(&partial), [("5-hour", 5.0)]);
        assert_eq!(
            opencode_go("nope"),
            Err("OpenCode Go response was not JSON")
        );
        assert_eq!(
            opencode_go("{}"),
            Err("OpenCode Go usage response was unexpected")
        );
    }

    #[test]
    fn reset_times_and_the_latest_spent_window() {
        assert_eq!(reset_time(&json!(1_738_425_600)), Some(1_738_425_600_000));
        assert_eq!(
            reset_time(&json!(1_738_425_600_000_i64)),
            Some(1_738_425_600_000)
        );
        assert_eq!(reset_time(&json!("1738425600")), Some(1_738_425_600_000));
        assert_eq!(reset_time(&json!(" ")), None);
        assert_eq!(reset_time(&json!(0)), None);
        let meters = claude(
            r#"{"five_hour":{"utilization":100,"resets_at":2000},
                "seven_day":{"utilization":100,"resets_at":9000},
                "seven_day_opus":{"utilization":100,"resets_at":99000}}"#,
            NOW,
        )
        .unwrap();
        assert_eq!(exhausted_reset(&meters.windows), Some(9_000_000));
        let room = claude(
            r#"{"five_hour":{"utilization":100,"resets_at":2000},
                "seven_day":{"utilization":40,"resets_at":9000}}"#,
            NOW,
        )
        .unwrap();
        assert_eq!(exhausted_reset(&room.windows), Some(2_000_000));
        assert_eq!(exhausted_reset(&[]), None);
    }
}
