use super::time::{ClockFormat, DateText, format_clock, format_clock_text};
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp};

pub fn reminder_time(preset: &str, now: i64, tz: &TimeZone) -> Option<i64> {
    if preset == "reminder:1h" {
        return now.checked_add(3_600_000);
    }
    if preset == "reminder:3h" {
        return now.checked_add(10_800_000);
    }
    let date = tz
        .to_datetime(Timestamp::from_millisecond(now).ok()?)
        .date();
    let (days, hour) = match preset {
        "reminder:evening" => (0, 18),
        "reminder:tomorrow" => (1, 9),
        "reminder:next-week" => {
            let ahead = (8 - i64::from(date.weekday().to_sunday_zero_offset())) % 7;
            (if ahead == 0 { 7 } else { ahead }, 9)
        }
        _ => return None,
    };
    let at = date
        .checked_add(Span::new().days(days))
        .ok()?
        .at(hour, 0, 0, 0)
        .to_zoned(tz.clone())
        .ok()?
        .timestamp()
        .as_millisecond();
    (at > now).then_some(at)
}

pub struct Preset {
    pub id: &'static str,
    pub label: String,
    pub due_at: Option<i64>,
}

pub fn reminder_presets(
    now: i64,
    clock: ClockFormat,
    tz: &TimeZone,
    text: &dyn DateText,
) -> Vec<Preset> {
    let in_hours = |id| {
        reminder_time(id, now, tz)
            .map(|at| format_clock(at, clock, tz, text))
            .unwrap_or_default()
    };
    [
        (
            "reminder:1h",
            format!("In 1 hour ({})", in_hours("reminder:1h")),
        ),
        (
            "reminder:3h",
            format!("In 3 hours ({})", in_hours("reminder:3h")),
        ),
        (
            "reminder:evening",
            format!("This evening ({})", format_clock_text("18:00", clock, text)),
        ),
        (
            "reminder:tomorrow",
            format!("Tomorrow ({})", format_clock_text("9:00", clock, text)),
        ),
        (
            "reminder:next-week",
            format!("Next week (Mon {})", format_clock_text("9:00", clock, text)),
        ),
    ]
    .into_iter()
    .map(|(id, label)| Preset {
        id,
        label,
        due_at: reminder_time(id, now, tz),
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reminder_times_follow_typescript_week_boundaries_and_daylight_saving_changes() {
        let cases: serde_json::Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../packages/core/vectors/reminders/time.json"
        )))
        .expect("shared reminder cases");
        for case in cases.as_array().expect("cases") {
            let input = &case["input"];
            let tz =
                TimeZone::get(input["timezone"].as_str().expect("zone")).expect("bundled zone");
            assert_eq!(
                serde_json::to_value(reminder_time(
                    input["preset"].as_str().expect("preset"),
                    input["now"].as_i64().expect("clock"),
                    &tz
                ))
                .expect("time"),
                case["output"],
                "{input}"
            );
        }
    }
}
