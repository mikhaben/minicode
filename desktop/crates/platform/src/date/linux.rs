use icu_calendar::cal::{Buddhist, Persian};
use icu_calendar::preferences::CalendarPreferences;
use icu_calendar::{AnyCalendarKind, AsCalendar, Calendar, Gregorian};
use icu_datetime::fieldsets::{E, M};
use icu_datetime::input::{Date as IcuDate, DateTime as IcuDateTime, Time as IcuTime};
use icu_datetime::pattern::{DateTimePattern, FixedCalendarDateTimeNames, WeekdayNameLength};
use icu_datetime::provider::Baked;
use icu_datetime::scaffold::CldrCalendar;
use icu_datetime::{DateTimeFormatter, DateTimeFormatterPreferences};
use icu_locale_core::extensions::unicode::key;
use icu_locale_core::{Locale, locale};
use icu_locale_fallback::{LocaleFallbackConfig, LocaleFallbacker};
use icu_provider::{DataLocale, DataProvider};
use jiff::civil::{Date, DateTime, Time};
use minicode_app_client::rules::time::{ClockFormat, DateText};
use writeable::TryWriteable;

use super::intl_web_compatible_spaces;

const LOCALE_VARIABLES: [&str; 3] = ["LC_ALL", "LC_TIME", "LANG"];
const COMPILED_DATA: &str = "ICU4X's compiled data covers every locale through its fallback";
const CLDR_PATTERNS: &str = include_str!("cldr-patterns.tsv");
const EVERY_CALENDAR_HAS_UND: &str = "cldr-patterns.tsv holds und for every calendar it lists";
const TABLE_PATTERN: &str = "cldr-patterns.tsv holds date patterns ICU4X parses";
const STANDALONE_ABBREVIATED_WEEKDAY: &str = "ccc";

struct CldrPatterns {
    date: &'static str,
    date_with_year: &'static str,
    clock_12: &'static str,
    clock_24: &'static str,
    date_time: &'static str,
    clock: ClockFormat,
}

fn table_row(calendar: &str, locale: &str) -> Option<CldrPatterns> {
    CLDR_PATTERNS.lines().find_map(|line| {
        let mut cells = line.split('\t');
        if cells.next() != Some(calendar) || cells.next() != Some(locale) {
            return None;
        }
        let mut next = || {
            cells
                .next()
                .expect("cldr-patterns.tsv rows hold every column")
        };
        Some(CldrPatterns {
            date: next(),
            date_with_year: next(),
            clock_12: next(),
            clock_24: next(),
            date_time: next(),
            clock: match next() {
                "12h" => ClockFormat::TwelveHour,
                "24h" => ClockFormat::TwentyFourHour,
                other => panic!("cldr-patterns.tsv names a clock 12h or 24h, not {other:?}"),
            },
        })
    })
}

fn cldr_patterns(calendar: &str, locale: &Locale) -> CldrPatterns {
    let fallbacker = LocaleFallbacker::new();
    let mut chain = fallbacker
        .for_config(LocaleFallbackConfig::default())
        .fallback_for(DataLocale::from(locale));
    loop {
        if let Some(row) = table_row(calendar, &chain.get().to_string()) {
            return row;
        }
        assert!(!chain.get().is_unknown(), "{EVERY_CALENDAR_HAS_UND}");
        chain.step();
    }
}

struct PatternText<C: CldrCalendar> {
    names: FixedCalendarDateTimeNames<C>,
    pattern: DateTimePattern,
}

impl<C> PatternText<C>
where
    C: CldrCalendar + Calendar,
    Baked: DataProvider<C::YearNamesV1> + DataProvider<C::MonthNamesV1>,
{
    fn new(prefs: DateTimeFormatterPreferences, pattern: &str) -> PatternText<C> {
        let pattern = DateTimePattern::try_from_pattern_str(pattern).expect(TABLE_PATTERN);
        let mut names = FixedCalendarDateTimeNames::try_new(prefs).expect(COMPILED_DATA);
        names.include_for_pattern(&pattern).expect(COMPILED_DATA);
        PatternText { names, pattern }
    }

    fn format<A: AsCalendar<Calendar = C>>(&self, at: &IcuDateTime<A>) -> String {
        self.names
            .with_pattern_unchecked(&self.pattern)
            .format(at)
            .try_write_to_string()
            .map(|text| intl_web_compatible_spaces(text.into_owned()))
            .unwrap_or_default()
    }
}

