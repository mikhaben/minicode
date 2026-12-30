use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use jiff::tz::TimeZone;
use minicode_app_client::rules::time::{ClockFormat, DateText};
use minicode_platform::date::system_clock;

pub use minicode_ui::dates::system_dates;

pub struct Clock {
    pub tz: TimeZone,
    pub text: Rc<dyn DateText>,
    pub format: ClockFormat,
}

impl Clock {
    pub fn system() -> Clock {
        Clock::preferred("system")
    }

    pub fn preferred(clock: &str) -> Clock {
        Clock {
            tz: TimeZone::system(),
            text: system_dates(),
            format: clock_format(clock),
        }
    }
}

pub fn clock_format(clock: &str) -> ClockFormat {
    match clock {
        "12h" => ClockFormat::TwelveHour,
        "24h" => ClockFormat::TwentyFourHour,
        _ => system_clock(),
    }
}

pub fn unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}
