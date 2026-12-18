#![cfg(target_os = "linux")]

use jiff::civil::{Date, Time};
use minicode_app_client::rules::time::{ClockFormat, DateText};
use minicode_platform::date::SystemDateText;

const INTL: &str = include_str!("fixtures/intl-dates.tsv");
const FRIDAY: Date = Date::constant(2026, 11, 6);
const LAST_MARCH: Date = Date::constant(2025, 3, 7);
const MORNING: Time = Time::constant(9, 5, 0, 0);
const EVENING: Time = Time::constant(21, 40, 0, 0);
const SEEN: Time = Time::constant(21, 5, 9, 0);

fn intl_rows() -> Vec<Vec<&'static str>> {
    INTL.lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| line.split('\t').collect())
        .collect()
}

fn differences_from_intl(column: &str, text: impl Fn(&SystemDateText) -> String) -> Vec<String> {
    let rows = intl_rows();
    let index = rows[0]
        .iter()
        .position(|name| *name == column)
        .unwrap_or_else(|| panic!("intl-dates.tsv has no {column} column"));
    let mut differences = Vec::new();
    for row in &rows[1..] {
        let locale = row[0];
        let ours = text(&SystemDateText::new(Some(locale)));
        if ours != row[index] {
            differences.push(format!("{locale}: {ours:?}, Intl {:?}", row[index]));
        }
    }
    assert_eq!(rows.len(), 31, "the corpus covers 30 locales");
    differences
}

fn assert_intl(column: &str, text: impl Fn(&SystemDateText) -> String) {
    let differences = differences_from_intl(column, text);
    assert!(
        differences.is_empty(),
        "{column} differs from Intl in {} locales:\n{}",
        differences.len(),
        differences.join("\n")
    );
}

mod platform {
    mod date_linux {
        use super::super::*;

        #[test]
        fn a_date_is_intl_day_numeric_month_short_in_every_corpus_locale() {
            assert_intl("date", |text| text.date(FRIDAY, false));
            assert_intl("date_march", |text| text.date(LAST_MARCH, false));
        }

        #[test]
        fn a_date_with_year_is_intl_day_numeric_month_short_year_numeric_in_every_corpus_locale() {
            assert_intl("date_with_year", |text| text.date(LAST_MARCH, true));
        }

        #[test]
        fn a_twelve_hour_clock_is_intl_hour_numeric_minute_2_digit_h12_in_every_corpus_locale() {
            assert_intl("clock_12_morning", |text| {
                text.clock(MORNING, ClockFormat::TwelveHour)
            });
            assert_intl("clock_12_evening", |text| {
                text.clock(EVENING, ClockFormat::TwelveHour)
            });
        }

        #[test]
        fn a_twenty_four_hour_clock_is_intl_hour_2_digit_minute_2_digit_h23_in_every_corpus_locale()
        {
            assert_intl("clock_24_morning", |text| {
                text.clock(MORNING, ClockFormat::TwentyFourHour)
            });
            assert_intl("clock_24_evening", |text| {
                text.clock(EVENING, ClockFormat::TwentyFourHour)
            });
        }

        #[test]
        fn a_date_time_is_to_locale_string_in_every_corpus_locale() {
            assert_intl("date_time", |text| text.date_time(FRIDAY.to_datetime(SEEN)));
        }

        #[test]
        fn weekdays_are_intl_weekday_short_and_long_in_every_corpus_locale() {
            assert_intl("weekday", |text| text.weekday(FRIDAY, false));
            assert_intl("weekday_long", |text| text.weekday(FRIDAY, true));
        }

        #[test]
        fn a_month_is_intl_month_long_in_every_corpus_locale() {
            assert_intl("month", |text| text.month(FRIDAY));
        }

        #[test]
        fn a_locale_cldr_lacks_falls_back_to_its_language() {
            assert_eq!(
                SystemDateText::new(Some("de-US")).date(LAST_MARCH, true),
                "7. März 2025"
            );
        }
    }
}
