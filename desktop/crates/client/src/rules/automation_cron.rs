use super::automations::AUTOMATION_WEEKDAYS;
use super::time::{ClockFormat, DateText, format_clock_text};

const MONTHS: [(&str, u8); 12] = [
    ("January", 31),
    ("February", 29),
    ("March", 31),
    ("April", 30),
    ("May", 31),
    ("June", 30),
    ("July", 31),
    ("August", 31),
    ("September", 30),
    ("October", 31),
    ("November", 30),
    ("December", 31),
];
const MONTH_ABBRS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const WEEKDAY_ABBRS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
const SHORTEST_MONTH: u8 = 28;
const LISTED_AT_MOST: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
struct ParsedCron {
    minutes: Vec<u8>,
    hours: Vec<u8>,
    days: Vec<u8>,
    months: Vec<u8>,
    weekdays: Vec<u8>,
    any_day: bool,
    any_weekday: bool,
}

impl ParsedCron {
    fn parse(text: &str) -> Option<Self> {
        let fields: Vec<&str> = text.split_whitespace().collect();
        let [minute, hour, day, month, weekday] = fields.as_slice() else {
            return None;
        };
        let minutes = field_values(minute, 0, 59, &[])?;
        let hours = field_values(hour, 0, 23, &[])?;
        let days = field_values(day, 1, 31, &[])?;
        let months = field_values(month, 1, 12, &MONTH_ABBRS)?;
        let mut weekdays = field_values(weekday, 0, 7, &WEEKDAY_ABBRS)?;
        for value in &mut weekdays {
            *value %= 7;
        }
        weekdays.sort_unstable();
        weekdays.dedup();
        let spec = Self {
            minutes,
            hours,
            days,
            months,
            weekdays,
            any_day: day.starts_with('*'),
            any_weekday: weekday.starts_with('*'),
        };
        spec.has_a_day().then_some(spec)
    }

    fn has_a_day(&self) -> bool {
        if !self.any_day && !self.any_weekday {
            return !self.months.is_empty() && !self.weekdays.is_empty();
        }
        self.months.iter().any(|&month| {
            let max_days = MONTHS[usize::from(month - 1)].1;
            self.days.iter().any(|&day| day <= max_days)
        })
    }
}

fn field_value(text: &str, min: u32, max: u32, names: &[&str]) -> Option<u32> {
    if text.is_empty() {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    if let Some(index) = names.iter().position(|name| *name == lower) {
        return Some(min + index as u32);
    }
    if !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse::<u32>()
        .ok()
        .filter(|value| (min..=max).contains(value))
}

fn field_values(text: &str, min: u32, max: u32, names: &[&str]) -> Option<Vec<u8>> {
    let mut values = Vec::new();
    for part in text.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((range, step_text)) => {
                if step_text.is_empty() || !step_text.bytes().all(|byte| byte.is_ascii_digit()) {
                    return None;
                }
                let step = step_text.parse::<u32>().ok().filter(|step| *step > 0)?;
                (range, Some(step))
            }
            None => (part, None),
        };
        let (first, last) = if range == "*" {
            (min, max)
        } else if let Some((left, right)) = range.split_once('-') {
            let first = field_value(left, min, max, names)?;
            let last = field_value(right, min, max, names)?;
            if first > last {
                return None;
            }
            (first, last)
        } else {
            let first = field_value(range, min, max, names)?;
            (first, if step.is_some() { max } else { first })
        };
        let mut at = Some(first);
        while let Some(value) = at.filter(|value| *value <= last) {
            values.push(u8::try_from(value).ok()?);
            at = value.checked_add(step.unwrap_or(1));
        }
    }
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    values.dedup();
    Some(values)
}

fn listed(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [only] => only.clone(),
        [head @ .., tail] => format!("{} and {tail}", head.join(", ")),
    }
}

fn spans(values: &[u8], name: impl Fn(u8) -> String) -> String {
    let mut parts = Vec::new();
    let mut start = 0;
    while start < values.len() {
        let mut end = start;
        while end + 1 < values.len() && values[end + 1] == values[end] + 1 {
            end += 1;
        }
        if end - start >= 2 {
            parts.push(format!("{} to {}", name(values[start]), name(values[end])));
        } else {
            for &value in &values[start..=end] {
                parts.push(name(value));
            }
        }
        start = end + 1;
    }
    listed(&parts)
}

