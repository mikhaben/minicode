use minicode_display::text::js_round;
use minicode_display::usage_limit::{says_usage_limit, usage_limit_name};
use minicode_protocol::accounts::LimitWindowKind;
use minicode_protocol::sessions::{Block, NoticeKind, TurnQuotaReason, UsageLimit};

use super::*;
use crate::rules::session_turns::{AgentTurnView, TurnViewState, checkpoint_paths};

const SESSION_WINDOW_MINUTES: u64 = 300;
const WEEKLY_WINDOW_MINUTES: u64 = 10_080;
const MONTHLY_WINDOW_MINUTES: u64 = 43_200;
const WARNING_PERCENT: f64 = 70.;
const DANGER_PERCENT: f64 = 90.;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum UsageTone {
    Normal,
    Warning,
    Danger,
}

pub fn clamp_used_percent(value: f64) -> f64 {
    if value.is_finite() {
        value.clamp(0., 100.)
    } else {
        0.
    }
}

pub fn usage_tone(used_percent: f64) -> UsageTone {
    let shown = js_round(clamp_used_percent(used_percent));
    if shown >= DANGER_PERCENT {
        UsageTone::Danger
    } else if shown >= WARNING_PERCENT {
        UsageTone::Warning
    } else {
        UsageTone::Normal
    }
}

pub fn format_usage_percent(used_percent: f64) -> String {
    format!("{}%", js_round(clamp_used_percent(used_percent)))
}

pub fn format_window_label(window_minutes: u64) -> String {
    const DAY: u64 = 60 * 24;
    const WEEK: u64 = DAY * 7;
    match window_minutes {
        WEEKLY_WINDOW_MINUTES => "wk".to_owned(),
        MONTHLY_WINDOW_MINUTES => "mo".to_owned(),
        SESSION_WINDOW_MINUTES => "5h".to_owned(),
        60 => "1h".to_owned(),
        minutes if minutes < 60 => format!("{minutes}m"),
        minutes if minutes % WEEK == 0 => format!("{}wk", minutes / WEEK),
        minutes if minutes % DAY == 0 => format!("{}d", minutes / DAY),
        minutes if minutes % 60 == 0 => format!("{}h", minutes / 60),
        minutes => format!("{minutes}m"),
    }
}

pub fn format_reset_duration(ms: i64) -> String {
    if ms <= 0 {
        return "now".into();
    }
    let minutes = ms / 60_000;
    let hours = minutes / 60;
    if hours >= 24 {
        let days = hours / 24;
        let rest = hours % 24;
        if rest > 0 {
            format!("{days}d {rest}h")
        } else {
            format!("{days}d")
        }
    } else if hours > 0 {
        let rest = minutes % 60;
        if rest > 0 {
            format!("{hours}h {rest}m")
        } else {
            format!("{hours}h")
        }
    } else {
        format!("{minutes}m")
    }
}

pub fn format_reset_countdown(ms: i64) -> String {
    let duration = format_reset_duration(ms);
    if duration == "now" {
        "Resets now".to_owned()
    } else {
        format!("Resets in {duration}")
    }
}

pub fn rate_limit_window_tooltip(window: &LimitWindow, now: i64, show_remaining: bool) -> String {
    let percent = clamp_used_percent(window.used_percent);
    let usage = format!(
        "{} {}",
        format_usage_percent(if show_remaining {
            100. - percent
        } else {
            percent
        }),
        if show_remaining { "remaining" } else { "used" }
    );
    match window.resets_at {
        None => format!(
            "{usage} · {} window",
            format_window_label(window.window_minutes)
        ),
        Some(at) => format!("{usage} · {}", format_reset_countdown(at - now)),
    }
}

pub fn format_usage_limit_reset(
    resets_at: i64,
    now: i64,
    clock: ClockFormat,
    tz: &TimeZone,
    text: &dyn DateText,
) -> String {
    let when = format_usage_limit_reset_at(resets_at, now, clock, tz, text);
    format!("{when} · in {}", format_reset_duration(resets_at - now))
}

