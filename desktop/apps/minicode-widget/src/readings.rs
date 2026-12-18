use std::fmt;
use std::str::FromStr;

use minicode_app_client::accounts::login_provider;
use minicode_app_client::rules::accounts::{
    self as rules, FailedRead, LoginProvider, LoginUsage, LoginView, ProviderLogins, UsageSlot,
};
use minicode_protocol::accounts::{AccountProvider, AccountStatus, LimitWindow, UsageReset};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RingKey {
    pub provider: LoginProvider,
    pub account_id: String,
}

impl fmt::Display for RingKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.provider.as_str(), self.account_id)
    }
}

impl FromStr for RingKey {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (provider, account_id) = value
            .split_once(':')
            .ok_or_else(|| format!("ring key {value} has no provider"))?;
        let provider = [
            LoginProvider::Claude,
            LoginProvider::Codex,
            LoginProvider::Opencode,
            LoginProvider::Antigravity,
        ]
        .into_iter()
        .find(|known| known.as_str() == provider)
        .ok_or_else(|| format!("ring key {value} names no Minicode provider"))?;
        if account_id.is_empty() {
            return Err(format!("ring key {value} has no account"));
        }
        Ok(Self {
            provider,
            account_id: account_id.to_owned(),
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Meter {
    pub id: String,
    pub label: String,
    pub used: f64,
    pub window_minutes: u64,
    pub resets_at: Option<i64>,
    pub model_cap: bool,
}

impl Meter {
    fn of(window: &LimitWindow) -> Self {
        Self {
            id: rules::window_key(window),
            label: window.label.clone(),
            used: rules::clamp_used_percent(window.used_percent),
            window_minutes: window.window_minutes,
            resets_at: window.resets_at,
            model_cap: window.model.is_some(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ReadState {
    Reading,
    Live,
    Failed(FailedRead),
    Stale(FailedRead),
    Unavailable(String),
    Blocked(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub key: RingKey,
    pub name: String,
    pub email: Option<String>,
    pub plan: Option<String>,
    pub places: Vec<String>,
    pub active: bool,
    pub meters: Vec<Meter>,
    pub state: ReadState,
    pub resets: Vec<UsageReset>,
    pub held_reset: Option<String>,
    pub needs_sign_in: bool,
    pub connected: bool,
}

impl Reading {
    pub fn stale(&self) -> bool {
        !self.connected || self.needs_sign_in || matches!(self.state, ReadState::Stale(_))
    }

    pub fn inactive(&self) -> bool {
        self.needs_sign_in
            || matches!(
                self.state,
                ReadState::Stale(_) | ReadState::Unavailable(_) | ReadState::Blocked(_)
            )
    }

    pub fn primary(&self) -> Option<&Meter> {
        let period = |meter: &Meter| match meter.window_minutes {
            0 => u64::MAX,
            minutes => minutes,
        };
        self.meters
            .iter()
            .filter(|meter| !meter.model_cap)
            .min_by(|left, right| {
                period(left)
                    .cmp(&period(right))
                    .then(right.used.total_cmp(&left.used))
            })
            .or_else(|| self.meters.first())
    }

    pub fn meter(&self, id: &str) -> Option<&Meter> {
        self.meters.iter().find(|meter| meter.id == id)
    }

    pub fn most_used(&self) -> Option<&Meter> {
        self.meters
            .iter()
            .fold(None, |most: Option<&Meter>, meter| match most {
                Some(most) if meter.used <= most.used => Some(most),
                _ => Some(meter),
            })
    }
}

pub fn collect(view: &ProviderLogins, now: i64, connected: bool) -> Vec<Reading> {
    let provider = view.provider;
    rules::order_logins(&view.logins)
        .iter()
        .map(|login| reading(provider, login, view, now, connected))
        .collect()
}

fn reading(
    provider: LoginProvider,
    login: &LoginView,
    view: &ProviderLogins,
    now: i64,
    connected: bool,
) -> Reading {
    let key = provider.as_str();
    let (meters, state) = match &login.usage {
        LoginUsage::Reading => (Vec::new(), ReadState::Reading),
        LoginUsage::Unavailable { message } => {
            (Vec::new(), ReadState::Unavailable(message.clone()))
        }
        LoginUsage::Blocked { message, .. } => (Vec::new(), ReadState::Blocked(message.clone())),
        LoginUsage::Windows {
            windows,
            failed_read,
        } => (
            windows.iter().map(Meter::of).collect(),
            match failed_read {
                Some(failed) if rules::is_stale_read(failed, now) => {
                    ReadState::Stale(failed.clone())
                }
                Some(failed) => ReadState::Failed(failed.clone()),
                None => ReadState::Live,
            },
        ),
    };
    let places = rules::login_state_badges(&login.id, &login.place_ids, &view.places)
        .into_iter()
        .map(|badge| match badge.harness {
            Some(harness) => rules::harness_title_text(harness.as_str()),
            None => badge.label,
        })
        .collect();
    Reading {
        key: RingKey {
            provider,
            account_id: login.id.clone(),
        },
        name: login.display_name(key),
        email: login
            .identity
            .as_ref()
            .and_then(|identity| identity.email.clone())
            .filter(|email| !email.is_empty() && *email != login.display_name(key)),
        plan: rules::plan_label(
            login
                .identity
                .as_ref()
                .and_then(|identity| identity.plan.as_deref()),
        ),
        places,
        active: matches!(
            rules::usage_slot(&login.id, &login.place_ids, &view.places),
            UsageSlot::Place { .. }
        ),
        meters,
        state,
        resets: login.resets.clone(),
        held_reset: rules::held_reset_reason(&login.place_ids, &login.resets, &view.places)
            .map(str::to_owned),
        needs_sign_in: login.status == AccountStatus::Reconnect,
        connected,
    }
}

pub fn providers() -> Vec<AccountProvider> {
    minicode_app_client::accounts::POOL_PROVIDERS
        .into_iter()
        .filter(|provider| login_provider(*provider).is_some())
        .collect()
}

#[cfg(test)]
#[path = "readings_tests.rs"]
mod tests;
