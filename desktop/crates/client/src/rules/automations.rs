use minicode_protocol::automations::{
    Automation, AutomationRun, AutomationRunStatus, AutomationRunTrigger, AutomationScheduleKind,
    AutomationTrigger, AutomationTriggerKind, AutomationUpsert,
};
use minicode_protocol::sessions::FallbackReason;

use super::time::{ClockFormat, DateText, format_clock_text};

pub const AUTOMATION_WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

const GITHUB_EVENTS: [(&str, &str); 5] = [
    ("pull_request_opened", "Pull request opened"),
    ("draft_opened", "Draft pull request opened"),
    ("issue_opened", "Issue opened"),
    ("review_requested", "Review requested from me"),
    ("assigned_to_me", "Assigned to me"),
];

const GITLAB_EVENTS: [(&str, &str); 3] = [
    ("merge_request_opened", "Merge request opened"),
    ("issue_opened", "Issue opened"),
    ("assigned_to_me", "Assigned to me"),
];

pub struct Schedule<'a> {
    pub kind: AutomationScheduleKind,
    pub minute: i64,
    pub time: &'a str,
    pub day_of_week: i64,
    pub cron: Option<&'a str>,
}

impl<'a> Schedule<'a> {
    pub fn of_trigger(trigger: &'a AutomationTrigger) -> Schedule<'a> {
        Schedule {
            kind: trigger.schedule_kind,
            minute: trigger.minute,
            time: &trigger.time,
            day_of_week: trigger.day_of_week,
            cron: trigger.cron.as_deref(),
        }
    }

    pub fn of_automation(automation: &'a AutomationUpsert) -> Schedule<'a> {
        Schedule {
            kind: automation.schedule_kind,
            minute: automation.minute,
            time: &automation.time,
            day_of_week: automation.day_of_week,
            cron: automation.cron.as_deref(),
        }
    }
}

pub fn automation_schedule_label(
    schedule: &Schedule,
    clock: ClockFormat,
    text: &dyn DateText,
) -> String {
    if schedule.kind == AutomationScheduleKind::Cron {
        return format!("Cron {}", schedule.cron.unwrap_or_default())
            .trim()
            .to_owned();
    }
    let time = format_clock_text(schedule.time, clock, text);
    match schedule.kind {
        AutomationScheduleKind::Hourly => format!("Hourly at :{:02}", schedule.minute),
        AutomationScheduleKind::Daily => format!("Daily at {time}"),
        AutomationScheduleKind::Weekdays => format!("Weekdays at {time}"),
        _ => {
            let day = usize::try_from(schedule.day_of_week)
                .ok()
                .and_then(|day| AUTOMATION_WEEKDAYS.get(day))
                .copied()
                .unwrap_or("Weekly");
            format!("{day} at {time}")
        }
    }
}

pub fn automation_event_label(kind: AutomationTriggerKind, event: &str) -> Option<&'static str> {
    let events: &[(&str, &str)] = match kind {
        AutomationTriggerKind::Github => &GITHUB_EVENTS,
        AutomationTriggerKind::Gitlab => &GITLAB_EVENTS,
        AutomationTriggerKind::Time | AutomationTriggerKind::Unknown => return None,
    };
    events
        .iter()
        .find(|(known, _)| *known == event)
        .map(|(_, label)| *label)
}

pub fn automation_trigger_label(
    trigger: &AutomationTrigger,
    clock: ClockFormat,
    text: &dyn DateText,
) -> String {
    let forge = match trigger.kind {
        AutomationTriggerKind::Time => {
            return automation_schedule_label(&Schedule::of_trigger(trigger), clock, text);
        }
        AutomationTriggerKind::Github => "GitHub",
        AutomationTriggerKind::Gitlab => "GitLab",
        AutomationTriggerKind::Unknown => return "Unsupported trigger".to_owned(),
    };
    automation_event_label(trigger.kind, &trigger.event)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{forge} {}", trigger.event).trim().to_owned())
}

pub fn automation_scope_labels(trigger: &AutomationTrigger) -> Vec<String> {
    if trigger.kind == AutomationTriggerKind::Time {
        return Vec::new();
    }
    let mut repos: Vec<&str> = Vec::new();
    for repo in trigger
        .repos
        .iter()
        .chain(std::iter::once(&trigger.repo))
        .map(|repo| repo.trim())
        .filter(|repo| !repo.is_empty())
    {
        if !repos.contains(&repo) {
            repos.push(repo);
        }
    }
    let branch = trigger.branch.trim();
    let mut labels = Vec::new();
    if !repos.is_empty() {
        let noun = if repos.len() == 1 {
            "Repository"
        } else {
            "Repositories"
        };
        labels.push(format!("{noun} {}", repos.join(", ")));
    }
    if !branch.is_empty() {
        labels.push(format!("Branch {branch}"));
    }
    labels
}

pub fn automation_filter_labels(trigger: &AutomationTrigger) -> Vec<String> {
    if trigger.kind == AutomationTriggerKind::Time {
        return Vec::new();
    }
    let author = trigger.actor.trim();
    let mut labels = Vec::new();
    if !author.is_empty() && author != "anyone" {
        labels.push(format!("Author {author}"));
    }
    if !trigger.labels.is_empty() {
        labels.push(format!("Labels {}", trigger.labels.join(", ")));
    }
    if trigger.ignore_bots {
        labels.push("Ignores bots".to_owned());
    }
    if trigger.ignore_drafts {
        labels.push("Ignores drafts".to_owned());
    }
    labels
}

pub fn time_trigger(id: String, schedule: &Schedule) -> AutomationTrigger {
    AutomationTrigger {
        id,
        kind: AutomationTriggerKind::Time,
        event: schedule_event(schedule.kind).to_owned(),
        schedule_kind: schedule.kind,
        minute: schedule.minute,
        time: schedule.time.to_owned(),
        day_of_week: schedule.day_of_week,
        cron: None,
        repos: Vec::new(),
        repo: String::new(),
        branch: String::new(),
        actor: "anyone".to_owned(),
        labels: Vec::new(),
        ignore_bots: false,
        ignore_drafts: false,
    }
}

fn schedule_event(kind: AutomationScheduleKind) -> &'static str {
    match kind {
        AutomationScheduleKind::Hourly => "hourly",
        AutomationScheduleKind::Daily => "daily",
        AutomationScheduleKind::Weekdays => "weekdays",
        AutomationScheduleKind::Weekly => "weekly",
        AutomationScheduleKind::Cron => "cron",
        AutomationScheduleKind::Unknown => "unknown",
    }
}