pub fn format_usage_limit_reset_at(
    resets_at: i64,
    now: i64,
    clock: ClockFormat,
    tz: &TimeZone,
    text: &dyn DateText,
) -> String {
    let time = format_clock(resets_at, clock, tz, text);
    if local_day(resets_at, tz) == local_day(now, tz) {
        time
    } else {
        format!("{}, {time}", format_date(resets_at, now, tz, text))
    }
}

pub fn usage_limit_reset_line(
    resets_at: i64,
    now: i64,
    clock: ClockFormat,
    tz: &TimeZone,
    text: &dyn DateText,
) -> String {
    let when = format_usage_limit_reset_at(resets_at, now, clock, tz, text);
    if resets_at > now {
        format!("Resets {when}")
    } else if local_day(resets_at, tz) == local_day(now, tz) {
        format!("Reset at {when}")
    } else {
        format!("Reset on {when}")
    }
}

pub const ACCOUNT_BLOCKED_NOTICE: &str =
    "The account refused this turn. It won't continue by itself.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageLimitNotice {
    pub waiting: bool,
    pub text: String,
    pub switch_label: String,
    pub blocked: bool,
    pub action: Option<AccountAction>,
}

pub fn usage_limit_notice(
    limit: &UsageLimit,
    provider: &str,
    now: i64,
    clock: ClockFormat,
    tz: &TimeZone,
    text: &dyn DateText,
) -> UsageLimitNotice {
    if let Some(reason) = limit.account_block {
        return UsageLimitNotice {
            waiting: false,
            text: ACCOUNT_BLOCKED_NOTICE.to_owned(),
            switch_label: String::new(),
            blocked: true,
            action: account_action(provider, reason),
        };
    }
    let waiting = limit.resets_at.is_some_and(|at| at > now);
    let sentence = match limit.resets_at {
        None => "The turn stopped here until the usage window resets.".to_owned(),
        Some(at) if waiting => format!(
            "The turn stopped here. The window resets at {}.",
            format_usage_limit_reset(at, now, clock, tz, text)
        ),
        Some(_) => "The turn stopped here. The window has reset.".to_owned(),
    };
    UsageLimitNotice {
        waiting,
        text: sentence,
        switch_label: if limit.resume_at_reset {
            "Resuming at reset"
        } else {
            "Resume at reset"
        }
        .to_owned(),
        blocked: false,
        action: None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnUsageLimit {
    pub resets_at: Option<i64>,
    pub account_id: Option<String>,
    pub window: Option<LimitWindowKind>,
    pub message: Option<LimitMessage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LimitMessage {
    pub block_id: String,
    pub text: String,
}

impl TurnUsageLimit {
    pub fn title(&self) -> String {
        let named = self
            .message
            .as_ref()
            .and_then(|message| usage_limit_name(&message.text));
        let window = match self.window {
            Some(LimitWindowKind::Session) => Some("5-hour"),
            Some(LimitWindowKind::Weekly | LimitWindowKind::ModelWeekly) => Some("Weekly"),
            Some(LimitWindowKind::Monthly) => Some("Monthly"),
            Some(LimitWindowKind::Unknown) | None => None,
        };
        let mut name = named.or(window).unwrap_or("Usage").chars();
        let first = name.next().map(|first| first.to_ascii_uppercase());
        first
            .into_iter()
            .chain(name)
            .chain(" limit reached".chars())
            .collect()
    }
}

const LIMIT_LINE_MAX_CHARS: usize = 160;

fn is_limit_line(text: &str) -> bool {
    let text = text.trim();
    !text.contains('\n') && text.chars().count() <= LIMIT_LINE_MAX_CHARS && says_usage_limit(text)
}

pub fn turn_usage_limit(turn: &AgentTurnView) -> Option<TurnUsageLimit> {
    if turn.state != TurnViewState::Done || turn.continues {
        return None;
    }
    let quota = turn.user.as_ref()?.turn.as_ref()?.quota.as_ref()?;
    if quota.reason != TurnQuotaReason::UsageLimit {
        return None;
    }
    let last = turn.blocks.iter().rev().find(|block| {
        !matches!(block.as_ref(), Block::System(system) if checkpoint_paths(system).is_some())
    });
    let message = last.and_then(|block| match block.as_ref() {
        Block::System(system) if system.notice == Some(NoticeKind::Error) => Some(LimitMessage {
            block_id: system.id.clone(),
            text: system.text.clone(),
        }),
        Block::Assistant(reply) if is_limit_line(&reply.text) => Some(LimitMessage {
            block_id: reply.id.clone(),
            text: reply.text.clone(),
        }),
        _ => None,
    });
    Some(TurnUsageLimit {
        resets_at: quota.resets_at,
        account_id: quota.account_id.clone(),
        window: quota.window,
        message,
    })
}

pub fn use_reset_confirmation(
    provider: AccountProvider,
    login_name: &str,
    reset_title: &str,
    expires: Option<&str>,
) -> (String, String) {
    let expires = expires
        .map(|when| format!(" that expires {when}"))
        .unwrap_or_default();
    if provider == AccountProvider::Claude {
        return (
            format!("Use “{reset_title}”?"),
            format!(
                "{login_name}’s Claude limits refill now. This uses the reset{expires}; it can’t be undone."
            ),
        );
    }
    if provider == AccountProvider::Antigravity {
        return (
            format!("Use “{reset_title}”?"),
            format!(
                "{login_name}’s Google quota refills now. This uses the reset{expires}; it can’t be undone."
            ),
        );
    }
    (
        format!("Use a {}?", reset_title.to_lowercase()),
        format!(
            "{login_name}’s Codex limits start over now. This spends the reset{expires}; it can’t be undone."
        ),
    )
}

pub fn reset_outcome_message(outcome: ResetOutcome) -> Option<&'static str> {
    Some(match outcome {
        ResetOutcome::Reset => return None,
        ResetOutcome::NoCredit => "No banked resets are available.",
        ResetOutcome::AlreadyRedeemed => "That reset is already spent.",
        ResetOutcome::NothingToReset => "There’s no active usage to reset.",
        ResetOutcome::Cooldown => {
            "Another reset on this account is still going through. Nothing was used; try again in a minute."
        }
        ResetOutcome::Paused => "This reset is paused. Nothing was used.",
        ResetOutcome::Expired => "This reset has expired. Nothing was used.",
        ResetOutcome::Ineligible => "This reset isn’t available any more. Nothing was used.",
        ResetOutcome::Unknown => "Unknown reset outcome. Refresh usage before another reset.",
    })
}

#[cfg(test)]
#[test]
fn the_reset_confirmation_names_the_credit_and_its_expiry() {
    assert_eq!(
        use_reset_confirmation(
            AccountProvider::Codex,
            "Work",
            "Weekly limit reset",
            Some("Today 18:00")
        ),
        (
            "Use a weekly limit reset?".to_owned(),
            "Work’s Codex limits start over now. This spends the reset that expires Today 18:00; it can’t be undone.".to_owned()
        )
    );
    assert_eq!(
        use_reset_confirmation(AccountProvider::Codex, "Work", "Limit reset", None).1,
        "Work’s Codex limits start over now. This spends the reset; it can’t be undone."
    );
    assert_eq!(
        use_reset_confirmation(
            AccountProvider::Claude,
            "Work",
            "New model launch: one Fable reset",
            Some("9 Mar, 16:59")
        ),
        (
            "Use “New model launch: one Fable reset”?".to_owned(),
            "Work’s Claude limits refill now. This uses the reset that expires 9 Mar, 16:59; it can’t be undone.".to_owned()
        )
    );
}
