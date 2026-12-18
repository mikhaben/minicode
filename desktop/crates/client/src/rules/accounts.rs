mod actions;
mod limits;
#[cfg(test)]
mod login_view_tests;
mod notices;
mod paths;
mod rotation;
#[cfg(test)]
mod usage_state_tests;

pub use actions::*;
pub use limits::*;
pub use notices::*;
pub use paths::*;
pub use rotation::*;

use std::collections::{BTreeMap, HashMap};

use jiff::tz::TimeZone;
use minicode_protocol::HarnessId;
use minicode_protocol::accounts::{
    AccountIdentity, AccountKind, AccountProvider, AccountRotationState, AccountRotationView,
    AccountStatus, AccountView, AccountsSnapshot, CredentialManagerView, LimitWindow, ManagerState,
    PlaceLogin, PlaceUnavailable, ResetOutcome, SignInFlow, SignInProgress, SignInState,
    UsageFailureReason, UsageReport, UsageReset, UsageSource,
};
use minicode_protocol::providers::{FolderInspection, FolderProblem, ProviderBinary};
use serde::{Deserialize, Serialize};

use super::labels::harness_title;
use super::time::{
    AgoStyle, ClockFormat, DateText, format_ago, format_clock, format_date, format_day_time,
    local_day,
};
use minicode_kernel::{js_space, js_trim};

pub const CLAUDE_TOKEN_PREFIX: &str = "sk-ant-oat";
pub const CODEX_TOKEN_PREFIX: &str = "at-";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LoginProvider {
    Claude,
    Codex,
    Opencode,
    Antigravity,
}

impl LoginProvider {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Opencode => "opencode",
            Self::Antigravity => "antigravity",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::Opencode => "OpenCode",
            Self::Antigravity => "Antigravity",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Codex => "Codex",
            Self::Opencode => "OpenCode",
            Self::Antigravity => "Google",
        }
    }

    pub fn account_provider(self) -> AccountProvider {
        match self {
            Self::Claude => AccountProvider::Claude,
            Self::Codex => AccountProvider::Codex,
            Self::Opencode => AccountProvider::Opencode,
            Self::Antigravity => AccountProvider::Antigravity,
        }
    }

    pub fn secret_rule(self) -> (&'static str, Option<&'static str>) {
        match self {
            Self::Claude => ("setup token", Some(CLAUDE_TOKEN_PREFIX)),
            Self::Codex => ("setup token", Some(CODEX_TOKEN_PREFIX)),
            Self::Opencode | Self::Antigravity => ("API key", None),
        }
    }
}

pub fn harness_title_text(harness: &str) -> String {
    harness_title(&HarnessId::new(harness)).map_or_else(|| harness.to_owned(), str::to_owned)
}

pub fn normalize_token(value: &str) -> String {
    value.chars().filter(|c| !js_space(*c)).collect()
}

pub fn sign_in_flow(local: bool, provider: LoginProvider) -> SignInFlow {
    if local {
        SignInFlow::Loopback
    } else if provider == LoginProvider::Codex {
        SignInFlow::Device
    } else {
        SignInFlow::Code
    }
}

pub fn sign_in_finishing(state: SignInState) -> bool {
    matches!(state, SignInState::Exchanging | SignInState::Adopting)
}

pub fn sign_in_ended(state: SignInState) -> bool {
    matches!(
        state,
        SignInState::Succeeded
            | SignInState::Failed
            | SignInState::Cancelled
            | SignInState::Expired
    )
}

