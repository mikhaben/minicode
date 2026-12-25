use jiff::tz::TimeZone;
use minicode_protocol::automations::{
    AUTOMATION_ATTRIBUTES, Automation, AutomationFailure, AutomationIssueKind,
    AutomationPauseCause, AutomationRun, AutomationRunPath, AutomationRunStatus, AutomationStatus,
    AutomationTargetState, AutomationTriggerKind, RUN_AUTOMATION_ID,
};
use minicode_protocol::sessions::Attributes;

use super::agent_rows::archived_label;
use super::time::{
    ClockFormat, DateText, format_day_time, format_elapsed, format_next_run, spoken_time,
};

const EVENT_WORDS: [(&str, &str); 6] = [
    ("review_requested", "On review request"),
    ("pull_request_opened", "On new pull request"),
    ("draft_opened", "On new draft"),
    ("issue_opened", "On new issue"),
    ("assigned_to_me", "On assignment"),
    ("merge_request_opened", "On new merge request"),
];
const UNNAMED_SESSION: &str = "Its session";
const BROKEN_BODY: &str = "It can\u{2019}t resume or run until its runs have a place to go.";
const SESSION_DELETED: &str = "Session deleted";
const RUNNING: &str = "Running";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutomationTone {
    Neutral,
    Error,
    Warning,
    Live,
    Success,
}

impl AutomationTone {
    pub fn as_str(self) -> &'static str {
        match self {
            AutomationTone::Neutral => "neutral",
            AutomationTone::Error => "error",
            AutomationTone::Warning => "warning",
            AutomationTone::Live => "live",
            AutomationTone::Success => "success",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusRow {
    TargetDeleted,
    TargetArchived,
    PausedAfterFailures,
    PausedTargetBack,
    Paused,
    Running,
    Failed,
    Scheduled,
    OnEvent,
}

impl StatusRow {
    pub fn id(self) -> &'static str {
        match self {
            StatusRow::TargetDeleted => "A1",
            StatusRow::TargetArchived => "A2",
            StatusRow::PausedAfterFailures => "A3",
            StatusRow::PausedTargetBack => "A4",
            StatusRow::Paused => "A5",
            StatusRow::Running => "A6",
            StatusRow::Failed => "A7",
            StatusRow::Scheduled => "A8",
            StatusRow::OnEvent => "A9",
        }
    }
}

pub struct StatusFacts<'a> {
    pub status: AutomationStatus,
    pub pause_cause: Option<AutomationPauseCause>,
    pub target_title: Option<&'a str>,
    pub undelivered: bool,
    pub next_run_at: Option<i64>,
    pub event: Option<&'a str>,
}

impl<'a> StatusFacts<'a> {
    pub fn of(automation: &'a Automation) -> Self {
        StatusFacts {
            status: automation.status,
            pause_cause: automation.pause_cause,
            target_title: automation
                .target_session
                .as_ref()
                .and_then(|target| target.title.as_deref()),
            undelivered: automation
                .failure
                .as_ref()
                .is_some_and(|failure| failure.undelivered),
            next_run_at: automation.next_run_at,
            event: automation
                .definition
                .triggers
                .iter()
                .find(|trigger| {
                    matches!(
                        trigger.kind,
                        AutomationTriggerKind::Github | AutomationTriggerKind::Gitlab
                    )
                })
                .map(|trigger| trigger.event.as_str()),
        }
    }
}

pub struct Now<'a> {
    pub at_ms: i64,
    pub clock: ClockFormat,
    pub tz: &'a TimeZone,
    pub text: &'a dyn DateText,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusLook {
    pub row: StatusRow,
    pub pause: Option<AutomationTone>,
    pub line: String,
    pub tone: AutomationTone,
    pub broken: bool,
}

fn event_words(event: &str) -> String {
    EVENT_WORDS
        .iter()
        .find(|(known, _)| *known == event)
        .map_or_else(
            || format!("On {}", event.replace('_', " ")),
            |(_, words)| (*words).to_owned(),
        )
}

