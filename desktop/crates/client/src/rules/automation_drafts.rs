use jiff::civil::{Date, Time};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};
use minicode_display::paths::looks_like_project;
use minicode_protocol::HarnessId;
use minicode_protocol::automations::{
    AutomationScheduleKind, AutomationTrigger, AutomationTriggerKind, AutomationUpsert,
    AutomationWorkspaceMode,
};
use minicode_protocol::sessions::RuntimeMode;

use super::automation_templates::AutomationTemplate;
use super::automations::{Schedule, apply_triggers, automation_event_label};
use super::time::{ClockFormat, DateText, format_clock};

pub const MAX_AUTOMATION_TRIGGERS: usize = 20;
pub const MISSED_RUN_GRACE_MINUTES: i64 = 720;
pub const GRACE_OPTIONS: [(i64, &str); 4] = [
    (0, "Skip it"),
    (60, "Run within 1 hour"),
    (720, "Run within 12 hours"),
    (1440, "Run within 1 day"),
];
pub const MINUTE_OPTIONS: [i64; 4] = [0, 15, 30, 45];
pub const TRIGGER_CATEGORIES: [(AutomationTriggerKind, &str); 3] = [
    (AutomationTriggerKind::Time, "Scheduled"),
    (AutomationTriggerKind::Github, "GitHub"),
    (AutomationTriggerKind::Gitlab, "GitLab"),
];
const SCHEDULE_EVENTS: [(&str, &str); 4] = [
    ("hourly", "Hourly"),
    ("daily", "Daily"),
    ("weekdays", "Weekdays"),
    ("weekly", "Weekly"),
];
const GITHUB_EVENTS: [&str; 3] = ["draft_opened", "pull_request_opened", "issue_opened"];
const GITLAB_EVENTS: [&str; 2] = ["merge_request_opened", "issue_opened"];
const DEFAULT_TIME: &str = "09:00";
const ANYONE: &str = "anyone";
const HALF_HOURS: [&str; 2] = ["00", "30"];
const SEARCH_LIMIT_DAYS: i64 = 8;

pub fn new_automation_draft(
    id: String,
    cwd: String,
    harness: HarnessId,
    model: String,
) -> AutomationUpsert {
    AutomationUpsert {
        id,
        name: String::new(),
        prompt: String::new(),
        harness,
        model,
        model_settings: Default::default(),
        cwd,
        workspace_mode: AutomationWorkspaceMode::Current,
        worktree_cwd: String::new(),
        session_folder_id: String::new(),
        reuse_session: false,
        runtime_mode: RuntimeMode::FullAccess,
        trigger_kind: AutomationTriggerKind::Time,
        trigger_event: String::new(),
        schedule_kind: AutomationScheduleKind::Weekdays,
        minute: 0,
        time: DEFAULT_TIME.to_owned(),
        day_of_week: 1,
        cron: None,
        triggers: Vec::new(),
        missed_run_grace_minutes: MISSED_RUN_GRACE_MINUTES,
        enabled: true,
        target_session_id: None,
        worktree_base: None,
        title: None,
        agent_mode: None,
        mascot: None,
        creator_session_id: None,
        fallback_models: None,
    }
}

fn schedule_of(event: &str) -> Option<AutomationScheduleKind> {
    match event {
        "hourly" => Some(AutomationScheduleKind::Hourly),
        "daily" => Some(AutomationScheduleKind::Daily),
        "weekdays" => Some(AutomationScheduleKind::Weekdays),
        "weekly" => Some(AutomationScheduleKind::Weekly),
        _ => None,
    }
}

pub fn create_trigger(id: String, kind: AutomationTriggerKind, event: &str) -> AutomationTrigger {
    AutomationTrigger {
        id,
        kind,
        event: event.to_owned(),
        schedule_kind: (kind == AutomationTriggerKind::Time)
            .then(|| schedule_of(event))
            .flatten()
            .unwrap_or(AutomationScheduleKind::Weekdays),
        minute: 0,
        time: DEFAULT_TIME.to_owned(),
        day_of_week: 1,
        cron: None,
        repos: Vec::new(),
        repo: String::new(),
        branch: String::new(),
        actor: ANYONE.to_owned(),
        labels: Vec::new(),
        ignore_bots: false,
        ignore_drafts: false,
    }
}

pub struct DraftIds {
    pub automation: String,
    pub trigger: String,
}

pub fn draft_from_template(
    ids: DraftIds,
    cwd: String,
    harness: HarnessId,
    model: String,
    template: &AutomationTemplate,
) -> AutomationUpsert {
    let mut draft = new_automation_draft(ids.automation, cwd, harness, model);
    draft.name = template.name.to_owned();
    draft.prompt = template.prompt.to_owned();
    let mut trigger = create_trigger(ids.trigger, template.trigger.kind, template.trigger.event);
    if template.trigger.kind == AutomationTriggerKind::Time {
        trigger.schedule_kind = template.trigger.schedule_kind;
        trigger.time = template.trigger.time.to_owned();
        trigger.day_of_week = template.trigger.day_of_week;
        trigger.minute = template.trigger.minute;
    }
    apply_triggers(&mut draft, vec![trigger]);
    draft
}

pub fn draft_valid(draft: &AutomationUpsert) -> bool {
    !draft.name.trim().is_empty()
        && !draft.prompt.trim().is_empty()
        && looks_like_project(&draft.cwd)
        && !draft.model.is_empty()
}

