use jiff::Timestamp;
use jiff::civil::{Date, DateTime, Time};
use jiff::tz::TimeZone;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockFormat {
    TwelveHour,
    TwentyFourHour,
}

impl ClockFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            ClockFormat::TwelveHour => "12h",
            ClockFormat::TwentyFourHour => "24h",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockPref {
    System,
    Fixed(ClockFormat),
}

pub fn resolve_clock(pref: ClockPref, system: ClockFormat) -> ClockFormat {
    match pref {
        ClockPref::System => system,
        ClockPref::Fixed(format) => format,
    }
}

pub trait DateText {
    fn date(&self, day: Date, with_year: bool) -> String;
    fn weekday(&self, day: Date, long: bool) -> String;
    fn clock(&self, time: Time, clock: ClockFormat) -> String;
    fn date_time(&self, at: DateTime) -> String;
}

const SECOND_MS: f64 = 1000.;
const WEEKDAY_SPAN: i64 = 6;

fn local(at_ms: i64, tz: &TimeZone) -> Option<DateTime> {
    Timestamp::from_millisecond(at_ms)
        .ok()
        .map(|at| tz.to_datetime(at))
}

pub fn local_day(at_ms: i64, tz: &TimeZone) -> Option<Date> {
    local(at_ms, tz).map(|at| at.date())
}

fn calendar_days(from_ms: i64, to_ms: i64, tz: &TimeZone) -> Option<i64> {
    let span = local_day(from_ms, tz)?.until(local_day(to_ms, tz)?).ok()?;
    Some(i64::from(span.get_days()))
}

