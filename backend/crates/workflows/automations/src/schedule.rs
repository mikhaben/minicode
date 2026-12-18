use jiff::civil::{Date, DateTime, Time};
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp, Zoned};

use crate::cron::{CronSpec, SEARCH_DAYS};
use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::automations::{
    AutomationScheduleKind, AutomationTrigger, AutomationTriggerKind,
};

pub(crate) const SCHEDULER_TICK_MS: i64 = 30_000;

pub(crate) const MISSED_RUN_SLACK_MS: i64 = 2 * SCHEDULER_TICK_MS;

pub(crate) const MISSED_RUN_COUNT_MAX: u64 = 100;

const HOUR_MS: i64 = 60 * 60_000;
const DAY_MS: i64 = 24 * HOUR_MS;

const MAX_TRIGGER_EVENT: u64 = 200;
const MAX_TRIGGER_REPOS: u64 = 50;
const MAX_TRIGGER_REPO: u64 = 400;
const MAX_TRIGGER_BRANCH: u64 = 400;
const MAX_TRIGGER_ACTOR: u64 = 200;
const MAX_TRIGGER_LABELS: u64 = 20;
const MAX_TRIGGER_LABEL: u64 = 200;
const MAX_TRIGGER_CRON: u64 = 400;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DueOccurrences {
    pub latest: i64,
    pub previous: Option<i64>,
    pub earlier: u64,
    pub capped: bool,
    pub next: i64,
}

#[derive(Debug, Clone, Copy)]
struct Schedule {
    kind: Kind,
    minute: i8,
    at: Time,
    weekday: i8,
    cron: CronSpec,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Hourly,
    Daily,
    Weekdays,
    Weekly,
    Cron,
}

impl Kind {
    fn lookback_ms(self) -> i64 {
        match self {
            Kind::Hourly => 3 * HOUR_MS,
            Kind::Daily => 2 * DAY_MS,
            Kind::Weekdays => 4 * DAY_MS,
            Kind::Weekly => 8 * DAY_MS,
            Kind::Cron => 0,
        }
    }
}

pub(crate) fn validate_trigger(trigger: &AutomationTrigger) -> Result<(), BackendError> {
    if trigger.kind == AutomationTriggerKind::Unknown {
        return Err(BackendError::new(
            ErrorCode::Unsupported,
            "this trigger kind isn't supported here",
        )
        .with_reason("unknown_trigger_kind"));
    }
    let bytes = |text: &str| text.len() as u64;
    check_limit(
        "max_trigger_cron",
        MAX_TRIGGER_CRON,
        trigger.cron.as_deref().map_or(0, bytes),
    )?;
    schedule(trigger)?;
    check_limit(
        "max_trigger_event",
        MAX_TRIGGER_EVENT,
        bytes(&trigger.event),
    )?;
    check_limit(
        "max_trigger_repos",
        MAX_TRIGGER_REPOS,
        trigger.repos.len() as u64,
    )?;
    for repo in &trigger.repos {
        check_limit("max_trigger_repo", MAX_TRIGGER_REPO, bytes(repo))?;
    }
    check_limit("max_trigger_repo", MAX_TRIGGER_REPO, bytes(&trigger.repo))?;
    check_limit(
        "max_trigger_labels",
        MAX_TRIGGER_LABELS,
        trigger.labels.len() as u64,
    )?;
    for label in &trigger.labels {
        check_limit("max_trigger_label", MAX_TRIGGER_LABEL, bytes(label))?;
    }
    check_limit(
        "max_trigger_branch",
        MAX_TRIGGER_BRANCH,
        bytes(&trigger.branch),
    )?;
    check_limit(
        "max_trigger_actor",
        MAX_TRIGGER_ACTOR,
        bytes(&trigger.actor),
    )
}

pub(crate) fn next_triggers_run_at(
    triggers: &[AutomationTrigger],
    zone: &TimeZone,
    after: i64,
) -> Result<Option<i64>, BackendError> {
    let times = time_schedules(triggers)?;
    if times.is_empty() {
        return Ok(None);
    }
    next_of(&times, zone, after).map(Some)
}