pub fn without_target(draft: &mut AutomationUpsert) {
    draft.target_session_id = None;
}

pub fn trigger_events(kind: AutomationTriggerKind) -> Vec<(&'static str, &'static str)> {
    let forge = |events: &[&'static str]| {
        events
            .iter()
            .filter_map(|event| automation_event_label(kind, event).map(|label| (*event, label)))
            .collect()
    };
    match kind {
        AutomationTriggerKind::Time => SCHEDULE_EVENTS.to_vec(),
        AutomationTriggerKind::Github => forge(&GITHUB_EVENTS),
        AutomationTriggerKind::Gitlab => forge(&GITLAB_EVENTS),
        AutomationTriggerKind::Unknown => Vec::new(),
    }
}

pub fn editable_trigger(trigger: &AutomationTrigger) -> bool {
    match trigger.kind {
        AutomationTriggerKind::Time => {
            trigger.cron.is_none()
                && matches!(
                    trigger.schedule_kind,
                    AutomationScheduleKind::Hourly
                        | AutomationScheduleKind::Daily
                        | AutomationScheduleKind::Weekdays
                        | AutomationScheduleKind::Weekly
                )
        }
        AutomationTriggerKind::Github | AutomationTriggerKind::Gitlab => {
            trigger_events(trigger.kind)
                .iter()
                .any(|(event, _)| *event == trigger.event)
                && trigger.repos.is_empty()
                && trigger.repo.trim().is_empty()
                && trigger.branch.trim().is_empty()
                && matches!(trigger.actor.trim(), "" | ANYONE)
                && trigger.labels.is_empty()
                && !trigger.ignore_bots
                && !trigger.ignore_drafts
        }
        AutomationTriggerKind::Unknown => false,
    }
}

pub fn time_options(current: &str) -> Vec<String> {
    let mut options = (0..24)
        .flat_map(|hour| HALF_HOURS.map(|minutes| format!("{hour:02}:{minutes}")))
        .collect::<Vec<_>>();
    if !current.is_empty() && !options.iter().any(|option| option == current) {
        options.insert(0, current.to_owned());
    }
    options
}

fn wall_time(hhmm: &str) -> Time {
    let (hour, minute) = hhmm.split_once(':').unwrap_or_default();
    let clamp = |value: &str, max: i8| value.trim().parse::<i8>().unwrap_or(0).clamp(0, max);
    Time::constant(clamp(hour, 23), clamp(minute, 59), 0, 0)
}

fn weekday_index(day: Date) -> i64 {
    i64::from(day.weekday().to_sunday_zero_offset())
}

pub fn next_run_at(schedule: &Schedule, after_ms: i64, tz: &TimeZone) -> Option<i64> {
    let after = Timestamp::from_millisecond(after_ms).ok()?;
    let now = tz.to_datetime(after);
    if schedule.kind == AutomationScheduleKind::Hourly {
        let minute = i8::try_from(schedule.minute.clamp(0, 59)).ok()?;
        let start = now
            .date()
            .to_datetime(Time::constant(now.hour(), minute, 0, 0));
        let mut candidate = tz.to_ambiguous_zoned(start).compatible().ok()?;
        if candidate.timestamp() <= after {
            candidate = candidate.checked_add(1.hour()).ok()?;
        }
        return Some(candidate.timestamp().as_millisecond());
    }
    let wall = wall_time(schedule.time);
    let weekday = schedule.day_of_week.clamp(0, 6);
    (0..SEARCH_LIMIT_DAYS).find_map(|offset| {
        let day = now.date().checked_add(offset.days()).ok()?;
        let at = tz
            .to_ambiguous_zoned(day.to_datetime(wall))
            .compatible()
            .ok()?
            .timestamp();
        let index = weekday_index(day);
        let fits = match schedule.kind {
            AutomationScheduleKind::Weekdays => (1..=5).contains(&index),
            AutomationScheduleKind::Weekly => index == weekday,
            _ => true,
        };
        (at > after && fits).then(|| at.as_millisecond())
    })
}

pub fn gmt_offset_label(at_ms: i64, tz: &TimeZone) -> String {
    let Ok(at) = Timestamp::from_millisecond(at_ms) else {
        return String::new();
    };
    let seconds = tz.to_offset(at).seconds();
    let sign = if seconds >= 0 { '+' } else { '-' };
    let minutes = seconds.unsigned_abs() / 60;
    match minutes % 60 {
        0 => format!("GMT{sign}{}", minutes / 60),
        rest => format!("GMT{sign}{}:{rest:02}", minutes / 60),
    }
}

pub fn next_run_preview(
    at_ms: i64,
    clock: ClockFormat,
    tz: &TimeZone,
    text: &dyn DateText,
) -> String {
    let Ok(at) = Timestamp::from_millisecond(at_ms) else {
        return String::new();
    };
    let day = tz.to_datetime(at).date();
    let zone = tz.to_offset_info(at).abbreviation().to_owned();
    let zone = if zone.is_empty() {
        gmt_offset_label(at_ms, tz)
    } else {
        zone
    };
    format!(
        "Next run {} {}, {} {zone}",
        text.weekday(day, false),
        text.date(day, false),
        format_clock(at_ms, clock, tz, text)
    )
}

#[cfg(test)]
mod tests;
