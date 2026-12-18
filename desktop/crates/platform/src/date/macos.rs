use std::cell::OnceCell;

use jiff::civil::{Date, DateTime, Time};
use jiff::tz::TimeZone;
use minicode_app_client::rules::time::{ClockFormat, DateText};
use objc2::rc::Retained;
use objc2_foundation::{NSDate, NSDateFormatter, NSLocale, NSString, NSTimeZone};

use super::intl_web_compatible_spaces;

pub struct SystemDateText {
    locale: Retained<NSLocale>,
    utc: Retained<NSTimeZone>,
    date: Pattern,
    date_with_year: Pattern,
    weekday: Pattern,
    weekday_long: Pattern,
    month: Pattern,
    clock_12: Pattern,
    clock_24: Pattern,
    date_time: Pattern,
}

struct Pattern {
    template: &'static str,
    built: OnceCell<Retained<NSDateFormatter>>,
}

impl Pattern {
    fn new(template: &'static str) -> Pattern {
        Pattern {
            template,
            built: OnceCell::new(),
        }
    }
}

impl SystemDateText {
    pub fn new(locale: Option<&str>) -> SystemDateText {
        let identifier = match locale {
            Some(locale) => NSString::from_str(locale),
            None => NSLocale::currentLocale().localeIdentifier(),
        };
        SystemDateText {
            locale: NSLocale::localeWithLocaleIdentifier(&identifier),
            utc: NSTimeZone::timeZoneForSecondsFromGMT(0),
            date: Pattern::new("MMMd"),
            date_with_year: Pattern::new("yMMMd"),
            weekday: Pattern::new("EEE"),
            weekday_long: Pattern::new("EEEE"),
            month: Pattern::new("MMMM"),
            clock_12: Pattern::new("hmma"),
            clock_24: Pattern::new("HHmm"),
            date_time: Pattern::new("yMdjms"),
        }
    }

    fn format(&self, pattern: &Pattern, wall: DateTime) -> String {
        let Ok(at) = wall.to_zoned(TimeZone::UTC) else {
            return String::new();
        };
        let formatter = pattern.built.get_or_init(|| {
            let formatter = NSDateFormatter::new();
            formatter.setLocale(Some(&self.locale));
            formatter.setTimeZone(Some(&self.utc));
            formatter.setLocalizedDateFormatFromTemplate(&NSString::from_str(pattern.template));
            formatter
        });
        let date = NSDate::dateWithTimeIntervalSince1970(at.timestamp().as_second() as f64);
        intl_web_compatible_spaces(formatter.stringFromDate(&date).to_string())
    }

    pub fn month(&self, month: Date) -> String {
        self.format(&self.month, month.to_datetime(Time::midnight()))
    }
}

impl DateText for SystemDateText {
    fn date(&self, day: Date, with_year: bool) -> String {
        let pattern = if with_year {
            &self.date_with_year
        } else {
            &self.date
        };
        self.format(pattern, day.to_datetime(Time::midnight()))
    }

    fn weekday(&self, day: Date, long: bool) -> String {
        let pattern = if long {
            &self.weekday_long
        } else {
            &self.weekday
        };
        self.format(pattern, day.to_datetime(Time::midnight()))
    }

    fn clock(&self, time: Time, clock: ClockFormat) -> String {
        let pattern = match clock {
            ClockFormat::TwelveHour => &self.clock_12,
            ClockFormat::TwentyFourHour => &self.clock_24,
        };
        self.format(pattern, Date::constant(2000, 1, 1).to_datetime(time))
    }

    fn date_time(&self, at: DateTime) -> String {
        self.format(&self.date_time, at)
    }
}

pub fn system_clock() -> ClockFormat {
    let template = NSDateFormatter::dateFormatFromTemplate_options_locale(
        &NSString::from_str("j"),
        0,
        Some(&NSLocale::currentLocale()),
    );
    let twelve = template.is_some_and(|format| format.to_string().contains('a'));
    if twelve {
        ClockFormat::TwelveHour
    } else {
        ClockFormat::TwentyFourHour
    }
}