fn ordinal(value: u8) -> String {
    let suffix = if (11..=13).contains(&value) {
        "th"
    } else {
        match value % 10 {
            1 => "st",
            2 => "nd",
            3 => "rd",
            _ => "th",
        }
    };
    format!("{value}{suffix}")
}

fn even_step(values: &[u8], size: u8) -> Option<u8> {
    let first = *values.first()?;
    if first != 0 {
        return None;
    }
    let step = if values.len() > 1 {
        values[1].checked_sub(first)?
    } else {
        size
    };
    if step == 0 || values.len() * usize::from(step) != usize::from(size) {
        return None;
    }
    values
        .iter()
        .enumerate()
        .all(|(index, &value)| usize::from(value) == index * usize::from(step))
        .then_some(step)
}

fn minutes_text(minutes: &[u8]) -> Option<String> {
    if let Some(step) = even_step(minutes, 60) {
        if step == 1 {
            return Some("every minute".to_owned());
        }
        if step < 60 && minutes.len() > 2 {
            return Some(format!("every {step} minutes"));
        }
    }
    if minutes.len() <= LISTED_AT_MOST {
        let marks: Vec<String> = minutes
            .iter()
            .map(|minute| format!(":{minute:02}"))
            .collect();
        return Some(format!("every hour at {}", listed(&marks)));
    }
    None
}

enum TimeText {
    At(String),
    Every(String),
}

fn time_text(
    minutes: &[u8],
    hours: &[u8],
    clock: ClockFormat,
    text: &dyn DateText,
) -> Option<TimeText> {
    let wall =
        |hour: u8, minute: u8| format_clock_text(&format!("{hour:02}:{minute:02}"), clock, text);
    if minutes.len() * hours.len() <= LISTED_AT_MOST {
        let items: Vec<String> = hours
            .iter()
            .flat_map(|&hour| minutes.iter().map(move |&minute| wall(hour, minute)))
            .collect();
        return Some(TimeText::At(format!("at {}", listed(&items))));
    }
    let often = minutes_text(minutes);
    if hours.len() == 24 {
        return often.map(TimeText::Every);
    }
    if let Some(step) = even_step(hours, 24)
        && minutes.len() == 1
    {
        return Some(TimeText::Every(format!(
            "every {step} hours at :{:02}",
            minutes[0]
        )));
    }
    let first_hour = *hours.first()?;
    let last_hour = *hours.last()?;
    let often = often?;
    if usize::from(last_hour - first_hour) != hours.len() - 1 {
        return None;
    }
    let span = format!(
        "from {} to {}",
        wall(first_hour, *minutes.first()?),
        wall(last_hour, *minutes.last()?)
    );
    if minutes.len() == 1 {
        return Some(TimeText::Every(format!("every hour {span}")));
    }
    (!often.starts_with("every hour")).then(|| TimeText::Every(format!("{often} {span}")))
}

fn weekday_text(weekdays: &[u8]) -> String {
    if weekdays == [1, 2, 3, 4, 5] {
        return "every weekday".to_owned();
    }
    let mut from_monday: Vec<u8> = weekdays.iter().map(|&day| (day + 6) % 7).collect();
    from_monday.sort_unstable();
    format!(
        "every {}",
        spans(&from_monday, |day| {
            AUTOMATION_WEEKDAYS[usize::from((day + 1) % 7)].to_owned()
        })
    )
}