pub fn automation_status_look(facts: &StatusFacts, now: &Now) -> StatusLook {
    let title = facts.target_title.unwrap_or(UNNAMED_SESSION);
    let look = |row, pause, line: String, tone| StatusLook {
        row,
        pause,
        line,
        tone,
        broken: matches!(row, StatusRow::TargetDeleted | StatusRow::TargetArchived),
    };
    let warning = Some(AutomationTone::Warning);
    let neutral = Some(AutomationTone::Neutral);
    match facts.status {
        AutomationStatus::BrokenDeleted => look(
            StatusRow::TargetDeleted,
            warning,
            format!("{title} was deleted"),
            AutomationTone::Warning,
        ),
        AutomationStatus::BrokenArchived => look(
            StatusRow::TargetArchived,
            warning,
            format!("{title} is archived"),
            AutomationTone::Warning,
        ),
        AutomationStatus::Paused => match facts.pause_cause {
            Some(AutomationPauseCause::RepeatedFailures) => look(
                StatusRow::PausedAfterFailures,
                Some(AutomationTone::Error),
                "Paused after 3 failed runs".to_owned(),
                AutomationTone::Error,
            ),
            Some(AutomationPauseCause::TargetLost) => look(
                StatusRow::PausedTargetBack,
                neutral,
                "Paused when its session was archived".to_owned(),
                AutomationTone::Neutral,
            ),
            Some(AutomationPauseCause::Unknown) | None => look(
                StatusRow::Paused,
                neutral,
                "Paused".to_owned(),
                AutomationTone::Neutral,
            ),
        },
        AutomationStatus::Running => look(
            StatusRow::Running,
            None,
            "Running now".to_owned(),
            AutomationTone::Live,
        ),
        AutomationStatus::Failed => look(
            StatusRow::Failed,
            None,
            if facts.undelivered {
                "Result not delivered"
            } else {
                "Last run failed"
            }
            .to_owned(),
            AutomationTone::Error,
        ),
        AutomationStatus::Ok | AutomationStatus::Unknown => match facts.next_run_at {
            Some(at) => look(
                StatusRow::Scheduled,
                None,
                format_next_run(at, now.at_ms, now.clock, now.tz, now.text),
                AutomationTone::Neutral,
            ),
            None => look(
                StatusRow::OnEvent,
                None,
                facts.event.map(event_words).unwrap_or_default(),
                AutomationTone::Neutral,
            ),
        },
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BannerAction {
    UnarchiveAndResume,
    Fix,
    AskAgent,
    OpenRun,
    Resume,
}

pub const FIX: &str = "Fix";
pub const ASK_AGENT_TO_FIX: &str = "Ask agent to fix";
pub const UNARCHIVE_AND_RESUME: &str = "Unarchive and resume";
pub const OPEN_RUN: &str = "Open run";
pub const RESUME: &str = "Resume";

impl BannerAction {
    pub fn label(self) -> &'static str {
        match self {
            BannerAction::UnarchiveAndResume => UNARCHIVE_AND_RESUME,
            BannerAction::Fix => FIX,
            BannerAction::AskAgent => ASK_AGENT_TO_FIX,
            BannerAction::OpenRun => OPEN_RUN,
            BannerAction::Resume => RESUME,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BannerMeta {
    Last(i64),
    At(i64),
}

pub fn banner_meta_line(meta: BannerMeta, now: &Now) -> String {
    let when = |at: i64| {
        spoken_time(
            &format_day_time(at, now.at_ms, now.clock, now.tz, now.text),
            false,
        )
    };
    match meta {
        BannerMeta::Last(at) => format!("Last {}", when(at)),
        BannerMeta::At(at) => when(at),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusBanner {
    pub tone: AutomationTone,
    pub alert: bool,
    pub title: String,
    pub meta: Option<BannerMeta>,
    pub body: String,
    pub actions: Vec<BannerAction>,
}

fn failure_actions(failure: Option<&AutomationFailure>) -> Vec<BannerAction> {
    let open = failure
        .is_some_and(|failure| failure.session_id.is_some())
        .then_some(BannerAction::OpenRun);
    open.into_iter().chain([BannerAction::AskAgent]).collect()
}

pub fn automation_banner(automation: &Automation, look: &StatusLook) -> Option<StatusBanner> {
    let failure = automation.failure.as_ref();
    let reason = failure
        .map(|failure| failure.reason.clone())
        .unwrap_or_default();
    match look.row {
        StatusRow::TargetDeleted | StatusRow::TargetArchived => Some(StatusBanner {
            tone: AutomationTone::Warning,
            alert: false,
            title: format!("Paused: {}", look.line),
            meta: None,
            body: BROKEN_BODY.to_owned(),
            actions: (look.row == StatusRow::TargetArchived)
                .then_some(BannerAction::UnarchiveAndResume)
                .into_iter()
                .chain([BannerAction::Fix, BannerAction::AskAgent])
                .collect(),
        }),
        StatusRow::PausedAfterFailures => Some(StatusBanner {
            tone: AutomationTone::Error,
            alert: false,
            title: look.line.clone(),
            meta: failure.map(|failure| BannerMeta::Last(failure.at)),
            body: reason,
            actions: failure_actions(failure),
        }),
        StatusRow::PausedTargetBack => {
            let title = automation
                .target_session
                .as_ref()
                .and_then(|target| target.title.as_deref())
                .unwrap_or(UNNAMED_SESSION);
            Some(StatusBanner {
                tone: AutomationTone::Neutral,
                alert: false,
                title: look.line.clone(),
                meta: None,
                body: format!(
                    "{title} is back, but restoring it didn\u{2019}t resume this automation."
                ),
                actions: vec![BannerAction::Resume],
            })
        }
        StatusRow::Failed => Some(StatusBanner {
            tone: AutomationTone::Error,
            alert: true,
            title: if failure.is_some_and(|failure| failure.undelivered) {
                "Last result wasn\u{2019}t delivered"
            } else {
                "Last run failed"
            }
            .to_owned(),
            meta: failure.map(|failure| BannerMeta::At(failure.at)),
            body: reason,
            actions: failure_actions(failure),
        }),
        StatusRow::Paused | StatusRow::Running | StatusRow::Scheduled | StatusRow::OnEvent => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BannerIcon {
    Alert,
    Pause,
    Pulse,
    Check,
    Stop,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StateBannerAction {
    Banner(BannerAction),
    OpenRun(RunOpen),
    StopRun(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateBannerMeta {
    Banner(BannerMeta),
    Started(i64),
    Finished { at: i64, duration_ms: Option<i64> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateBanner {
    pub tone: AutomationTone,
    pub icon: BannerIcon,
    pub title: String,
    pub meta: Option<StateBannerMeta>,
    pub body: String,
    pub actions: Vec<StateBannerAction>,
}

pub fn state_banner_meta_line(meta: StateBannerMeta, now: &Now) -> String {
    match meta {
        StateBannerMeta::Banner(meta) => banner_meta_line(meta, now),
        StateBannerMeta::Started(at) => format!(
            "Started {}",
            spoken_time(
                &format_day_time(at, now.at_ms, now.clock, now.tz, now.text),
                true,
            )
        ),
        StateBannerMeta::Finished { at, duration_ms } => {
            let when = spoken_time(
                &format_day_time(at, now.at_ms, now.clock, now.tz, now.text),
                false,
            );
            match duration_ms.and_then(|ms| format_elapsed(Some(ms))) {
                Some(duration) if !when.is_empty() => format!("{when}, took {duration}"),
                Some(duration) => format!("Took {duration}"),
                None => when,
            }
        }
    }
}

pub fn automation_state_banner(
    automation: &Automation,
    look: &StatusLook,
    latest_run: Option<&AutomationRun>,
) -> Option<StateBanner> {
    if let Some(banner) = automation_banner(automation, look) {
        return Some(StateBanner {
            tone: banner.tone,
            icon: if banner.alert {
                BannerIcon::Alert
            } else {
                BannerIcon::Pause
            },
            title: banner.title,
            meta: banner.meta.map(StateBannerMeta::Banner),
            body: banner.body,
            actions: banner
                .actions
                .into_iter()
                .map(StateBannerAction::Banner)
                .collect(),
        });
    }
    if look.row == StatusRow::Running {
        let active = latest_run.filter(|run| {
            matches!(
                run.status,
                AutomationRunStatus::Pending | AutomationRunStatus::Running
            )
        });
        let started = active
            .and_then(|run| run.started_at.or(Some(run.created_at)))
            .filter(|at| *at > 0);
        let mut actions = Vec::new();
        if let Some(open) = active.and_then(|run| run_place(run).opens) {
            actions.push(StateBannerAction::OpenRun(open));
        }
        if let Some(session_id) = active.and_then(|run| {
            run.session
                .as_ref()
                .map(|session| session.session_id.clone())
                .or_else(|| run.session_id.clone())
        }) {
            actions.push(StateBannerAction::StopRun(session_id));
        }
        return Some(StateBanner {
            tone: AutomationTone::Live,
            icon: BannerIcon::Pulse,
            title: "Running now".to_owned(),
            meta: started.map(StateBannerMeta::Started),
            body: String::new(),
            actions,
        });
    }
    if let Some(run) = latest_run {
        let (tone, icon, title) = match run.status {
            AutomationRunStatus::Succeeded => (
                AutomationTone::Success,
                BannerIcon::Check,
                "Last run succeeded",
            ),
            AutomationRunStatus::Cancelled => (
                AutomationTone::Neutral,
                BannerIcon::Stop,
                "Last run was stopped",
            ),
            _ => return None,
        };
        let at = run
            .completed_at
            .or(run.started_at)
            .or(Some(run.created_at))
            .filter(|at| *at > 0);
        let start = run
            .started_at
            .or((run.status != AutomationRunStatus::Pending).then_some(run.created_at))
            .filter(|at| *at > 0);
        let duration_ms = start
            .zip(run.completed_at)
            .filter(|(start, end)| end >= start)
            .map(|(start, end)| end - start);
        let actions = run_place(run)
            .opens
            .map(StateBannerAction::OpenRun)
            .into_iter()
            .collect();
        return Some(StateBanner {
            tone,
            icon,
            title: title.to_owned(),
            meta: at.map(|at| StateBannerMeta::Finished { at, duration_ms }),
            body: String::new(),
            actions,
        });
    }
    let (tone, icon, title) = match automation.last_run_status? {
        AutomationRunStatus::Succeeded => (
            AutomationTone::Success,
            BannerIcon::Check,
            "Last run succeeded",
        ),
        AutomationRunStatus::Cancelled => (
            AutomationTone::Neutral,
            BannerIcon::Stop,
            "Last run was stopped",
        ),
        _ => return None,
    };
    Some(StateBanner {
        tone,
        icon,
        title: title.to_owned(),
        meta: automation
            .last_run_at
            .filter(|at| *at > 0)
            .map(|at| StateBannerMeta::Finished {
                at,
                duration_ms: None,
            }),
        body: String::new(),
        actions: Vec::new(),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunResult {
    Succeeded,
    Failed,
    Interrupted,
    NotDelivered,
    Stopped,
    Skipped,
    Missed,
    Running,
    Waiting,
    Unknown,
}

impl RunResult {
    pub fn of(run: &AutomationRun, failure: Option<&AutomationFailure>) -> RunResult {
        if failure.is_some_and(|failure| failure.undelivered && failure.run_id == run.id) {
            return RunResult::NotDelivered;
        }
        match run.status {
            AutomationRunStatus::Pending | AutomationRunStatus::Running => RunResult::Running,
            AutomationRunStatus::Waiting => RunResult::Waiting,
            AutomationRunStatus::Succeeded => RunResult::Succeeded,
            AutomationRunStatus::Failed => RunResult::Failed,
            AutomationRunStatus::Interrupted => RunResult::Interrupted,
            AutomationRunStatus::Cancelled => RunResult::Stopped,
            AutomationRunStatus::Skipped if run.missed.is_some() => RunResult::Missed,
            AutomationRunStatus::Skipped => RunResult::Skipped,
            AutomationRunStatus::Unknown => RunResult::Unknown,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            RunResult::Succeeded => "Succeeded",
            RunResult::Failed => "Failed",
            RunResult::Interrupted => "Interrupted",
            RunResult::NotDelivered => "Not delivered",
            RunResult::Stopped => "Stopped",
            RunResult::Skipped => "Skipped",
            RunResult::Missed => "Missed",
            RunResult::Running => RUNNING,
            RunResult::Waiting => "Waiting",
            RunResult::Unknown => "Unknown",
        }
    }

    pub fn tone(self) -> AutomationTone {
        match self {
            RunResult::Succeeded => AutomationTone::Success,
            RunResult::Failed | RunResult::Interrupted => AutomationTone::Error,
            RunResult::NotDelivered => AutomationTone::Warning,
            RunResult::Running => AutomationTone::Live,
            RunResult::Stopped
            | RunResult::Skipped
            | RunResult::Missed
            | RunResult::Waiting
            | RunResult::Unknown => AutomationTone::Neutral,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunOpen {
    pub session_id: String,
    pub message_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunPlace {
    pub title: String,
    pub reason: bool,
    pub hint: Option<&'static str>,
    pub opens: Option<RunOpen>,
}

pub fn run_place(run: &AutomationRun) -> RunPlace {
    let session = run
        .session
        .as_ref()
        .filter(|_| !matches!(run.path, None | Some(AutomationRunPath::Unknown)));
    let Some(session) = session else {
        return RunPlace {
            title: run
                .error
                .clone()
                .filter(|error| !error.trim().is_empty())
                .unwrap_or_else(|| RunResult::of(run, None).label().to_owned()),
            reason: true,
            hint: None,
            opens: None,
        };
    };
    let title = session
        .title
        .clone()
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| UNNAMED_SESSION.to_owned());
    let running = matches!(
        run.status,
        AutomationRunStatus::Pending | AutomationRunStatus::Running
    );
    let (hint, opens) = match session.state {
        AutomationTargetState::Deleted => (Some(SESSION_DELETED), false),
        AutomationTargetState::Archived => {
            (Some(archived_label(session.archived_by.as_ref())), true)
        }
        AutomationTargetState::Live | AutomationTargetState::Unknown => {
            (running.then_some(RUNNING), true)
        }
    };
    RunPlace {
        title,
        reason: false,
        hint,
        opens: opens.then(|| RunOpen {
            session_id: session.session_id.clone(),
            message_id: (run.path == Some(AutomationRunPath::Direct))
                .then(|| run.message_id.clone())
                .flatten(),
        }),
    }
}

pub fn automations_dot(rows: &[Automation]) -> Option<AutomationIssueKind> {
    rows.iter()
        .filter_map(|row| row.issue.as_ref())
        .filter(|issue| issue.unseen && issue.kind != AutomationIssueKind::Unknown)
        .max_by_key(|issue| issue.at)
        .map(|issue| issue.kind)
}

pub fn is_run_session(attributes: &Attributes) -> bool {
    attributes
        .get(AUTOMATION_ATTRIBUTES)
        .is_some_and(|values| values.contains_key(RUN_AUTOMATION_ID))
}

pub fn unseen_issue_at(automation: &Automation) -> Option<i64> {
    automation
        .issue
        .as_ref()
        .filter(|issue| issue.unseen)
        .map(|issue| issue.at)
}

const FIX_FOLLOW_UP: &str = "Use minicode-cli automations to look at its recent runs and settings, then suggest a fix, such as other fallback models. Ask me before you change anything.";

fn and_list(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_lowercase().chain(chars).collect()
    })
}

fn mention(row: &Automation) -> String {
    crate::rules::automation_mentions::automation_mention_text(
        &crate::rules::automation_mentions::AutomationMention {
            id: row.definition.id.clone(),
            name: row.definition.name.clone(),
        },
    )
}

pub fn fix_request(
    rows: &[&Automation],
    when: impl Fn(i64) -> String,
    clock: impl Fn(&str) -> String,
) -> String {
    let title = |row: &Automation| {
        row.target_session
            .as_ref()
            .and_then(|target| target.title.clone())
            .unwrap_or_else(|| UNNAMED_SESSION.to_owned())
    };
    let [row] = rows else {
        let names: Vec<String> = rows.iter().map(|row| mention(row)).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let target = rows.first().map(|row| title(row)).unwrap_or_default();
        return format!(
            "{} are paused because {target}, the session they deliver into, is archived.\n\nHelp me fix them with minicode-cli automations. Ask me whether to restore that session or pick a new destination for each (a new chat for each run, or another session), then make the change and resume them.",
            and_list(&names)
        );
    };
    let name = &mention(row);
    let failure = row.failure.as_ref();
    match (row.status, failure) {
        (AutomationStatus::BrokenDeleted, _) => format!(
            "{name} is paused because {}, the session it delivers into, was deleted.\n\nHelp me fix it with minicode-cli automations. Ask me whether to pick a new destination (a new chat for each run, or another session), then make the change and resume it.",
            title(row)
        ),
        (AutomationStatus::BrokenArchived, _) => format!(
            "{name} is paused because {}, the session it delivers into, is archived.\n\nHelp me fix it with minicode-cli automations. Ask me whether to restore that session or pick a new destination (a new chat for each run, or another session), then make the change and resume it.",
            title(row)
        ),
        (_, Some(failure)) if failure.undelivered => format!(
            "{name} ran {}, but its result never reached {}: {}\n\n{FIX_FOLLOW_UP}",
            when(failure.at),
            title(row),
            lower_first(&clock(&failure.reason))
        ),
        (status, Some(failure)) => format!(
            "{name} failed {}{}: {}\n\n{FIX_FOLLOW_UP}",
            when(failure.at),
            if status == AutomationStatus::Paused {
                ", its third failed run in a row, so it was paused"
            } else {
                ""
            },
            lower_first(&clock(&failure.reason))
        ),
        (_, None) => format!(
            "Help me with {name}. Use minicode-cli automations to look at its settings and recent runs, and ask me what I want to change."
        ),
    }
}

pub fn new_automation_request(project: Option<&str>) -> String {
    let place = project
        .map(|project| format!(" for {project}"))
        .unwrap_or_default();
    format!(
        "Help me set up a new automation{place}. Ask me what it should do, when it should run (a schedule, or GitHub or GitLab events), and where its runs should go (a new chat each time, or an existing session). Then create it with minicode-cli automations and show me what you made."
    )
}

#[cfg(test)]
mod tests;