struct CalendarDates<C: CldrCalendar> {
    calendar: C,
    date: PatternText<C>,
    date_with_year: PatternText<C>,
    date_time: PatternText<C>,
}

trait DatePatterns {
    fn date(&self, day: Date, with_year: bool) -> String;
    fn date_time(&self, at: DateTime) -> String;
}

impl<C> CalendarDates<C>
where
    C: CldrCalendar + Calendar + Copy,
    Baked: DataProvider<C::YearNamesV1> + DataProvider<C::MonthNamesV1>,
{
    fn new(
        prefs: DateTimeFormatterPreferences,
        patterns: &CldrPatterns,
        calendar: C,
    ) -> CalendarDates<C> {
        CalendarDates {
            calendar,
            date: PatternText::new(prefs, patterns.date),
            date_with_year: PatternText::new(prefs, patterns.date_with_year),
            date_time: PatternText::new(prefs, patterns.date_time),
        }
    }

    fn at(&self, at: DateTime) -> Option<IcuDateTime<C>> {
        let day = at.date();
        let date = IcuDate::try_new_iso(i32::from(day.year()), day.month() as u8, day.day() as u8)
            .ok()?
            .to_calendar(self.calendar);
        let time =
            IcuTime::try_new(at.hour() as u8, at.minute() as u8, at.second() as u8, 0).ok()?;
        Some(IcuDateTime { date, time })
    }
}

impl<C> DatePatterns for CalendarDates<C>
where
    C: CldrCalendar + Calendar + Copy,
    Baked: DataProvider<C::YearNamesV1> + DataProvider<C::MonthNamesV1>,
{
    fn date(&self, day: Date, with_year: bool) -> String {
        let pattern = if with_year {
            &self.date_with_year
        } else {
            &self.date
        };
        self.at(day.to_datetime(Time::midnight()))
            .map(|at| pattern.format(&at))
            .unwrap_or_default()
    }

    fn date_time(&self, at: DateTime) -> String {
        self.at(at)
            .map(|at| self.date_time.format(&at))
            .unwrap_or_default()
    }
}

#[derive(Clone, Copy)]
enum RegionCalendar {
    Gregorian,
    Buddhist,
    Persian,
}

impl RegionCalendar {
    fn of(locale: &Locale) -> RegionCalendar {
        let mut by_region = locale.clone();
        by_region.extensions.unicode.keywords.remove(key!("ca"));
        match AnyCalendarKind::try_new(CalendarPreferences::from(&by_region)).expect(COMPILED_DATA)
        {
            AnyCalendarKind::Buddhist => RegionCalendar::Buddhist,
            AnyCalendarKind::Persian => RegionCalendar::Persian,
            _ => RegionCalendar::Gregorian,
        }
    }

    fn table(self) -> &'static str {
        match self {
            RegionCalendar::Gregorian => "gregorian",
            RegionCalendar::Buddhist => "buddhist",
            RegionCalendar::Persian => "persian",
        }
    }

    fn patterns(self, locale: &Locale) -> CldrPatterns {
        cldr_patterns(self.table(), locale)
    }

    fn dates(
        self,
        prefs: DateTimeFormatterPreferences,
        patterns: &CldrPatterns,
    ) -> Box<dyn DatePatterns> {
        match self {
            RegionCalendar::Gregorian => Box::new(CalendarDates::new(prefs, patterns, Gregorian)),
            RegionCalendar::Buddhist => Box::new(CalendarDates::new(prefs, patterns, Buddhist)),
            RegionCalendar::Persian => Box::new(CalendarDates::new(prefs, patterns, Persian)),
        }
    }
}