pub fn sign_in_not_activated(progress: &SignInProgress) -> Option<String> {
    if progress.state != SignInState::Succeeded {
        return None;
    }
    let message = progress.error.as_deref()?;
    Some(format!("Signed in, but not activated: {message}"))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginPlace {
    pub id: String,
    pub path: String,
    pub harness: HarnessId,
    pub spawnable: bool,
    pub live_sessions: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<PlaceUnavailable>,
    #[serde(default)]
    pub login: Option<PlaceLogin>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LoginKind {
    Oauth,
    Token,
    ApiKey,
    Key,
    Unknown,
}

impl LoginKind {
    pub fn auth_label(self) -> &'static str {
        match self {
            Self::Oauth => "Browser login",
            Self::Token => "Setup token",
            Self::ApiKey | Self::Key => "API key",
            Self::Unknown => "Login",
        }
    }

    fn of(kind: AccountKind) -> Self {
        match kind {
            AccountKind::Oauth => Self::Oauth,
            AccountKind::Token => Self::Token,
            AccountKind::Key => Self::ApiKey,
            AccountKind::Unknown => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FailedRead {
    pub error: String,
    pub read_at: Option<i64>,
    pub retry_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum LoginUsage {
    Reading,
    Unavailable {
        message: String,
    },
    Blocked {
        message: String,
        reason: UsageFailureReason,
    },
    #[serde(rename_all = "camelCase")]
    Windows {
        windows: Vec<LimitWindow>,
        failed_read: Option<FailedRead>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginView {
    pub id: String,
    pub place_ids: Vec<String>,
    pub status: AccountStatus,
    pub kind: LoginKind,
    pub identity: Option<AccountIdentity>,
    pub label: Option<String>,
    pub expires_at: Option<i64>,
    pub key_hint: Option<String>,
    pub usage: LoginUsage,
    pub resets: Vec<UsageReset>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderLogins {
    pub provider: LoginProvider,
    pub places: Vec<LoginPlace>,
    pub logins: Vec<LoginView>,
}

pub fn account_label_key(account_id: &str) -> String {
    format!("account:{account_id}")
}

pub fn login_display_name(
    label: Option<&str>,
    identity: Option<&AccountIdentity>,
    kind: LoginKind,
    provider: &str,
) -> String {
    if let Some(label) = label.filter(|label| !label.is_empty()) {
        return label.to_owned();
    }
    if let Some(name) = identity
        .and_then(|identity| identity.name.as_deref())
        .filter(|name| !name.is_empty())
    {
        return name.to_owned();
    }
    if let Some(email) = identity
        .and_then(|identity| identity.email.as_deref())
        .filter(|email| !email.is_empty())
    {
        return email.to_owned();
    }
    let title = harness_title(&HarnessId::new(provider)).unwrap_or("");
    match kind {
        LoginKind::ApiKey if provider == "antigravity" => "Gemini API key".to_owned(),
        LoginKind::ApiKey => "OpenCode Go".to_owned(),
        LoginKind::Token => format!("{title} token"),
        _ => format!("{title} login"),
    }
}

impl LoginView {
    pub fn display_name(&self, provider: &str) -> String {
        login_display_name(
            self.label.as_deref(),
            self.identity.as_ref(),
            self.kind,
            provider,
        )
    }
}

pub fn login_subline(
    label: Option<&str>,
    identity: Option<&AccountIdentity>,
    kind: LoginKind,
    provider: &str,
) -> Option<String> {
    let email = identity
        .and_then(|identity| identity.email.clone())
        .filter(|email| !email.is_empty())?;
    (email != login_display_name(label, identity, kind, provider)).then_some(email)
}

pub fn places_behind_token(
    login_id: &str,
    place_ids: &[String],
    places: &[LoginPlace],
) -> Vec<String> {
    place_ids
        .iter()
        .filter(|id| {
            places
                .iter()
                .find(|place| place.id == **id)
                .and_then(|place| place.login.as_ref())
                .is_some_and(|held| held.account_id != login_id)
        })
        .cloned()
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlaceAction {
    Activate,
    Move,
    Park,
}

pub fn keeps_running(
    provider: LoginProvider,
    action: PlaceAction,
    login: &LoginView,
    place: &LoginPlace,
) -> bool {
    if provider != LoginProvider::Claude {
        return false;
    }
    match action {
        PlaceAction::Park => place
            .login
            .as_ref()
            .is_some_and(|login| login.kind == AccountKind::Token),
        PlaceAction::Move => false,
        PlaceAction::Activate => {
            login.kind == LoginKind::Token
                || places_behind_token(&login.id, &login.place_ids, std::slice::from_ref(place))
                    .contains(&place.id)
        }
    }
}

pub fn refresh_unresolved(status: AccountStatus) -> bool {
    matches!(status, AccountStatus::Uncertain | AccountStatus::Reconnect)
}

pub fn login_problem(
    status: AccountStatus,
    expires_at: Option<i64>,
    now: i64,
) -> Option<&'static str> {
    if status == AccountStatus::Uncertain {
        return Some("Refresh unconfirmed");
    }
    if status == AccountStatus::Reconnect {
        return Some("Sign in again");
    }
    if expires_at.is_some_and(|at| at <= now) {
        return Some("Token expired");
    }
    None
}

pub fn sessions_stopped(
    action: PlaceAction,
    login_place_ids: &[String],
    place_id: &str,
    places: &[LoginPlace],
) -> u32 {
    let count = |id: &str| {
        places
            .iter()
            .find(|place| place.id == id)
            .map_or(0, |place| place.live_sessions)
    };
    if action != PlaceAction::Move {
        return count(place_id);
    }
    count(place_id) + login_place_ids.iter().map(|id| count(id)).sum::<u32>()
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        let mut out: String = first.to_uppercase().collect();
        out.push_str(chars.as_str());
        out
    })
}

fn collapse_runs(text: &str, is_separator: impl Fn(char) -> bool, with: char) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_run = false;
    for c in text.chars() {
        if is_separator(c) {
            if !in_run {
                out.push(with);
            }
            in_run = true;
        } else {
            out.push(c);
            in_run = false;
        }
    }
    out
}

pub fn plan_label(plan: Option<&str>) -> Option<String> {
    let text = js_trim(plan?);
    if text.is_empty() {
        return None;
    }
    let lowered = collapse_runs(&text.to_lowercase(), |c| js_space(c) || c == '-', '_');
    let key = lowered.strip_prefix("default_").unwrap_or(&lowered);
    let key = key.strip_prefix("claude_").unwrap_or(key);
    match key {
        "max_20x" => return Some("Ultra".to_owned()),
        "max_5x" => return Some("Max".to_owned()),
        _ => {}
    }
    let words = if text.contains('_') {
        js_trim(&collapse_runs(key, |c| c == '_', ' ')).to_owned()
    } else {
        text.to_owned()
    };
    (!words.is_empty()).then(|| capitalize(&words))
}

pub fn login_identity_line(login: &LoginView, provider: &str) -> String {
    let name = login.display_name(provider);
    let identity = login.identity.as_ref();
    if let Some(email) = identity
        .and_then(|identity| identity.email.as_deref())
        .filter(|email| !email.is_empty() && *email != name)
    {
        return email.to_owned();
    }
    if let Some(actual) = identity
        .and_then(|identity| identity.name.as_deref())
        .filter(|actual| !actual.is_empty() && *actual != name)
    {
        return actual.to_owned();
    }
    login.kind.auth_label().to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginStateBadge {
    pub key: String,
    pub label: String,
    pub harness: Option<HarnessId>,
    pub behind_token: bool,
}

pub fn is_parked(place_ids: &[String]) -> bool {
    place_ids.is_empty()
}

pub fn login_state_badges(
    login_id: &str,
    place_ids: &[String],
    places: &[LoginPlace],
) -> Vec<LoginStateBadge> {
    if is_parked(place_ids) {
        return vec![LoginStateBadge {
            key: "parked".to_owned(),
            label: "Parked".to_owned(),
            harness: None,
            behind_token: false,
        }];
    }
    let behind = places_behind_token(login_id, place_ids, places);
    places
        .iter()
        .filter(|place| place_ids.contains(&place.id))
        .map(|place| {
            let behind_token = behind.contains(&place.id);
            LoginStateBadge {
                key: place.id.clone(),
                label: if behind_token {
                    format!("{} · behind token", place.harness.as_str())
                } else {
                    place.harness.as_str().to_owned()
                },
                harness: Some(place.harness),
                behind_token,
            }
        })
        .collect()
}

pub fn login_details(login: &LoginView, now: i64, tz: &TimeZone, text: &dyn DateText) -> String {
    let identity = login.identity.as_ref();
    let email = identity.and_then(|identity| identity.email.as_deref());
    let email_organization = format!("{}'s Organization", email.unwrap_or("undefined"));
    let organization = identity
        .and_then(|identity| identity.organization.as_deref())
        .filter(|organization| {
            !organization.is_empty()
                && *organization != "Personal"
                && *organization != email_organization
        });
    let expiry = login
        .expires_at
        .filter(|_| login.kind == LoginKind::Token)
        .map(|at| {
            format!(
                "{} {}",
                if at <= now { "Expired" } else { "Expires" },
                format_date(at, now, tz, text)
            )
        });
    let key = login
        .key_hint
        .as_deref()
        .filter(|hint| !hint.is_empty())
        .map(|hint| format!("Key {hint}"));
    [organization.map(str::to_owned), expiry, key]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

pub fn order_logins(logins: &[LoginView]) -> Vec<LoginView> {
    let (active, parked): (Vec<&LoginView>, Vec<&LoginView>) = logins
        .iter()
        .partition(|login| !is_parked(&login.place_ids));
    active.into_iter().chain(parked).cloned().collect()
}

pub fn meter_title(
    resets_at: Option<i64>,
    now: i64,
    clock: ClockFormat,
    tz: &TimeZone,
    text: &dyn DateText,
) -> String {
    match resets_at {
        None => "Starts with the next request".to_owned(),
        Some(at) => format!("Resets {}", format_day_time(at, now, clock, tz, text)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CredentialsTone {
    Plain,
    Warn,
    Busy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CredentialsState {
    pub managed: bool,
    pub note: Option<String>,
    pub tone: CredentialsTone,
}

pub fn credentials_state(manager: &CredentialManagerView) -> CredentialsState {
    match manager.status {
        ManagerState::Managing => CredentialsState {
            managed: true,
            note: None,
            tone: CredentialsTone::Plain,
        },
        ManagerState::Initializing => CredentialsState {
            managed: false,
            note: Some("Taking over logins…".to_owned()),
            tone: CredentialsTone::Busy,
        },
        ManagerState::ManagedElsewhere => {
            let holder = manager
                .namespace
                .as_deref()
                .filter(|namespace| !namespace.is_empty())
                .map_or_else(
                    || "Another daemon".to_owned(),
                    |namespace| format!("The {namespace} daemon"),
                );
            let pid = manager
                .pid
                .map(|pid| format!(" (pid {pid})"))
                .unwrap_or_default();
            CredentialsState {
                managed: false,
                note: Some(format!(
                    "{holder}{pid} manages logins, so they are read-only here."
                )),
                tone: CredentialsTone::Warn,
            }
        }
        _ => CredentialsState {
            managed: false,
            note: None,
            tone: CredentialsTone::Plain,
        },
    }
}

pub fn secret_problem(provider: LoginProvider, value: &str) -> Option<String> {
    let (noun, prefix) = provider.secret_rule();
    let prefix = prefix?;
    let secret = normalize_token(value);
    if secret.encode_utf16().count() < prefix.len() || secret.starts_with(prefix) {
        return None;
    }
    Some(format!(
        "This is not a {} {noun}. It starts with {prefix}.",
        provider.title()
    ))
}

pub fn secret_ready(provider: LoginProvider, value: &str) -> bool {
    let (_, prefix) = provider.secret_rule();
    let secret = normalize_token(value);
    match prefix {
        Some(prefix) => secret.encode_utf16().count() > prefix.len() && secret.starts_with(prefix),
        None => !secret.is_empty(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "camelCase")]
pub enum UsageSlot {
    #[serde(rename_all = "camelCase")]
    Place {
        place_id: String,
    },
    Pool,
}

pub fn usage_slot(account_id: &str, place_ids: &[String], places: &[LoginPlace]) -> UsageSlot {
    place_ids
        .iter()
        .find(|id| {
            places.iter().any(|place| {
                place.id == **id
                    && place.spawnable
                    && place
                        .login
                        .as_ref()
                        .is_some_and(|login| login.account_id == account_id)
            })
        })
        .map_or(UsageSlot::Pool, |place_id| UsageSlot::Place {
            place_id: place_id.clone(),
        })
}

pub fn login_usage_source(
    provider: LoginProvider,
    account_id: &str,
    slot: &UsageSlot,
) -> UsageSource {
    match (provider, slot) {
        (LoginProvider::Opencode, _) => UsageSource::OpencodeGo,
        (_, UsageSlot::Place { place_id }) => UsageSource::Place {
            provider: provider.account_provider(),
            place_id: place_id.clone(),
        },
        (_, UsageSlot::Pool) => UsageSource::Pool {
            provider: provider.account_provider(),
            account_id: account_id.to_owned(),
        },
    }
}

fn provider_key(provider: AccountProvider) -> &'static str {
    match provider {
        AccountProvider::Claude => "claude",
        AccountProvider::Codex => "codex",
        AccountProvider::Opencode => "opencode",
        AccountProvider::Antigravity => "antigravity",
        AccountProvider::Unknown => "unknown",
    }
}

pub fn usage_source_key(source: &UsageSource) -> String {
    match source {
        UsageSource::Place { provider, place_id } => {
            format!("{}:{place_id}", provider_key(*provider))
        }
        UsageSource::Pool {
            provider,
            account_id,
        } => format!("{}:pool:{account_id}", provider_key(*provider)),
        UsageSource::Pi { provider } => format!(
            "pi:{}",
            serde_json::to_value(provider)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_default()
        ),
        UsageSource::OpencodeGo => "opencodeGo".to_owned(),
        UsageSource::Unknown => "unknown".to_owned(),
    }
}

pub fn window_key(window: &LimitWindow) -> String {
    let kind = serde_json::to_value(window.kind)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default();
    format!("{kind}:{}", window.model.as_deref().unwrap_or(""))
}

pub fn login_usage(report: Option<&UsageReport>) -> LoginUsage {
    let Some(report) = report else {
        return LoginUsage::Reading;
    };
    let failure = report.failure.as_ref();
    if let Some(failure) = failure.filter(|failure| blocks_account(failure.reason)) {
        return LoginUsage::Blocked {
            message: failure.message.clone(),
            reason: failure.reason,
        };
    }
    let message = failure.map_or_else(
        || "Usage unavailable".to_owned(),
        |failure| failure.message.clone(),
    );
    if !report.windows.is_empty() {
        return LoginUsage::Windows {
            windows: report.windows.clone(),
            failed_read: failure.map(|_| FailedRead {
                error: message,
                read_at: report.fetched_at,
                retry_at: report.retry_at,
            }),
        };
    }
    LoginUsage::Unavailable { message }
}

pub fn next_reset(resets: &[UsageReset]) -> Option<&UsageReset> {
    resets
        .iter()
        .enumerate()
        .filter(|(_, reset)| reset.unavailable.is_none())
        .min_by_key(|(index, reset)| (reset.expires_at.unwrap_or(i64::MAX), *index))
        .map(|(_, reset)| reset)
}

pub fn reset_place<'a>(place_ids: &'a [String], places: &[LoginPlace]) -> Option<&'a str> {
    place_ids
        .iter()
        .find(|id| {
            places.iter().any(|place| {
                place.id == **id
                    && place.spawnable
                    && matches!(place.harness.as_str(), "codex" | "claude" | "antigravity")
            })
        })
        .map(String::as_str)
}

pub fn can_use_reset(place_ids: &[String], resets: &[UsageReset], places: &[LoginPlace]) -> bool {
    next_reset(resets).is_some() && reset_place(place_ids, places).is_some()
}

pub fn held_reset_reason<'a>(
    place_ids: &[String],
    resets: &'a [UsageReset],
    places: &[LoginPlace],
) -> Option<&'a str> {
    if next_reset(resets).is_some() || reset_place(place_ids, places).is_none() {
        return None;
    }
    resets
        .iter()
        .filter(|reset| reset.unavailable.is_some())
        .min_by_key(|reset| reset.expires_at.unwrap_or(i64::MAX))
        .and_then(|reset| reset.unavailable.as_deref())
}

pub fn reset_time(
    at: i64,
    now: i64,
    clock: ClockFormat,
    tz: &TimeZone,
    text: &dyn DateText,
) -> String {
    format!(
        "{}, {}",
        format_date(at, now, tz, text),
        format_clock(at, clock, tz, text)
    )
}

pub fn meter_footer(
    resets_at: Option<i64>,
    now: i64,
    clock: ClockFormat,
    tz: &TimeZone,
    text: &dyn DateText,
) -> String {
    let Some(resets_at) = resets_at else {
        return "Not started".to_owned();
    };
    let at = reset_time(resets_at, now, clock, tz, text);
    if resets_at <= now {
        return format!("Reset · {at}");
    }
    format!("{} · {at}", format_reset_duration(resets_at - now))
}

pub fn failed_read_text(read: &FailedRead, now: i64, tz: &TimeZone, text: &dyn DateText) -> String {
    let head = match read.read_at {
        Some(at) => format!(
            "Usage from {}: {}.",
            format_ago(at, now, AgoStyle::Compact, tz, text),
            read.error
        ),
        None => format!("Usage could not be read: {}.", read.error),
    };
    match read.retry_at.filter(|at| *at > now) {
        Some(at) => format!("{head} Retrying in {}.", format_reset_duration(at - now)),
        None => head,
    }
}

pub const STALE_READ_AFTER_MS: i64 = 5 * 60 * 60_000;

pub fn is_stale_read(read: &FailedRead, now: i64) -> bool {
    read.read_at
        .is_some_and(|at| now.saturating_sub(at) >= STALE_READ_AFTER_MS)
}

pub fn stale_read_text(
    read: &FailedRead,
    now: i64,
    clock: ClockFormat,
    tz: &TimeZone,
    text: &dyn DateText,
) -> String {
    let since = read
        .read_at
        .map(|at| format!(" since {}", day_time_text(at, now, clock, tz, text)))
        .unwrap_or_default();
    let head = format!("Usage could not be read{since}: {}.", read.error);
    match read.retry_at.filter(|at| *at > now) {
        Some(at) => format!("{head} Retrying in {}.", format_reset_duration(at - now)),
        None => head,
    }
}

pub fn blocks_account(reason: UsageFailureReason) -> bool {
    matches!(
        reason,
        UsageFailureReason::SubscriptionPaused
            | UsageFailureReason::CreditsExhausted
            | UsageFailureReason::NoSubscription
            | UsageFailureReason::AccountRestricted
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct AccountAction {
    pub label: &'static str,
    pub url: &'static str,
}

pub fn account_action(provider: &str, reason: UsageFailureReason) -> Option<AccountAction> {
    let (label, url) = match (provider, reason) {
        (
            "claude",
            UsageFailureReason::SubscriptionPaused | UsageFailureReason::CreditsExhausted,
        ) => ("Open billing", "https://claude.ai/settings/billing"),
        ("codex", UsageFailureReason::CreditsExhausted) => {
            ("Add credits", "https://chatgpt.com/settings/usage")
        }
        ("codex", UsageFailureReason::NoSubscription) => {
            ("See plans", "https://chatgpt.com/explore/plus")
        }
        ("opencode", UsageFailureReason::CreditsExhausted) => {
            ("Open billing", "https://opencode.ai/console")
        }
        ("opencode", UsageFailureReason::NoSubscription) => ("See plans", "https://opencode.ai/go"),
        _ => return None,
    };
    Some(AccountAction { label, url })
}

pub fn day_time_text(
    at: i64,
    now: i64,
    clock: ClockFormat,
    tz: &TimeZone,
    text: &dyn DateText,
) -> String {
    if local_day(at, tz) == local_day(now, tz) {
        format_clock(at, clock, tz, text)
    } else {
        format_day_time(at, now, clock, tz, text)
    }
}

pub fn tightest_window(windows: &[LimitWindow]) -> Option<&LimitWindow> {
    windows.iter().fold(
        None,
        |tightest: Option<&LimitWindow>, window| match tightest {
            Some(tightest) if window.used_percent <= tightest.used_percent => Some(tightest),
            _ => Some(window),
        },
    )
}

pub fn provider_logins_view(
    provider: LoginProvider,
    snapshot: Option<&AccountsSnapshot>,
    usage: &HashMap<String, UsageReport>,
    labels: &BTreeMap<String, String>,
) -> ProviderLogins {
    let Some(snapshot) = snapshot else {
        return ProviderLogins {
            provider,
            places: Vec::new(),
            logins: Vec::new(),
        };
    };
    let places: Vec<LoginPlace> = snapshot
        .places
        .iter()
        .map(|place| LoginPlace {
            id: place.id.clone(),
            path: place.path.clone(),
            harness: place.harness,
            spawnable: place.spawnable,
            live_sessions: place.live_sessions,
            unavailable: place.unavailable.clone(),
            login: place.login.clone(),
        })
        .collect();
    let logins = snapshot
        .accounts
        .iter()
        .map(|account| {
            login_view(
                provider,
                account,
                &snapshot.accounts,
                &places,
                usage,
                labels,
            )
        })
        .collect();
    ProviderLogins {
        provider,
        places,
        logins,
    }
}

fn read_for_another_login(
    report: &UsageReport,
    account: &AccountView,
    accounts: &[AccountView],
) -> bool {
    report.identity_key.as_deref().is_some_and(|read_for| {
        read_for != account.identity_key
            && accounts.iter().any(|other| other.identity_key == read_for)
    })
}

fn login_view(
    provider: LoginProvider,
    account: &AccountView,
    accounts: &[AccountView],
    places: &[LoginPlace],
    usage: &HashMap<String, UsageReport>,
    labels: &BTreeMap<String, String>,
) -> LoginView {
    let slot = usage_slot(&account.id, &account.place_ids, places);
    let report = usage
        .get(&usage_source_key(&login_usage_source(
            provider,
            &account.id,
            &slot,
        )))
        .filter(|report| !read_for_another_login(report, account, accounts));
    LoginView {
        id: account.id.clone(),
        place_ids: account.place_ids.clone(),
        status: account.status,
        kind: LoginKind::of(account.kind),
        identity: account.identity.clone(),
        label: labels
            .get(&account_label_key(&account.id))
            .map(|label| js_trim(label).to_owned())
            .filter(|label| !label.is_empty()),
        expires_at: account.expires_at,
        key_hint: account.key_hint.clone(),
        usage: login_usage(report),
        resets: report
            .map(|report| report.resets.clone())
            .unwrap_or_default(),
    }
}
