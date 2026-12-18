use jiff::tz::TimeZone;
use minicode_app_client::rules::accounts as rules;
use minicode_app_client::rules::time::{
    AgoStyle, ClockFormat, DateText, format_ago, format_clock, local_day,
};

use crate::readings::Meter;

const HOUR_MINUTES: u64 = 60;
const DAY_MINUTES: u64 = 24 * HOUR_MINUTES;
const CAPTION_DAYS: u64 = 30;

pub fn percent(used: f64) -> String {
    if used <= 0. {
        return "0".to_owned();
    }
    if !(used < 1. || (used > 99. && used < 100.)) {
        return format!("{}", used.round() as i64);
    }
    let tenths = (used * 10.).round() / 10.;
    if tenths < 0.1 {
        "<0.1".to_owned()
    } else if tenths > 99.9 {
        ">99.9".to_owned()
    } else {
        format!("{tenths:.1}")
    }
}

pub fn caption(meter: &Meter) -> Option<String> {
    let minutes = meter.window_minutes;
    if meter.model_cap || minutes == 0 {
        return None;
    }
    if minutes < DAY_MINUTES && minutes.is_multiple_of(HOUR_MINUTES) {
        return Some(format!("{}h", minutes / HOUR_MINUTES));
    }
    let days = minutes / DAY_MINUTES;
    (minutes.is_multiple_of(DAY_MINUTES) && days < CAPTION_DAYS).then(|| format!("{days}d"))
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct ResetLine {
    pub lead: &'static str,
    pub countdown: Option<String>,
    pub stamp: String,
}

pub struct Clock<'a> {
    pub format: ClockFormat,
    pub zone: &'a TimeZone,
    pub text: &'a dyn DateText,
}

impl Clock<'_> {
    pub fn stamp(&self, at: i64, now: i64) -> String {
        if local_day(at, self.zone) == local_day(now, self.zone) {
            format_clock(at, self.format, self.zone, self.text)
        } else {
            rules::reset_time(at, now, self.format, self.zone, self.text)
        }
    }

    pub fn reset_line(&self, resets_at: Option<i64>, now: i64) -> Option<ResetLine> {
        let at = resets_at?;
        let stamp = self.stamp(at, now);
        Some(if at <= now {
            ResetLine {
                lead: "resets ",
                countdown: None,
                stamp,
            }
        } else {
            ResetLine {
                lead: "resets in ",
                countdown: Some(rules::format_reset_duration(at - now)),
                stamp,
            }
        })
    }

    pub fn last_reading(&self, read_at: Option<i64>, now: i64) -> String {
        match read_at.filter(|at| *at > 0) {
            Some(at) => format!(
                "Last reading {}",
                format_ago(at, now, AgoStyle::Compact, self.zone, self.text)
            ),
            None => "No reading yet".to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meter(minutes: u64, model_cap: bool) -> Meter {
        Meter {
            id: "w".into(),
            label: "Window".into(),
            used: 10.,
            window_minutes: minutes,
            resets_at: None,
            model_cap,
        }
    }

    #[test]
    fn format_keeps_a_tenth_only_inside_a_point_of_either_end() {
        assert_eq!(percent(0.), "0");
        assert_eq!(percent(0.04), "<0.1");
        assert_eq!(percent(0.4), "0.4");
        assert_eq!(percent(1.), "1");
        assert_eq!(percent(62.4), "62");
        assert_eq!(percent(99.6), "99.6");
        assert_eq!(percent(99.97), ">99.9");
        assert_eq!(percent(100.), "100");
        assert_eq!(percent(140.), "140");
    }

    #[test]
    fn format_captions_whole_hour_and_day_windows_of_account_limits_only() {
        assert_eq!(caption(&meter(300, false)).as_deref(), Some("5h"));
        assert_eq!(caption(&meter(10_080, false)).as_deref(), Some("7d"));
        assert_eq!(caption(&meter(10_080, true)), None);
        assert_eq!(caption(&meter(90, false)), None);
        assert_eq!(caption(&meter(0, false)), None);
        assert_eq!(caption(&meter(43_200, false)), None);
    }
}