pub struct SystemDateText {
    dates: Box<dyn DatePatterns>,
    weekday: FixedCalendarDateTimeNames<Gregorian, E>,
    weekday_pattern: DateTimePattern,
    weekday_long: DateTimeFormatter<E>,
    month: DateTimeFormatter<M>,
    clock_12: PatternText<Gregorian>,
    clock_24: PatternText<Gregorian>,
}

fn posix_locale(value: &str) -> Option<Locale> {
    let name = value.split(['.', '@']).next()?;
    if name.is_empty() || name == "C" || name == "POSIX" {
        return None;
    }
    Locale::try_from_str(&name.replace('_', "-")).ok()
}

fn environment_locale(read: impl Fn(&str) -> Option<String>) -> Locale {
    LOCALE_VARIABLES
        .iter()
        .find_map(|name| read(name).filter(|value| !value.is_empty()))
        .and_then(|value| posix_locale(&value))
        .unwrap_or(locale!("en-US"))
}

fn chosen_locale(locale: Option<&str>) -> Locale {
    locale
        .and_then(|locale| Locale::try_from_str(locale).ok())
        .unwrap_or_else(|| environment_locale(|name| std::env::var(name).ok()))
}

fn standalone_abbreviated_weekdays(
    prefs: DateTimeFormatterPreferences,
) -> FixedCalendarDateTimeNames<Gregorian, E> {
    let mut names = FixedCalendarDateTimeNames::try_new(prefs).expect(COMPILED_DATA);
    names
        .include_weekday_names(WeekdayNameLength::StandaloneAbbreviated)
        .expect(COMPILED_DATA);
    names
}

impl SystemDateText {
    pub fn new(locale: Option<&str>) -> SystemDateText {
        let locale = chosen_locale(locale);
        let prefs = DateTimeFormatterPreferences::from(&locale);
        let calendar = RegionCalendar::of(&locale);
        let patterns = calendar.patterns(&locale);
        SystemDateText {
            dates: calendar.dates(prefs, &patterns),
            weekday: standalone_abbreviated_weekdays(prefs),
            weekday_pattern: DateTimePattern::try_from_pattern_str(STANDALONE_ABBREVIATED_WEEKDAY)
                .expect("ccc is a weekday pattern"),
            weekday_long: DateTimeFormatter::try_new(prefs, E::long()).expect(COMPILED_DATA),
            month: DateTimeFormatter::try_new(prefs, M::long()).expect(COMPILED_DATA),
            clock_12: PatternText::new(prefs, patterns.clock_12),
            clock_24: PatternText::new(prefs, patterns.clock_24),
        }
    }
}

fn on_date(day: Date, format: impl FnOnce(&IcuDate<icu_calendar::Iso>) -> String) -> String {
    IcuDate::try_new_iso(i32::from(day.year()), day.month() as u8, day.day() as u8)
        .map(|date| intl_web_compatible_spaces(format(&date)))
        .unwrap_or_default()
}

impl SystemDateText {
    pub fn month(&self, month: Date) -> String {
        on_date(month, |date| self.month.format(date).to_string())
    }
}

impl DateText for SystemDateText {
    fn date(&self, day: Date, with_year: bool) -> String {
        self.dates.date(day, with_year)
    }

    fn weekday(&self, day: Date, long: bool) -> String {
        if long {
            return on_date(day, |date| self.weekday_long.format(date).to_string());
        }
        IcuDate::try_new_gregorian(i32::from(day.year()), day.month() as u8, day.day() as u8)
            .ok()
            .and_then(|date| {
                self.weekday
                    .with_pattern_unchecked(&self.weekday_pattern)
                    .format(&date)
                    .try_write_to_string()
                    .ok()
                    .map(|text| intl_web_compatible_spaces(text.into_owned()))
            })
            .unwrap_or_default()
    }

    fn clock(&self, time: Time, clock: ClockFormat) -> String {
        let formatter = match clock {
            ClockFormat::TwelveHour => &self.clock_12,
            ClockFormat::TwentyFourHour => &self.clock_24,
        };
        IcuDate::try_new_gregorian(2000, 1, 1)
            .ok()
            .zip(IcuTime::try_new(time.hour() as u8, time.minute() as u8, 0, 0).ok())
            .map(|(date, time)| formatter.format(&IcuDateTime { date, time }))
            .unwrap_or_default()
    }

