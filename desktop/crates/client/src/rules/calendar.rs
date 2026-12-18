use jiff::Timestamp;
use jiff::civil::{Date, DateTime, Weekday};
use jiff::tz::TimeZone;

pub const WEEKDAYS: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];

pub fn to_local(at_ms: i64, tz: &TimeZone) -> Option<String> {
    let at = tz.to_datetime(Timestamp::from_millisecond(at_ms).ok()?);
    Some(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}",
        at.year(),
        at.month(),
        at.day(),
        at.hour(),
        at.minute()
    ))
}

pub fn parse_local(value: &str, tz: &TimeZone) -> Option<i64> {
    let bytes = value.as_bytes();
    let shaped = bytes.len() == 16
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            4 | 7 => *byte == b'-',
            10 => *byte == b'T',
            13 => *byte == b':',
            _ => byte.is_ascii_digit(),
        });
    if !shaped {
        return None;
    }
    let number = |range: std::ops::Range<usize>| value[range].parse::<i16>().ok();
    let civil = DateTime::new(
        number(0..4)?,
        i8::try_from(number(5..7)?).ok()?,
        i8::try_from(number(8..10)?).ok()?,
        i8::try_from(number(11..13)?).ok()?,
        i8::try_from(number(14..16)?).ok()?,
        0,
        0,
    )
    .ok()?;
    let at = tz.to_timestamp(civil).ok()?.as_millisecond();
    (to_local(at, tz).as_deref() == Some(value)).then_some(at)
}

pub fn date_key(date: Date) -> String {
    format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day())
}

pub fn parse_date_key(key: &str) -> Option<Date> {
    let (year, rest) = key.split_once('-')?;
    let (month, day) = rest.split_once('-')?;
    Date::new(year.parse().ok()?, month.parse().ok()?, day.parse().ok()?).ok()
}

pub fn shift_month(date: Date, amount: i32) -> Date {
    let months = i32::from(date.year()) * 12 + i32::from(date.month()) - 1 + amount;
    let (year, month) = (months.div_euclid(12), months.rem_euclid(12) + 1);
    let first = Date::new(year as i16, month as i8, 1).unwrap_or(date);
    let day = date.day().min(first.days_in_month());
    Date::new(first.year(), first.month(), day).unwrap_or(first)
}

pub fn monday_offset(weekday: Weekday) -> i8 {
    weekday.to_monday_zero_offset()
}

pub fn month_cells(month: Date) -> Vec<Option<Date>> {
    let first = month.first_of_month();
    let offset = usize::try_from(monday_offset(first.weekday())).unwrap_or(0);
    let count = usize::try_from(first.days_in_month()).unwrap_or(0);
    let length = (offset + count).div_ceil(7) * 7;
    (0..length)
        .map(|cell| {
            let day = cell.checked_sub(offset)? + 1;
            (day <= count)
                .then(|| Date::new(first.year(), first.month(), day as i8).ok())
                .flatten()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_local_value_round_trips_and_a_missing_hour_is_refused() {
        let tz = TimeZone::get("Europe/Prague").expect("a bundled zone");
        let at = parse_local("2026-11-05T14:30", &tz).expect("a valid time");
        assert_eq!(to_local(at, &tz).as_deref(), Some("2026-11-05T14:30"));
        assert_eq!(
            parse_local("2026-03-29T02:30", &tz),
            None,
            "the spring-forward gap"
        );
        assert_eq!(parse_local("2026-02-30T10:00", &tz), None);
        assert_eq!(parse_local("2026-11-05 14:30", &tz), None);
    }

    #[test]
    fn a_month_starts_on_monday_and_shifting_keeps_the_day_when_it_can() {
        let november = Date::new(2026, 11, 1).expect("a date");
        let cells = month_cells(november);
        assert_eq!(cells.len(), 42, "November 2026 starts on a Sunday");
        assert_eq!(cells[6], Some(november));
        let january = Date::new(2026, 1, 31).expect("a date");
        assert_eq!(
            shift_month(january, 1),
            Date::new(2026, 2, 28).expect("a date")
        );
        assert_eq!(
            shift_month(january, -1),
            Date::new(2025, 12, 31).expect("a date")
        );
    }
}
