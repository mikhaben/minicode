use jiff::civil::Date;

pub(crate) const SEARCH_DAYS: u32 = 41 * 366;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub(crate) struct CronSpec {
    minutes: u64,
    hours: u32,
    days: u32,
    months: u16,
    weekdays: u8,
    any_day: bool,
    any_weekday: bool,
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];
const WEEKDAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

impl CronSpec {
    pub(crate) fn parse(text: &str) -> Result<CronSpec, String> {
        let fields: Vec<&str> = text.split_whitespace().collect();
        let [minute, hour, day, month, weekday] = fields.as_slice() else {
            return Err(format!(
                "cron must have five fields (minute hour day month weekday), not {}",
                fields.len()
            ));
        };
        let spec = CronSpec {
            minutes: field("minute", minute, 0, 59, &[])?,
            hours: field("hour", hour, 0, 23, &[])? as u32,
            days: field("day", day, 1, 31, &[])? as u32,
            months: field("month", month, 1, 12, &MONTHS)? as u16,
            weekdays: weekdays(weekday)?,
            any_day: day.starts_with('*'),
            any_weekday: weekday.starts_with('*'),
        };
        if !spec.has_a_day() {
            return Err(format!("cron {text:?} matches no calendar date"));
        }
        Ok(spec)
    }

    pub(crate) fn runs_on(&self, date: Date) -> bool {
        let day = self.days & (1 << date.day()) != 0;
        let weekday = self.weekdays & (1 << date.weekday().to_sunday_zero_offset()) != 0;
        let matched = if self.any_day || self.any_weekday {
            day && weekday
        } else {
            day || weekday
        };
        matched && self.months & (1 << date.month()) != 0
    }

    pub(crate) fn times(&self) -> impl DoubleEndedIterator<Item = (i8, i8)> + '_ {
        (0..24_i8)
            .filter(|hour| self.hours & (1 << hour) != 0)
            .flat_map(|hour| {
                (0..60_i8)
                    .filter(|minute| self.minutes & (1 << minute) != 0)
                    .map(move |minute| (hour, minute))
            })
    }

    fn has_a_day(&self) -> bool {
        let mut date = Date::constant(2024, 1, 1);
        for _ in 0..SEARCH_DAYS {
            if self.runs_on(date) {
                return true;
            }
            let Ok(next) = date.tomorrow() else {
                return false;
            };
            date = next;
        }
        false
    }
}

fn weekdays(text: &str) -> Result<u8, String> {
    let mask = field("weekday", text, 0, 7, &WEEKDAYS)?;
    Ok((mask & 0x7f | mask >> 7) as u8)
}

fn field(name: &str, text: &str, min: u32, max: u32, names: &[&str]) -> Result<u64, String> {
    let wrong = |what: &str| {
        Err(format!(
            "cron {name} field {text:?}: {what}, allowed {min} to {max}"
        ))
    };
    let mut mask = 0_u64;
    for part in text.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((range, step)) => match step.parse::<u32>() {
                Ok(step) if step > 0 => (range, Some(step)),
                _ => return wrong("a step must be a whole number above 0"),
            },
            None => (part, None),
        };
        let (first, last) = if range == "*" {
            (min, max)
        } else if let Some((first, last)) = range.split_once('-') {
            match (value(first, min, max, names), value(last, min, max, names)) {
                (Some(first), Some(last)) if first <= last => (first, last),
                _ => return wrong("a range must run from a smaller value to a larger one"),
            }
        } else {
            let Some(first) = value(range, min, max, names) else {
                return wrong("unknown value");
            };
            (first, if step.is_some() { max } else { first })
        };
        let mut at = Some(first);
        while let Some(value) = at.filter(|value| *value <= last) {
            mask |= 1 << value;
            at = value.checked_add(step.unwrap_or(1));
        }
    }
    Ok(mask)
}

fn value(text: &str, min: u32, max: u32, names: &[&str]) -> Option<u32> {
    let lower = text.to_ascii_lowercase();
    let named = names.iter().position(|name| *name == lower);
    named
        .map(|index| min + index as u32)
        .or_else(|| text.parse().ok())
        .filter(|value| (min..=max).contains(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(year: i16, month: i8, day: i8) -> Date {
        Date::new(year, month, day).unwrap()
    }

    #[test]
    fn fields_read_as_the_values_they_name() {
        let times = |text: &str| -> Vec<(i8, i8)> {
            CronSpec::parse(text).unwrap().times().take(5).collect()
        };
        assert_eq!(times("0 9 * * *"), [(9, 0)]);
        assert_eq!(times("*/20 1 * * *"), [(1, 0), (1, 20), (1, 40)]);
        assert_eq!(times("5/25 1 * * *"), [(1, 5), (1, 30), (1, 55)]);
        assert_eq!(
            times("10-12,30 2,4 * * *")[..4],
            [(2, 10), (2, 11), (2, 12), (2, 30)]
        );
        assert_eq!(
            CronSpec::parse("0 0 * JAN,mar *").unwrap(),
            CronSpec::parse("0 0 * 1,3 *").unwrap()
        );
        assert_eq!(
            CronSpec::parse("0 0 * * mon-fri").unwrap(),
            CronSpec::parse("0 0 * * 1-5").unwrap()
        );
    }

    #[test]
    fn days_follow_vixie_rules() {
        let sunday = date(2026, 11, 1);
        let spec = |text: &str| CronSpec::parse(text).unwrap();
        assert!(spec("0 0 * * 7").runs_on(sunday));
        assert!(spec("0 0 * * 0").runs_on(sunday));
        assert!(!spec("0 0 * * 6").runs_on(sunday));
        let either = spec("0 0 13 * fri");
        assert!(either.runs_on(date(2026, 11, 6)));
        assert!(either.runs_on(date(2026, 10, 13)));
        assert!(!either.runs_on(date(2026, 11, 2)));
        let both = spec("0 0 */2 * mon");
        assert!(both.runs_on(date(2026, 11, 9)));
        assert!(!both.runs_on(date(2026, 11, 2)));
        assert!(!spec("0 0 1 3 *").runs_on(date(2026, 4, 1)));
    }

    #[test]
    fn a_bad_expression_says_what_is_wrong() {
        for (text, says) in [
            ("* * * *", "five fields"),
            ("* * * * * *", "five fields"),
            ("60 * * * *", "minute field"),
            ("* 24 * * *", "hour field"),
            ("* * 0 * *", "day field"),
            ("* * * 13 *", "month field"),
            ("* * * * 8", "weekday field"),
            ("*/0 * * * *", "step"),
            ("5-1 * * * *", "range"),
            ("@daily * * * *", "minute field"),
            ("0 0 30 2 *", "no calendar date"),
            ("0 0 31 4,6,9,11 *", "no calendar date"),
        ] {
            let error = CronSpec::parse(text).unwrap_err();
            assert!(error.contains(says), "{text}: {error}");
        }
        assert!(CronSpec::parse("0 0 29 2 *").is_ok());
    }

    #[test]
    fn a_step_past_the_end_of_its_field_names_only_its_first_value() {
        let times =
            |text: &str| -> Vec<(i8, i8)> { CronSpec::parse(text).unwrap().times().collect() };
        assert_eq!(times("5/4294967291 1 * * *"), [(1, 5)]);
        assert_eq!(times("*/4294967295 1 * * *"), [(1, 0)]);
        assert_eq!(times("5/100 1 * * *"), [(1, 5)]);
        assert_eq!(times("0 23/4294967295 * * *"), [(23, 0)]);
        assert_eq!(times("50/5 1 * * *"), [(1, 50), (1, 55)]);
    }
}