pub fn apply_triggers(draft: &mut AutomationUpsert, triggers: Vec<AutomationTrigger>) {
    let primary = triggers
        .iter()
        .find(|trigger| trigger.kind == AutomationTriggerKind::Time)
        .or_else(|| triggers.first())
        .cloned();
    draft.trigger_kind = primary
        .as_ref()
        .map_or(AutomationTriggerKind::Time, |trigger| trigger.kind);
    draft.trigger_event = primary
        .as_ref()
        .map_or_else(String::new, |trigger| trigger.event.clone());
    draft.schedule_kind = primary
        .as_ref()
        .map_or(AutomationScheduleKind::Weekdays, |trigger| {
            trigger.schedule_kind
        });
    draft.minute = primary.as_ref().map_or(0, |trigger| trigger.minute);
    draft.time = primary
        .as_ref()
        .map_or_else(|| "09:00".to_owned(), |trigger| trigger.time.clone());
    draft.day_of_week = primary.as_ref().map_or(1, |trigger| trigger.day_of_week);
    draft.cron = primary.and_then(|trigger| trigger.cron);
    draft.triggers = triggers;
}

pub fn fallback_reason_text(reason: FallbackReason) -> &'static str {
    match reason {
        FallbackReason::Overloaded => "overloaded",
        FallbackReason::Unreachable => "unreachable",
        FallbackReason::RateLimited => "rate limited",
        FallbackReason::UsageLimit => "out of usage",
        FallbackReason::ModelUnavailable => "unavailable",
        FallbackReason::SignIn => "signed out",
        FallbackReason::Billing => "refused by billing",
        FallbackReason::NotInstalled => "not installed",
        FallbackReason::Unknown => "couldn't answer",
    }
}

pub fn run_fallback_line(run: &AutomationRun) -> Option<String> {
    let last = run.fallbacks.last()?;
    if last.from.harness == last.to.harness && last.from.id == last.to.id {
        return Some(format!(
            "Retried on {} after a connection timeout",
            last.to.name
        ));
    }
    Some(format!(
        "Ran on {} · {} {}",
        last.to.name,
        last.from.name,
        fallback_reason_text(last.reason)
    ))
}