fn dates_text(days: &[u8], months: &[u8]) -> Option<String> {
    if months.len() == 12 {
        let scope = if *days.last()? <= SHORTEST_MONTH {
            "every"
        } else {
            "the"
        };
        return Some(format!("on the {} of {scope} month", spans(days, ordinal)));
    }
    let dated: Vec<(u8, Vec<u8>)> = months
        .iter()
        .filter_map(|&month| {
            let max_days = MONTHS[usize::from(month - 1)].1;
            let matched: Vec<u8> = days
                .iter()
                .copied()
                .filter(|&day| day <= max_days)
                .collect();
            (!matched.is_empty()).then_some((month, matched))
        })
        .collect();
    if dated.is_empty() {
        return None;
    }
    let leap_day = dated
        .iter()
        .any(|(month, matched)| *month == 2 && matched.contains(&29));
    if leap_day {
        return (dated.len() == 1 && dated[0].1.len() == 1)
            .then(|| "every leap year on February 29".to_owned());
    }
    let items: Vec<String> = dated
        .into_iter()
        .map(|(month, matched)| {
            format!(
                "{} {}",
                MONTHS[usize::from(month - 1)].0,
                spans(&matched, |day| day.to_string())
            )
        })
        .collect();
    Some(format!("every year on {}", listed(&items)))
}

fn day_text(spec: &ParsedCron) -> Option<String> {
    let any_month = spec.months.len() == 12;
    let in_months = if any_month {
        String::new()
    } else {
        format!(
            " in {}",
            spans(&spec.months, |month| {
                MONTHS[usize::from(month - 1)].0.to_owned()
            })
        )
    };
    let any_date = spec.days.len() == 31;
    let any_weekday = spec.weekdays.len() == 7;
    let both = spec.any_day || spec.any_weekday;
    if if both {
        any_date && any_weekday
    } else {
        any_date || any_weekday
    } {
        return Some(format!("every day{in_months}"));
    }
    if both && any_date {
        return Some(format!("{}{in_months}", weekday_text(&spec.weekdays)));
    }
    if both && any_weekday {
        return dates_text(&spec.days, &spec.months);
    }
    if both || !any_month {
        return None;
    }
    Some(format!(
        "{} and {}",
        dates_text(&spec.days, &spec.months)?,
        weekday_text(&spec.weekdays)
    ))
}

fn capitalize(text: String) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

pub fn describe_cron(cron: &str, clock: ClockFormat, text: &dyn DateText) -> Option<String> {
    let spec = ParsedCron::parse(cron)?;
    let when = time_text(&spec.minutes, &spec.hours, clock, text)?;
    let on = day_text(&spec)?;
    let words = match when {
        TimeText::At(at) => format!("{on} {at}"),
        TimeText::Every(every) if on == "every day" => every,
        TimeText::Every(every) => format!("{every}, {on}"),
    };
    Some(capitalize(words))
}

#[cfg(test)]
mod tests {
    use jiff::civil::{Date, DateTime, Time};

    use super::*;

    struct Plain;

    impl DateText for Plain {
        fn date(&self, day: Date, _: bool) -> String {
            format!("{}/{}", day.month(), day.day())
        }
        fn weekday(&self, day: Date, _: bool) -> String {
            format!("{:?}", day.weekday())[..3].to_owned()
        }
        fn clock(&self, time: Time, clock: ClockFormat) -> String {
            match clock {
                ClockFormat::TwentyFourHour => format!("{:02}:{:02}", time.hour(), time.minute()),
                ClockFormat::TwelveHour => {
                    let period = if time.hour() >= 12 { "PM" } else { "AM" };
                    let hour = match time.hour() % 12 {
                        0 => 12,
                        hour => hour,
                    };
                    format!("{hour}:{:02} {period}", time.minute())
                }
            }
        }
        fn date_time(&self, at: DateTime) -> String {
            at.to_string()
        }
    }