    fn date_time(&self, at: DateTime) -> String {
        self.dates.date_time(at)
    }
}

fn locale_clock(locale: &Locale) -> ClockFormat {
    RegionCalendar::of(locale).patterns(locale).clock
}

pub fn system_clock() -> ClockFormat {
    locale_clock(&chosen_locale(None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_locale_comes_from_lc_all_then_lc_time_then_lang() {
        let read = |set: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                set.iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| (*value).to_owned())
            }
        };
        let cases: [(&[(&str, &str)], &str); 6] = [
            (
                &[
                    ("LC_ALL", "de_DE.UTF-8"),
                    ("LC_TIME", "fr_FR"),
                    ("LANG", "uk_UA"),
                ],
                "de-DE",
            ),
            (
                &[
                    ("LC_ALL", ""),
                    ("LC_TIME", "fr_FR.UTF-8"),
                    ("LANG", "uk_UA"),
                ],
                "fr-FR",
            ),
            (&[("LANG", "uk_UA.UTF-8")], "uk-UA"),
            (&[("LANG", "sr_RS@latin")], "sr-RS"),
            (&[("LANG", "C.UTF-8")], "en-US"),
            (&[], "en-US"),
        ];
        for (set, expected) in cases {
            assert_eq!(
                environment_locale(read(set)).to_string(),
                expected,
                "{set:?}"
            );
        }
    }

    #[test]
    fn the_locales_own_clock_is_intls_hour_cycle_in_every_corpus_locale() {
        let differences: Vec<String> = include_str!("../../tests/fixtures/intl-dates.tsv")
            .lines()
            .filter(|line| !line.starts_with('#') && !line.starts_with("locale\t"))
            .filter_map(|line| {
                let cells: Vec<&str> = line.split('\t').collect();
                let (locale, intl) = (cells[0], cells[cells.len() - 1]);
                let ours = locale_clock(&Locale::try_from_str(locale).expect("a corpus locale"));
                (ours.as_str() != intl).then(|| format!("{locale}: {}, Intl {intl}", ours.as_str()))
            })
            .collect();
        assert!(differences.is_empty(), "{}", differences.join("\n"));
    }

    #[test]
    fn every_table_pattern_formats_with_icu4x_names() {
        let at = IcuDateTime {
            date: IcuDate::try_new_gregorian(2026, 11, 6).expect("a date"),
            time: IcuTime::try_new(21, 5, 9, 0).expect("a time"),
        };
        let mut failures = Vec::new();
        for line in CLDR_PATTERNS
            .lines()
            .filter(|line| !line.starts_with('#'))
            .skip(1)
        {
            let cells: Vec<&str> = line.split('\t').collect();
            let locale = Locale::try_from_str(cells[1]).expect("a table locale");
            let prefs = DateTimeFormatterPreferences::from(&locale);
            for pattern in &cells[2..7] {
                let formats = DateTimePattern::try_from_pattern_str(pattern)
                    .ok()
                    .and_then(|pattern| {
                        let mut names =
                            FixedCalendarDateTimeNames::<Gregorian>::try_new(prefs).ok()?;
                        let text = names
                            .include_for_pattern(&pattern)
                            .ok()?
                            .format(&at)
                            .try_write_to_string()
                            .ok()?
                            .into_owned();
                        Some(!text.is_empty())
                    })
                    .unwrap_or(false);
                if !formats {
                    failures.push(format!("{} {}: {pattern:?}", cells[0], cells[1]));
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn a_language_cldr_lacks_takes_the_root_patterns_of_every_calendar() {
        for calendar in [
            RegionCalendar::Gregorian,
            RegionCalendar::Buddhist,
            RegionCalendar::Persian,
        ] {
            let patterns = calendar.patterns(&locale!("xx-XX"));
            assert!(!patterns.date_with_year.is_empty(), "{}", calendar.table());
        }
    }
}