pub fn format_relative(value_ms: i64, now_ms: i64, tz: &TimeZone, text: &dyn DateText) -> String {
    if value_ms <= 0 {
        return String::new();
    }
    match compact_age(value_ms, now_ms) {
        CompactAge::UnderMinute => "now".into(),
        CompactAge::Span(span) => span,
        CompactAge::WeekOrMore => format_date(value_ms, now_ms, tz, text),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgoStyle {
    Compact,
    Worded,
}

enum CompactAge {
    UnderMinute,
    Span(String),
    WeekOrMore,
}

fn compact_age(value_ms: i64, now_ms: i64) -> CompactAge {
    let seconds = ((now_ms - value_ms) as f64 / SECOND_MS).round().max(0.) as i64;
    if seconds < 60 {
        return CompactAge::UnderMinute;
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        return CompactAge::Span(format!("{minutes}m"));
    }
    let hours = minutes / 60;
    if hours < 24 {
        let rest = minutes % 60;
        return CompactAge::Span(if rest > 0 {
            format!("{hours}h {rest}m")
        } else {
            format!("{hours}h")
        });
    }
    let days = hours / 24;
    if days < 7 {
        return CompactAge::Span(format!("{days}d"));
    }
    CompactAge::WeekOrMore
}

const MS_PER_MINUTE: i64 = 60_000;
const HOUR_MINUTES: i64 = 60;
const DAY_MINUTES: i64 = 24 * HOUR_MINUTES;
const TWO_DAY_MINUTES: i64 = 2 * DAY_MINUTES;

pub fn format_ago(
    value_ms: i64,
    now_ms: i64,
    style: AgoStyle,
    tz: &TimeZone,
    text: &dyn DateText,
) -> String {
    if value_ms <= 0 {
        return String::new();
    }
    match style {
        AgoStyle::Compact => match compact_age(value_ms, now_ms) {
            CompactAge::UnderMinute => "just now".into(),
            CompactAge::Span(span) => format!("{span} ago"),
            CompactAge::WeekOrMore => format_date(value_ms, now_ms, tz, text),
        },
        AgoStyle::Worded => match (now_ms - value_ms).div_euclid(MS_PER_MINUTE) {
            ..1 => "Just now".into(),
            minutes @ 1..HOUR_MINUTES => format!("{minutes} min ago"),
            minutes @ HOUR_MINUTES..DAY_MINUTES => format!("{} h ago", minutes / HOUR_MINUTES),
            DAY_MINUTES..TWO_DAY_MINUTES => "Yesterday".into(),
            _ => format_date(value_ms, now_ms, tz, text),
        },
    }
}

pub fn format_date(at_ms: i64, now_ms: i64, tz: &TimeZone, text: &dyn DateText) -> String {
    let (Some(at), Some(now)) = (local(at_ms, tz), local(now_ms, tz)) else {
        return String::new();
    };
    text.date(at.date(), at.year() != now.year())
}

pub fn format_clock(at_ms: i64, clock: ClockFormat, tz: &TimeZone, text: &dyn DateText) -> String {
    local(at_ms, tz)
        .map(|at| text.clock(at.time(), clock))
        .unwrap_or_default()
}

pub fn format_clock_text(hhmm: &str, clock: ClockFormat, text: &dyn DateText) -> String {
    let digits = |part: &str, lengths: &[usize]| {
        (lengths.contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| part.parse::<u32>().ok())
            .flatten()
    };
    let wall = hhmm.split_once(':').and_then(|(hours, minutes)| {
        let total = digits(hours, &[1, 2])? * 60 + digits(minutes, &[2])?;
        Time::new(
            i8::try_from(total / 60 % 24).ok()?,
            i8::try_from(total % 60).ok()?,
            0,
            0,
        )
        .ok()
    });
    match wall {
        Some(time) => text.clock(time, clock),
        None => hhmm.to_owned(),
    }
}

fn near_day(days: i64) -> Option<&'static str> {
    match days {
        0 => Some("Today"),
        -1 => Some("Yesterday"),
        1 => Some("Tomorrow"),
        _ => None,
    }
}

pub fn format_day_time(
    at_ms: i64,
    now_ms: i64,
    clock: ClockFormat,
    tz: &TimeZone,
    text: &dyn DateText,
) -> String {
    let (Some(at), Some(days)) = (local(at_ms, tz), calendar_days(now_ms, at_ms, tz)) else {
        return String::new();
    };
    let time = text.clock(at.time(), clock);
    if let Some(near) = near_day(days) {
        format!("{near} {time}")
    } else if days.abs() <= WEEKDAY_SPAN {
        format!("{} {time}", text.weekday(at.date(), false))
    } else {
        format!("{}, {time}", format_date(at_ms, now_ms, tz, text))
    }
}

pub fn spoken_time(text: &str, in_sentence: bool) -> String {
    match text.split_once(' ') {
        Some((day @ ("Today" | "Yesterday" | "Tomorrow"), rest)) if in_sentence => {
            format!("{} {rest}", day.to_lowercase())
        }
        _ => text.to_owned(),
    }
}

const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const DAY_MS: i64 = 24 * HOUR_MS;
const NEXT_WEEKDAY_SPAN_MS: i64 = 7 * DAY_MS;

pub fn format_next_run(
    at_ms: i64,
    now_ms: i64,
    clock: ClockFormat,
    tz: &TimeZone,
    text: &dyn DateText,
) -> String {
    let (Some(at), Some(now)) = (local(at_ms, tz), local(now_ms, tz)) else {
        return String::new();
    };
    let time = text.clock(at.time(), clock);
    let ahead = at_ms - now_ms;
    if ahead < HOUR_MS {
        let minutes = ((ahead as f64 / MINUTE_MS as f64).round() as i64).max(1);
        format!("in {minutes}m at {time}")
    } else if ahead < DAY_MS {
        format!("in {}h at {time}", ahead / HOUR_MS)
    } else if ahead < NEXT_WEEKDAY_SPAN_MS {
        format!("next {} {time}", text.weekday(at.date(), false))
    } else if at.year() == now.year() {
        format!("{} {time}", text.date(at.date(), false))
    } else {
        format!("{}, {time}", text.date(at.date(), true))
    }
}

fn twelve_hour_time(text: &str) -> Option<(usize, String)> {
    let bytes = text.as_bytes();
    let hours = bytes
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if !(1..=2).contains(&hours) || bytes.get(hours) != Some(&b':') {
        return None;
    }
    let minutes = &text[hours + 1..];
    if minutes.len() < 2 || !minutes.as_bytes()[..2].iter().all(u8::is_ascii_digit) {
        return None;
    }
    let after = &minutes[2..];
    let meridiem = after.strip_prefix(' ').unwrap_or(after);
    let pm = if meridiem.starts_with("PM") {
        true
    } else if meridiem.starts_with("AM") {
        false
    } else {
        return None;
    };
    let tail = &meridiem[2..];
    if tail.chars().next().is_some_and(char::is_alphanumeric) {
        return None;
    }
    let hour = text[..hours]
        .parse::<u32>()
        .ok()
        .filter(|hour| (1..=12).contains(hour))?;
    let hour = hour % 12 + if pm { 12 } else { 0 };
    Some((
        text.len() - tail.len(),
        format!("{hour:02}:{}", &minutes[..2]),
    ))
}

pub fn clock_times_in(text: &str, clock: ClockFormat, dates: &dyn DateText) -> String {
    let mut out = String::new();
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        let starts = at == 0 || !text[..at].ends_with(|ch: char| ch.is_ascii_digit());
        if starts && let Some((length, hhmm)) = twelve_hour_time(rest) {
            out.push_str(&format_clock_text(&hhmm, clock, dates));
            at += length;
            continue;
        }
        let ch = rest.chars().next().expect("a character remains");
        out.push(ch);
        at += ch.len_utf8();
    }
    out
}

pub fn format_locale_date_time(at_ms: i64, tz: &TimeZone, text: &dyn DateText) -> String {
    local(at_ms, tz)
        .map(|at| text.date_time(at))
        .unwrap_or_default()
}

pub fn format_day_label(at_ms: i64, now_ms: i64, tz: &TimeZone, text: &dyn DateText) -> String {
    let (Some(day), Some(days)) = (local_day(at_ms, tz), calendar_days(now_ms, at_ms, tz)) else {
        return String::new();
    };
    if let Some(near) = near_day(days) {
        near.to_owned()
    } else if days.abs() <= WEEKDAY_SPAN {
        text.weekday(day, true)
    } else {
        format_date(at_ms, now_ms, tz, text)
    }
}

pub fn format_elapsed(elapsed_ms: Option<i64>) -> Option<String> {
    let total = ((elapsed_ms? as f64 / SECOND_MS).round() as i64).max(1);
    if total < 60 {
        return Some(format!("{total}s"));
    }
    let (minutes, seconds) = (total / 60, total % 60);
    Some(if seconds > 0 {
        format!("{minutes}m {seconds}s")
    } else {
        format!("{minutes}m")
    })
}
