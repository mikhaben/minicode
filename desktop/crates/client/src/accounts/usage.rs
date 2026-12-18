use minicode_protocol::accounts::{LimitWindow, UsageFailureReason};

use crate::rules::accounts::{
    self as rules, AccountAction, FailedRead, LoginUsage, UsageTone, clamp_used_percent,
};

#[derive(Clone, Debug, PartialEq)]
pub struct QuotaRow {
    pub window: LimitWindow,
    pub used: f64,
    pub shown: f64,
    pub fill: f32,
    pub tone: UsageTone,
}

#[derive(Clone, Debug, PartialEq)]
pub enum UsageState {
    Reading,
    Unavailable(String),
    Blocked {
        message: String,
        reason: UsageFailureReason,
        action: Option<AccountAction>,
    },
    Stale(FailedRead),
    Windows {
        rows: Vec<QuotaRow>,
        failed: Option<FailedRead>,
    },
}

pub fn meter_fill(shown_percent: f64) -> f64 {
    let percent = clamp_used_percent(shown_percent);
    if percent <= 0. {
        return 0.;
    }
    percent.round().max(1.)
}

pub fn quota_row(window: &LimitWindow, remaining: bool) -> QuotaRow {
    let used = clamp_used_percent(window.used_percent);
    let shown = if remaining { 100. - used } else { used };
    QuotaRow {
        window: window.clone(),
        used,
        shown,
        fill: (meter_fill(shown) / 100.) as f32,
        tone: rules::usage_tone(used),
    }
}

pub fn usage_state(usage: &LoginUsage, provider: &str, now: i64, remaining: bool) -> UsageState {
    match usage {
        LoginUsage::Reading => UsageState::Reading,
        LoginUsage::Unavailable { message } => UsageState::Unavailable(message.clone()),
        LoginUsage::Blocked { message, reason } => UsageState::Blocked {
            message: message.clone(),
            reason: *reason,
            action: rules::account_action(provider, *reason),
        },
        LoginUsage::Windows {
            failed_read: Some(failed),
            ..
        } if rules::is_stale_read(failed, now) => UsageState::Stale(failed.clone()),
        LoginUsage::Windows {
            windows,
            failed_read,
        } => UsageState::Windows {
            rows: windows
                .iter()
                .map(|window| quota_row(window, remaining))
                .collect(),
            failed: failed_read.clone(),
        },
    }
}

#[cfg(test)]
#[path = "usage_tests.rs"]
mod tests;