    #[test]
    fn describes_common_and_calendar_crons_in_plain_language() {
        for (cron, expected) in [
            (
                "30 17 24,25 12 *",
                "Every year on December 24 and 25 at 17:30",
            ),
            ("0 9 * * *", "Every day at 09:00"),
            ("0 9 * * mon-FRI", "Every weekday at 09:00"),
            ("0 9 * * 1,3", "Every Monday and Wednesday at 09:00"),
            ("0 9 * * 6,7", "Every Saturday and Sunday at 09:00"),
            ("0 9,17 * * 0", "Every Sunday at 09:00 and 17:00"),
            ("0 9 1 * *", "On the 1st of every month at 09:00"),
            (
                "0 9 11-13,22,23 * *",
                "On the 11th to 13th, 22nd and 23rd of every month at 09:00",
            ),
            (
                "0 0 1 JAN,jul *",
                "Every year on January 1 and July 1 at 00:00",
            ),
            ("0 9 * 6-8 1", "Every Monday in June to August at 09:00"),
            ("0 9 * 6 *", "Every day in June at 09:00"),
            ("* * * * *", "Every minute"),
            ("*/15 * * * *", "Every 15 minutes"),
            ("5 * * * *", "Every hour at :05"),
            ("0 */2 * * *", "Every 2 hours at :00"),
            ("15 */2 * * 1-5", "Every 2 hours at :15, every weekday"),
            (
                "0 9-17 * * 1-5",
                "Every hour from 09:00 to 17:00, every weekday",
            ),
            ("*/15 9-17 * * *", "Every 15 minutes from 09:00 to 17:45"),
        ] {
            assert_eq!(
                describe_cron(cron, ClockFormat::TwentyFourHour, &Plain).as_deref(),
                Some(expected),
                "{cron}"
            );
        }
    }

    #[test]
    fn respects_twelve_hour_clock_setting() {
        assert_eq!(
            describe_cron("30 17 24,25 12 *", ClockFormat::TwelveHour, &Plain).as_deref(),
            Some("Every year on December 24 and 25 at 5:30 PM")
        );
        assert_eq!(
            describe_cron("0 9-17 * * 1-5", ClockFormat::TwelveHour, &Plain).as_deref(),
            Some("Every hour from 9:00 AM to 5:00 PM, every weekday")
        );
    }

    #[test]
    fn matches_backend_vixie_and_calendar_semantics_without_overpromising() {
        assert_eq!(
            describe_cron("0 9 13 * 5", ClockFormat::TwentyFourHour, &Plain).as_deref(),
            Some("On the 13th of every month and every Friday at 09:00")
        );
        assert_eq!(
            describe_cron("0 9 1-31 * 5", ClockFormat::TwentyFourHour, &Plain).as_deref(),
            Some("Every day at 09:00")
        );
        assert_eq!(
            describe_cron("0 9 */2 * 1", ClockFormat::TwentyFourHour, &Plain),
            None
        );
        assert_eq!(
            describe_cron("0 9 31 * *", ClockFormat::TwentyFourHour, &Plain).as_deref(),
            Some("On the 31st of the month at 09:00")
        );
        assert_eq!(
            describe_cron("0 9 30 1,2 *", ClockFormat::TwentyFourHour, &Plain).as_deref(),
            Some("Every year on January 30 at 09:00")
        );
        assert_eq!(
            describe_cron("0 9 29 2 *", ClockFormat::TwentyFourHour, &Plain).as_deref(),
            Some("Every leap year on February 29 at 09:00")
        );
        assert_eq!(
            describe_cron("0 9 28,29 2 *", ClockFormat::TwentyFourHour, &Plain),
            None
        );
        assert_eq!(
            describe_cron("0 9 30 2 *", ClockFormat::TwentyFourHour, &Plain),
            None
        );
        assert_eq!(
            describe_cron("5/4294967291 1 * * *", ClockFormat::TwentyFourHour, &Plain).as_deref(),
            Some("Every day at 01:05")
        );
    }

    #[test]
    fn leaves_unparseable_or_ambiguous_crons_undescribed() {
        for cron in [
            "",
            "@daily",
            "0 9 * *",
            "0 9 * * * *",
            "60 * * * *",
            "* 24 * * *",
            "0 9 0 * *",
            "0 9 * 13 *",
            "0 9 * * 8",
            "0 9 * * monday",
            "5-1 * * * *",
            "*/0 * * * *",
            "+5 * * * *",
            "*/+5 * * * *",
            "0 9 L * *",
            "0 9 * * 5#2",
            "0 9 ? * 1",
            "1-2-3 * * * *",
            "0 9 * * sat-sun",
            "*/7 * * * *",
            "1-9 3,7 * * *",
        ] {
            assert_eq!(
                describe_cron(cron, ClockFormat::TwentyFourHour, &Plain),
                None,
                "{cron:?}"
            );
        }
    }
}