pub(crate) fn same_time_triggers(
    left: &[AutomationTrigger],
    right: &[AutomationTrigger],
) -> Result<bool, BackendError> {
    let keys = |triggers: &[AutomationTrigger]| -> Result<Vec<_>, BackendError> {
        let mut keys: Vec<_> = time_schedules(triggers)?
            .into_iter()
            .map(|schedule| match schedule.kind {
                Kind::Hourly => (
                    Kind::Hourly,
                    schedule.minute,
                    Time::MIN,
                    0,
                    CronSpec::default(),
                ),
                Kind::Daily | Kind::Weekdays => {
                    (schedule.kind, 0, schedule.at, 0, CronSpec::default())
                }
                Kind::Weekly => (
                    Kind::Weekly,
                    0,
                    schedule.at,
                    schedule.weekday,
                    CronSpec::default(),
                ),
                Kind::Cron => (Kind::Cron, 0, Time::MIN, 0, schedule.cron),
            })
            .collect();
        keys.sort_unstable();
        keys.dedup();
        Ok(keys)
    };
    Ok(keys(left)? == keys(right)?)
}

pub(crate) fn due_occurrences(
    triggers: &[AutomationTrigger],
    zone: &TimeZone,
    first_run_at: i64,
    now: i64,
) -> Result<Option<DueOccurrences>, BackendError> {
    if first_run_at > now {
        return Ok(None);
    }
    let times = time_schedules(triggers)?;
    if times.is_empty() {
        return Ok(None);
    }
    let latest_before = |end: i64| -> Result<i64, BackendError> {
        let mut latest = first_run_at;
        for schedule in &times {
            if let Some(at) = latest_run_at(schedule, zone, first_run_at, end)? {
                latest = latest.max(at);
            }
        }
        Ok(latest)
    };
    let latest = latest_before(now)?;
    let next = next_of(&times, zone, latest)?;
    if latest == first_run_at {
        return Ok(Some(DueOccurrences {
            latest,
            previous: None,
            earlier: 0,
            capped: false,
            next,
        }));
    }
    let previous = latest_before(latest.checked_sub(1).ok_or_else(|| out_of_range(latest))?)?;
    if let [only] = times.as_slice()
        && !matches!(only.kind, Kind::Hourly | Kind::Cron)
    {
        let between = if previous > first_run_at {
            matching_days(only, zone, next_at(only, zone, first_run_at)?, previous)?
        } else {
            0
        };
        return Ok(Some(DueOccurrences {
            latest,
            previous: Some(previous),
            earlier: 1 + between,
            capped: false,
            next,
        }));
    }
    let mut earlier = 0;
    let mut at = first_run_at;
    while at < latest && earlier <= MISSED_RUN_COUNT_MAX {
        earlier += 1;
        at = next_of(&times, zone, at)?;
    }
    Ok(Some(DueOccurrences {
        latest,
        previous: Some(previous),
        earlier: earlier.min(MISSED_RUN_COUNT_MAX),
        capped: earlier > MISSED_RUN_COUNT_MAX,
        next,
    }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reanchor {
    NotAnOccurrence,
    BeyondNext,
}

impl Reanchor {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Reanchor::NotAnOccurrence => "the stored next run is not an occurrence in this zone",
            Reanchor::BeyondNext => "the stored next run lies beyond the next occurrence",
        }
    }
}

pub(crate) fn reanchored(
    triggers: &[AutomationTrigger],
    zone: &TimeZone,
    stored: i64,
    now: i64,
) -> Result<Option<(i64, Reanchor)>, BackendError> {
    let times = time_schedules(triggers)?;
    if times.is_empty() {
        return Ok(None);
    }
    let next = next_of(&times, zone, now)?;
    if stored > next {
        return Ok(Some((next, Reanchor::BeyondNext)));
    }
    let before = stored.checked_sub(1).ok_or_else(|| out_of_range(stored))?;
    if next_of(&times, zone, before)? != stored {
        return Ok(Some((next, Reanchor::NotAnOccurrence)));
    }
    Ok(None)
}

fn time_schedules(triggers: &[AutomationTrigger]) -> Result<Vec<Schedule>, BackendError> {
    triggers
        .iter()
        .filter(|trigger| trigger.kind == AutomationTriggerKind::Time)
        .map(schedule)
        .collect()
}

fn schedule(trigger: &AutomationTrigger) -> Result<Schedule, BackendError> {
    let kind = match trigger.schedule_kind {
        AutomationScheduleKind::Hourly => Kind::Hourly,
        AutomationScheduleKind::Daily => Kind::Daily,
        AutomationScheduleKind::Weekdays => Kind::Weekdays,
        AutomationScheduleKind::Weekly => Kind::Weekly,
        AutomationScheduleKind::Cron => Kind::Cron,
        AutomationScheduleKind::Unknown => {
            return Err(BackendError::new(
                ErrorCode::Unsupported,
                "this schedule kind isn't supported here",
            )
            .with_reason("unknown_schedule_kind"));
        }
    };
    let minute = in_range(trigger.minute, 0, 59).ok_or_else(|| {
        invalid(format!(
            "minute must be 0 to 59, not {}; e.g. 30",
            trigger.minute
        ))
    })?;
    let weekday = in_range(trigger.day_of_week, 0, 6).ok_or_else(|| {
        invalid(format!(
            "dayOfWeek must be 0 (Sunday) to 6 (Saturday), not {}; e.g. 1 for Monday",
            trigger.day_of_week
        ))
    })?;
    let at = time_of_day(&trigger.time).ok_or_else(|| {
        invalid(format!(
            "time must be HH:MM, not {:?}; e.g. \"09:00\"",
            trigger.time
        ))
    })?;
    let cron = match kind {
        Kind::Cron => {
            let text = trigger
                .cron
                .as_deref()
                .ok_or_else(|| invalid("a cron trigger needs its cron expression".to_owned()))?;
            CronSpec::parse(text).map_err(|error| {
                invalid(format!(
                    "cron {text:?}: {error}; e.g. \"0 9 * * 1-5\" runs at 09:00 on weekdays"
                ))
            })?
        }
        _ => CronSpec::default(),
    };
    Ok(Schedule {
        kind,
        minute,
        at,
        weekday,
        cron,
    })
}

fn in_range(value: i64, min: i8, max: i8) -> Option<i8> {
    i8::try_from(value)
        .ok()
        .filter(|value| (min..=max).contains(value))
}

fn time_of_day(text: &str) -> Option<Time> {
    let bytes = text.as_bytes();
    let [h1, h2, b':', m1, m2] = bytes else {
        return None;
    };
    let digit = |byte: &u8| byte.is_ascii_digit().then(|| (byte - b'0') as i8);
    let hour = digit(h1)? * 10 + digit(h2)?;
    let minute = digit(m1)? * 10 + digit(m2)?;
    if hour > 23 || minute > 59 {
        return None;
    }
    Time::new(hour, minute, 0, 0).ok()
}

fn next_of(schedules: &[Schedule], zone: &TimeZone, after: i64) -> Result<i64, BackendError> {
    let mut next = i64::MAX;
    for schedule in schedules {
        next = next.min(next_at(schedule, zone, after)?);
    }
    Ok(next)
}

fn next_at(schedule: &Schedule, zone: &TimeZone, after: i64) -> Result<i64, BackendError> {
    let after_at = instant(after)?;
    if schedule.kind == Kind::Cron {
        return next_cron(&schedule.cron, zone, after_at);
    }
    let local = zone.to_datetime(after_at);
    let start = resolve(zone, local.date(), time(local.hour(), local.minute(), 0)?)?;
    if schedule.kind == Kind::Hourly {
        let local = start.datetime();
        let candidate = resolve(zone, local.date(), time(local.hour(), schedule.minute, 0)?)?;
        if candidate.timestamp() > after_at {
            return Ok(candidate.timestamp().as_millisecond());
        }
        let later = candidate
            .datetime()
            .checked_add(Span::new().hours(1))
            .map_err(|error| library_range(&error))?;
        return Ok(resolve(zone, later.date(), later.time())?
            .timestamp()
            .as_millisecond());
    }
    let local = start.datetime();
    let noon = resolve(zone, local.date(), time(12, 0, 0)?)?.datetime();
    let mut offset: i64 = 0;
    loop {
        let span = Span::new()
            .try_days(offset)
            .map_err(|error| library_range(&error))?;
        let day = noon
            .date()
            .checked_add(span)
            .map_err(|error| library_range(&error))?;
        let moved = resolve(zone, day, noon.time())?.datetime();
        let candidate = resolve(zone, moved.date(), schedule.at)?;
        if candidate.timestamp() > after_at {
            let day = candidate.datetime().weekday().to_sunday_zero_offset();
            let skip = match schedule.kind {
                Kind::Weekdays => day == 0 || day == 6,
                Kind::Weekly => day != schedule.weekday,
                Kind::Hourly | Kind::Daily | Kind::Cron => false,
            };
            if !skip {
                return Ok(candidate.timestamp().as_millisecond());
            }
        }
        offset += 1;
    }
}

fn next_cron(spec: &CronSpec, zone: &TimeZone, after: Timestamp) -> Result<i64, BackendError> {
    let mut day = zone.to_datetime(after).date();
    for _ in 0..SEARCH_DAYS {
        if spec.runs_on(day) {
            for (hour, minute) in spec.times() {
                let at = resolve(zone, day, time(hour, minute, 0)?)?.timestamp();
                if at > after {
                    return Ok(at.as_millisecond());
                }
            }
        }
        day = day.tomorrow().map_err(|error| library_range(&error))?;
    }
    Err(out_of_range(after.as_millisecond()))
}

fn latest_cron(
    spec: &CronSpec,
    zone: &TimeZone,
    after: Timestamp,
    now: Timestamp,
) -> Result<Option<i64>, BackendError> {
    let first = zone.to_datetime(after).date();
    let mut day = zone.to_datetime(now).date();
    while day >= first {
        if spec.runs_on(day) {
            let mut latest = None;
            for (hour, minute) in spec.times() {
                let at = resolve(zone, day, time(hour, minute, 0)?)?.timestamp();
                if at > after && at <= now {
                    latest = latest.max(Some(at));
                }
            }
            if let Some(at) = latest {
                return Ok(Some(at.as_millisecond()));
            }
        }
        day = day.yesterday().map_err(|error| library_range(&error))?;
    }
    Ok(None)
}

fn latest_run_at(
    schedule: &Schedule,
    zone: &TimeZone,
    after: i64,
    now: i64,
) -> Result<Option<i64>, BackendError> {
    if schedule.kind == Kind::Cron {
        return latest_cron(&schedule.cron, zone, instant(after)?, instant(now)?);
    }
    let from = now
        .checked_sub(schedule.kind.lookback_ms())
        .ok_or_else(|| out_of_range(now))?
        .max(after);
    let mut latest = None;
    let mut at = next_at(schedule, zone, from)?;
    while at <= now {
        latest = Some(at);
        at = next_at(schedule, zone, at)?;
    }
    Ok(latest)
}

fn matching_days(
    schedule: &Schedule,
    zone: &TimeZone,
    from: i64,
    to: i64,
) -> Result<u64, BackendError> {
    let first = epoch_day(zone, from)?;
    let days = epoch_day(zone, to)? - first + 1;
    let count = match schedule.kind {
        Kind::Daily => days,
        Kind::Weekly => (days - 1).div_euclid(7) + 1,
        Kind::Weekdays => {
            let mut count = days.div_euclid(7) * 5;
            for offset in days - days % 7..days {
                if (first + offset + 4) % 7 % 6 != 0 {
                    count += 1;
                }
            }
            count
        }
        Kind::Hourly | Kind::Cron => {
            return Err(BackendError::new(
                ErrorCode::Internal,
                "an hourly or cron schedule is never counted by calendar days",
            ));
        }
    };
    u64::try_from(count).map_err(|_| out_of_range(to))
}

fn epoch_day(zone: &TimeZone, at: i64) -> Result<i64, BackendError> {
    let epoch = Date::new(1970, 1, 1).map_err(|error| library_range(&error))?;
    let date = zone.to_datetime(instant(at)?).date();
    let span = date.since(epoch).map_err(|error| library_range(&error))?;
    Ok(i64::from(span.get_days()))
}

fn resolve(zone: &TimeZone, date: Date, time: Time) -> Result<Zoned, BackendError> {
    zone.to_ambiguous_zoned(DateTime::from_parts(date, time))
        .compatible()
        .map_err(|error| library_range(&error))
}

fn time(hour: i8, minute: i8, second: i8) -> Result<Time, BackendError> {
    Time::new(hour, minute, second, 0).map_err(|error| library_range(&error))
}

fn instant(ms: i64) -> Result<Timestamp, BackendError> {
    Timestamp::from_millisecond(ms).map_err(|_| out_of_range(ms))
}

fn check_limit(name: &'static str, limit: u64, actual: u64) -> Result<(), BackendError> {
    if actual > limit {
        return Err(BackendError::limit(
            LimitExceeded {
                name,
                limit,
                actual,
            },
            "the automation trigger is too large:",
        ));
    }
    Ok(())
}

fn invalid(message: String) -> BackendError {
    BackendError::new(ErrorCode::BadRequest, message).with_reason("invalid_trigger")
}

fn out_of_range(ms: i64) -> BackendError {
    BackendError::new(
        ErrorCode::BadRequest,
        format!("{ms} ms is outside the times a schedule can reach"),
    )
    .with_reason("schedule_out_of_range")
}

fn library_range(error: &jiff::Error) -> BackendError {
    BackendError::new(
        ErrorCode::BadRequest,
        format!("a schedule step is outside the times a schedule can reach: {error}"),
    )
    .with_reason("schedule_out_of_range")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn time_trigger_equality_normalizes_times_and_ignores_order_duplicates_and_events() {
        let left: Vec<AutomationTrigger> = serde_json::from_value(json!([
            {"kind": "time", "scheduleKind": "daily", "time": "09:05", "id": "first"},
            {"kind": "time", "scheduleKind": "weekly", "time": "00:00", "dayOfWeek": 1},
            {"kind": "github", "event": "pull_request.opened"}
        ]))
        .unwrap();
        let mut right: Vec<AutomationTrigger> = serde_json::from_value(json!([
            {"kind": "time", "scheduleKind": "weekly", "time": "00:00", "dayOfWeek": 1},
            {"kind": "time", "scheduleKind": "daily", "time": "09:05", "id": "other", "minute": 42, "dayOfWeek": 6},
            {"kind": "time", "scheduleKind": "daily", "time": "09:05"},
            {"kind": "gitlab", "event": "merge_request.opened"}
        ])).unwrap();
        assert!(same_time_triggers(&left, &right).unwrap());
        right[0].day_of_week = 2;
        assert!(!same_time_triggers(&left, &right).unwrap());
        right[0].day_of_week = 1;
        right[1].time = "09:06".into();
        assert!(!same_time_triggers(&left, &right).unwrap());
        right[1].time = "09:05".into();
        right[1].schedule_kind = AutomationScheduleKind::Weekdays;
        assert!(!same_time_triggers(&left, &right).unwrap());
    }

    #[test]
    fn next_triggers_run_at_shifts_a_dst_gap_and_uses_the_first_fold_once() {
        let zone = TimeZone::get("America/New_York").unwrap();
        let ms = |text: &str| text.parse::<Timestamp>().unwrap().as_millisecond();
        let mut trigger: AutomationTrigger = serde_json::from_value(json!({
            "kind": "time", "scheduleKind": "daily", "time": "02:30"
        }))
        .unwrap();
        let next = |trigger: &AutomationTrigger, after: i64| {
            next_triggers_run_at(std::slice::from_ref(trigger), &zone, after)
                .unwrap()
                .unwrap()
        };
        assert_eq!(
            next(&trigger, ms("2026-03-08T05:00:00Z")),
            ms("2026-03-08T07:30:00Z")
        );
        trigger.time = "01:30".into();
        let first = next(&trigger, ms("2026-11-01T04:00:00Z"));
        assert_eq!(first, ms("2026-11-01T05:30:00Z"));
        assert_eq!(next(&trigger, first), ms("2026-11-02T06:30:00Z"));
    }

    #[test]
    fn a_zone_change_moves_the_next_run() {
        let triggers: Vec<AutomationTrigger> = serde_json::from_value(json!([
            {"kind": "time", "scheduleKind": "daily", "time": "09:00"}
        ]))
        .unwrap();
        let utc = TimeZone::UTC;
        let west = TimeZone::fixed(jiff::tz::offset(-7));
        let stored = 9 * 3_600_000;
        assert_eq!(
            reanchored(&triggers, &utc, stored, stored - 1).unwrap(),
            None
        );
        let moved = reanchored(&triggers, &west, stored, stored - 1).unwrap();
        assert_eq!(moved, Some((16 * 3_600_000, Reanchor::NotAnOccurrence)));
    }

    fn cron(expression: &str) -> Vec<AutomationTrigger> {
        serde_json::from_value(json!([
            {"kind": "time", "scheduleKind": "cron", "cron": expression}
        ]))
        .unwrap()
    }

    fn at(text: &str) -> i64 {
        text.parse::<Timestamp>().unwrap().as_millisecond()
    }

    #[test]
    fn cron_follows_local_time_across_clock_changes() {
        let zone = TimeZone::get("America/New_York").unwrap();
        let next = |triggers: &[AutomationTrigger], after: &str| {
            next_triggers_run_at(triggers, &zone, at(after))
                .unwrap()
                .unwrap()
        };
        let weekdays = cron("30 9 * * 1-5");
        assert_eq!(
            next(&weekdays, "2026-10-30T13:30:00Z"),
            at("2026-11-02T14:30:00Z")
        );
        let gap = cron("30 2 * * *");
        let shifted = next(&gap, "2026-03-08T05:00:00Z");
        assert_eq!(shifted, at("2026-03-08T07:30:00Z"));
        assert_eq!(
            next(
                &gap,
                &Timestamp::from_millisecond(shifted).unwrap().to_string()
            ),
            at("2026-03-09T06:30:00Z")
        );
        let fold = cron("30 1 * * *");
        let first = next(&fold, "2026-11-01T04:00:00Z");
        assert_eq!(first, at("2026-11-01T05:30:00Z"));
        assert_eq!(
            next(&fold, "2026-11-01T05:30:00Z"),
            at("2026-11-02T06:30:00Z")
        );
        assert_eq!(
            next(&cron("*/15 * * * *"), "2026-03-08T06:45:00Z"),
            at("2026-03-08T07:00:00Z")
        );
    }

    #[test]
    fn cron_reaches_a_rare_date() {
        let triggers = cron("0 0 29 2 *");
        let next = next_triggers_run_at(&triggers, &TimeZone::UTC, at("2026-03-01T00:00:00Z"));
        assert_eq!(next.unwrap(), Some(at("2028-02-29T00:00:00Z")));
    }

    #[test]
    fn cron_counts_missed_runs_and_caps_them() {
        let zone = TimeZone::UTC;
        let hourly = cron("0 * * * *");
        let due = due_occurrences(
            &hourly,
            &zone,
            at("2026-11-01T00:00:00Z"),
            at("2026-11-01T03:10:00Z"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(due.latest, at("2026-11-01T03:00:00Z"));
        assert_eq!(due.previous, Some(at("2026-11-01T02:00:00Z")));
        assert_eq!((due.earlier, due.capped), (3, false));
        assert_eq!(due.next, at("2026-11-01T04:00:00Z"));
        let often = cron("* * * * *");
        let year = due_occurrences(
            &often,
            &zone,
            at("2025-11-01T00:00:00Z"),
            at("2026-11-01T00:00:30Z"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(year.latest, at("2026-11-01T00:00:00Z"));
        assert_eq!((year.earlier, year.capped), (MISSED_RUN_COUNT_MAX, true));
        let monthly = cron("0 8 1 * *");
        let sparse = due_occurrences(
            &monthly,
            &zone,
            at("2026-01-01T08:00:00Z"),
            at("2026-03-15T00:00:00Z"),
        )
        .unwrap()
        .unwrap();
        assert_eq!(sparse.latest, at("2026-03-01T08:00:00Z"));
        assert_eq!(sparse.previous, Some(at("2026-02-01T08:00:00Z")));
        assert_eq!((sparse.earlier, sparse.capped), (2, false));
    }

    #[test]
    fn cron_equality_and_reanchoring_read_the_schedule() {
        let spelled = cron("0 9 * * mon-fri");
        assert!(same_time_triggers(&spelled, &cron("0  9 * * 1-5")).unwrap());
        assert!(!same_time_triggers(&spelled, &cron("0 10 * * 1-5")).unwrap());
        let stored = at("2026-11-02T09:00:00Z");
        assert_eq!(
            reanchored(&spelled, &TimeZone::UTC, stored, stored - 1).unwrap(),
            None
        );
    }

    #[test]
    fn a_cron_trigger_is_checked_on_save() {
        let check = |text: Option<String>| {
            let mut trigger = cron("0 9 * * *").remove(0);
            trigger.cron = text;
            validate_trigger(&trigger)
        };
        assert!(check(Some("0 9 * * *".to_owned())).is_ok());
        let missing = check(None).unwrap_err();
        assert_eq!(missing.reason.as_deref(), Some("invalid_trigger"));
        assert!(missing.message.contains("cron expression"));
        let broken = check(Some("0 25 * * *".to_owned())).unwrap_err();
        assert!(broken.message.contains("hour field"), "{}", broken.message);
        let long = check(Some("0".repeat(401))).unwrap_err();
        assert_eq!(long.code, ErrorCode::LimitExceeded);
        assert!(
            long.message
                .ends_with("max_trigger_cron=400, asked for 401"),
            "{}",
            long.message
        );
        let list = |range: std::ops::RangeInclusive<u32>| {
            range
                .map(|value| value.to_string())
                .collect::<Vec<_>>()
                .join(",")
        };
        let every = [
            list(0..=59),
            list(0..=23),
            list(1..=31),
            list(1..=12),
            list(0..=6),
        ]
        .join(" ");
        assert_eq!(every.len(), 356);
        assert!(check(Some(every)).is_ok());
    }
}
