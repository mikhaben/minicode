#![cfg(target_os = "macos")]

use jiff::civil::{Date, Time};
use minicode_app_client::rules::time::{ClockFormat, DateText};
use minicode_platform::date::{SystemDateText, intl_web_compatible_spaces};

mod platform {
    mod date {
        use super::super::*;

        #[test]
        fn dates_follow_the_locales_order() {
            let day = Date::constant(2026, 10, 7);
            let us = SystemDateText::new(Some("en-US"));
            let gb = SystemDateText::new(Some("en-GB"));
            assert_eq!(us.date(day, false), "Oct 7");
            assert_eq!(us.date(day, true), "Oct 7, 2026");
            assert_eq!(gb.date(day, false), "7 Oct");
            assert_eq!(gb.date(day, true), "7 Oct 2026");
            assert_eq!(gb.weekday(day, true), "Wednesday");
            assert_eq!(us.month(day), "October");
        }

        #[test]
        fn a_date_time_is_to_locale_string_numeric_date_and_seconds_on_the_locales_clock() {
            let at = Date::constant(2026, 11, 6).to_datetime(Time::constant(21, 5, 9, 0));
            assert_eq!(
                SystemDateText::new(Some("en-US")).date_time(at),
                "11/6/2026, 9:05:09 PM"
            );
            assert_eq!(
                SystemDateText::new(Some("de-DE")).date_time(at),
                "6.11.2026, 21:05:09"
            );
        }

        #[test]
        fn the_chosen_clock_wins_over_the_locales() {
            let time = Time::constant(21, 40, 0, 0);
            let us = SystemDateText::new(Some("en-US"));
            let gb = SystemDateText::new(Some("en-GB"));
            assert_eq!(us.clock(time, ClockFormat::TwentyFourHour), "21:40");
            assert_eq!(
                gb.clock(time, ClockFormat::TwelveHour).to_lowercase(),
                "9:40 pm"
            );
        }

        #[test]
        fn clock_text_uses_a_plain_space_like_browsers_intl() {
            let us = SystemDateText::new(Some("en-US"));
            assert_eq!(
                us.clock(Time::constant(9, 5, 0, 0), ClockFormat::TwelveHour),
                "9:05 AM"
            );
            assert_eq!(
                intl_web_compatible_spaces("9:05\u{202F}AM".into()),
                "9:05 AM"
            );
        }
    }
}
