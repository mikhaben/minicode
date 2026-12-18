use jiff::Span;
use jiff::tz::TimeZone;
use serde_json::{Map, Value};

use minicode_protocol::accounts::{LimitWindow, LimitWindowKind};

use super::{
    MONTHLY_MINUTES, SESSION_MINUTES, WEEKLY_MINUTES, Window, Windows, clamp, limit, number,
    record, scoped_weekly, usage_window,
};

const EXTRA_USAGE_LABEL: &str = "Extra usage";

pub(super) fn windows(rec: &Map<String, Value>, now: i64) -> Vec<LimitWindow> {
    let quota = Windows {
        session: usage_window(rec.get("five_hour"), SESSION_MINUTES),
        weekly: usage_window(rec.get("seven_day"), WEEKLY_MINUTES)
            .or_else(|| usage_window(rec.get("seven_day_oauth_apps"), WEEKLY_MINUTES)),
        monthly: None,
        scoped: scoped_weekly(rec),
    }
    .into_list();
    if !quota.is_empty() {
        return quota;
    }
    spend_only_extra_usage(rec.get("extra_usage"), now)
        .map(|window| {
            limit(
                LimitWindowKind::Monthly,
                None,
                EXTRA_USAGE_LABEL.to_owned(),
                window,
            )
        })
        .into_iter()
        .collect()
}

fn spend_only_extra_usage(raw: Option<&Value>, now: i64) -> Option<Window> {
    let rec = record(raw?)?;
    if rec.get("is_enabled") != Some(&Value::Bool(true)) {
        return None;
    }
    let cap = number(rec, "monthly_limit").filter(|cap| *cap > 0.0)?;
    let spent = number(rec, "used_credits").unwrap_or(0.0);
    Some(Window {
        used: clamp(spent / cap * 100.0),
        minutes: MONTHLY_MINUTES,
        resets_at: first_of_next_utc_month(now),
    })
}

fn first_of_next_utc_month(now: i64) -> Option<i64> {
    let today = jiff::Timestamp::from_millisecond(now)
        .ok()?
        .to_zoned(TimeZone::UTC)
        .date();
    let next = today
        .first_of_month()
        .checked_add(Span::new().months(1))
        .ok()?;
    Some(
        next.to_zoned(TimeZone::UTC)
            .ok()?
            .timestamp()
            .as_millisecond(),
    )
}

#[cfg(test)]
mod tests {
    use super::super::claude;

    const NOV_20_2026: i64 = 1_795_132_800_000;
    const DEC_1_2026: i64 = 1_796_083_200_000;

    fn shown(body: &str) -> Vec<(String, f64, u64, Option<i64>)> {
        claude(body, NOV_20_2026)
            .unwrap()
            .windows
            .into_iter()
            .map(|window| {
                (
                    window.label,
                    window.used_percent,
                    window.window_minutes,
                    window.resets_at,
                )
            })
            .collect()
    }

    #[test]
    fn a_team_login_with_personal_limits_shows_them_and_not_its_extra_usage() {
        let team = r#"{
            "five_hour": {"utilization": 0.0, "resets_at": null},
            "seven_day": {"utilization": 3.0, "resets_at": null},
            "seven_day_oauth_apps": null,
            "seven_day_opus": null,
            "seven_day_sonnet": null,
            "limits": [{"kind": "weekly_scoped", "group": "weekly", "percent": 0,
                "resets_at": null,
                "scope": {"model": {"id": "claude-fable", "display_name": "Fable"}}}],
            "extra_usage": {"is_enabled": true, "monthly_limit": 10000, "used_credits": 2500,
                "utilization": 25.0, "currency": "USD"},
            "cedar_ember": {"eligible": false, "grants": []}
        }"#;
        assert_eq!(
            shown(team),
            vec![
                ("5-hour".to_owned(), 0.0, 300, None),
                ("Weekly".to_owned(), 3.0, 10_080, None),
                ("Fable weekly".to_owned(), 0.0, 10_080, None),
            ]
        );
        assert!(claude(team, NOV_20_2026).unwrap().resets.is_empty());
    }

    #[test]
    fn a_weekly_limit_only_under_oauth_apps_is_the_weekly_window() {
        let body = r#"{"five_hour": null, "seven_day": null,
            "seven_day_oauth_apps": {"utilization": 61.0, "resets_at": null}}"#;
        assert_eq!(shown(body), vec![("Weekly".to_owned(), 61.0, 10_080, None)]);
        let both = r#"{"seven_day": {"utilization": 12.0, "resets_at": null},
            "seven_day_oauth_apps": {"utilization": 61.0, "resets_at": null}}"#;
        assert_eq!(shown(both), vec![("Weekly".to_owned(), 12.0, 10_080, None)]);
    }

    #[test]
    fn a_spend_only_enterprise_login_shows_its_capped_extra_usage_until_next_month() {
        let enterprise = r#"{
            "five_hour": null,
            "seven_day": null,
            "seven_day_oauth_apps": null,
            "extra_usage": {"is_enabled": true, "monthly_limit": 50000, "used_credits": 12500,
                "utilization": 25.0, "currency": "USD"}
        }"#;
        assert_eq!(
            shown(enterprise),
            vec![("Extra usage".to_owned(), 25.0, 43_200, Some(DEC_1_2026))]
        );
    }

    #[test]
    fn a_login_without_limits_or_a_capped_extra_usage_shows_no_meter() {
        for body in [
            r#"{"five_hour": null, "seven_day": null}"#,
            r#"{"five_hour": null, "seven_day": null, "extra_usage": {"is_enabled": false,
                "monthly_limit": 50000, "used_credits": 100}}"#,
            r#"{"five_hour": null, "seven_day": null, "extra_usage": {"is_enabled": true,
                "monthly_limit": null, "used_credits": 100}}"#,
            r#"{"five_hour": null, "seven_day": null, "extra_usage": {"is_enabled": true,
                "monthly_limit": 0, "used_credits": 100}}"#,
        ] {
            assert!(shown(body).is_empty(), "{body}");
        }
    }
}