pub const RUN_NOW: &str = "Run now";

pub fn automation_kind_label(kind: AutomationTriggerKind) -> &'static str {
    match kind {
        AutomationTriggerKind::Time => "Scheduled",
        AutomationTriggerKind::Github => "GitHub",
        AutomationTriggerKind::Gitlab => "GitLab",
        AutomationTriggerKind::Unknown => "Event",
    }
}

fn time_event_label(event: &str) -> Option<&'static str> {
    match event {
        "hourly" => Some("Hourly"),
        "daily" => Some("Daily"),
        "weekdays" => Some("Weekdays"),
        "weekly" => Some("Weekly"),
        _ => None,
    }
}

fn event_label(kind: AutomationTriggerKind, event: &str) -> String {
    let found = match kind {
        AutomationTriggerKind::Time => time_event_label(event),
        _ => automation_event_label(kind, event),
    };
    found.unwrap_or(automation_kind_label(kind)).to_owned()
}

pub fn run_trigger_label(
    run: &AutomationRun,
    automation: &Automation,
    clock: ClockFormat,
    text: &dyn DateText,
) -> (AutomationTriggerKind, String) {
    let definition = &automation.definition;
    match run.trigger {
        AutomationRunTrigger::Manual => {
            return (AutomationTriggerKind::Time, RUN_NOW.to_owned());
        }
        AutomationRunTrigger::Event => {
            let kind = run.event_kind.unwrap_or(definition.trigger_kind);
            let event = run.event.as_deref().unwrap_or(&definition.trigger_event);
            return (kind, event_label(kind, event));
        }
        AutomationRunTrigger::Scheduled | AutomationRunTrigger::Unknown => {}
    }
    if let Some(time) = definition
        .triggers
        .iter()
        .find(|trigger| trigger.kind == AutomationTriggerKind::Time)
    {
        let schedule = automation_schedule_label(&Schedule::of_trigger(time), clock, text);
        return (AutomationTriggerKind::Time, schedule);
    }
    match definition.triggers.first() {
        Some(first) => (first.kind, event_label(first.kind, &first.event)),
        None => (AutomationTriggerKind::Time, "Scheduled".to_owned()),
    }
}

const MINUTE_MS: i64 = 60_000;
const NO_TIME: &str = "\u{2014}";

pub fn format_run_at(
    at_ms: i64,
    now_ms: i64,
    clock: ClockFormat,
    tz: &jiff::tz::TimeZone,
    text: &dyn DateText,
) -> String {
    if at_ms <= 0 {
        return NO_TIME.to_owned();
    }
    super::time::format_day_time(at_ms, now_ms, clock, tz, text)
}

pub fn format_run_duration(run: &AutomationRun, now_ms: i64) -> String {
    let live = matches!(
        run.status,
        AutomationRunStatus::Pending | AutomationRunStatus::Running
    );
    let start = run
        .started_at
        .or((run.status != AutomationRunStatus::Pending).then_some(run.created_at))
        .filter(|start| *start != 0);
    let end = run
        .completed_at
        .or((live && start.is_some()).then_some(now_ms));
    let (Some(start), Some(end)) = (start, end) else {
        return NO_TIME.to_owned();
    };
    if end < start {
        return NO_TIME.to_owned();
    }
    let minutes = (end - start) / MINUTE_MS;
    if minutes < 1 {
        return "< 1m".to_owned();
    }
    if minutes < 60 {
        return format!("{minutes}m");
    }
    let (hours, rest) = (minutes / 60, minutes % 60);
    if rest == 0 {
        format!("{hours}h")
    } else {
        format!("{hours}h {rest}m")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutomationDestination {
    New,
    Loading,
    Session(String),
    Deleted,
    Unavailable,
}

pub fn automation_destination_label(destination: &AutomationDestination) -> String {
    match destination {
        AutomationDestination::New => "New session".to_owned(),
        AutomationDestination::Session(title) => title.clone(),
        AutomationDestination::Deleted => "Deleted session".to_owned(),
        AutomationDestination::Loading | AutomationDestination::Unavailable => {
            "A session".to_owned()
        }
    }
}
