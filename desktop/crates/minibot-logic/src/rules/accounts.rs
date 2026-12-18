use minicode_app_client::rules::accounts::{
    LoginKind, LoginPlace, LoginProvider, LoginUsage, LoginView, PlaceAction, ProviderLogins,
    UsageTone, account_destinations, account_place_action, can_use_reset, harness_title_text,
    places_behind_token, refresh_unresolved, usage_tone,
};
use minicode_protocol::accounts::{AccountStatus, AccountsSnapshot};

pub const PARK_FIRST: &str = "Park it first";

pub fn forget_issue(login: &LoginView) -> Option<&'static str> {
    (!login.place_ids.is_empty()).then_some(PARK_FIRST)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountPlace<'v> {
    pub place: &'v LoginPlace,
    pub behind_token: bool,
}

pub fn account_places<'v>(view: &'v ProviderLogins, login: &LoginView) -> Vec<AccountPlace<'v>> {
    let behind = behind_token(view, login);
    view.places
        .iter()
        .filter(|place| login.place_ids.contains(&place.id))
        .map(|place| AccountPlace {
            place,
            behind_token: behind.contains(&place.id),
        })
        .collect()
}

fn behind_token(view: &ProviderLogins, login: &LoginView) -> Vec<String> {
    if login.kind == LoginKind::Oauth {
        places_behind_token(&login.id, &login.place_ids, &view.places)
    } else {
        Vec::new()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountPrimaryAction {
    Retry,
    SignIn,
    Activate,
    Move,
    Use { place_id: String, label: String },
    Switch { login_id: String, label: String },
}

impl AccountPrimaryAction {
    pub fn kind(&self) -> &'static str {
        match self {
            AccountPrimaryAction::Retry => "retry",
            AccountPrimaryAction::SignIn => "signin",
            AccountPrimaryAction::Activate => "activate",
            AccountPrimaryAction::Move => "move",
            AccountPrimaryAction::Use { .. } => "use",
            AccountPrimaryAction::Switch { .. } => "switch",
        }
    }

    pub fn label(&self) -> &str {
        match self {
            AccountPrimaryAction::Retry => "Try again",
            AccountPrimaryAction::SignIn => "Sign in again",
            AccountPrimaryAction::Activate => "Activate",
            AccountPrimaryAction::Move => "Move to…",
            AccountPrimaryAction::Use { label, .. }
            | AccountPrimaryAction::Switch { label, .. } => label,
        }
    }

    fn place_action(&self) -> Option<PlaceAction> {
        match self {
            AccountPrimaryAction::Activate => Some(PlaceAction::Activate),
            AccountPrimaryAction::Move => Some(PlaceAction::Move),
            _ => None,
        }
    }
}

fn unavailable(snapshot: Option<&AccountsSnapshot>, place_id: &str) -> bool {
    snapshot.is_some_and(|snapshot| {
        snapshot
            .places
            .iter()
            .find(|place| place.id == place_id)
            .is_some_and(|place| place.unavailable.is_some())
    })
}

fn healthy_windows(login: &LoginView) -> bool {
    matches!(&login.usage, LoginUsage::Windows { windows, failed_read: None }
        if !windows.is_empty() && windows.iter().all(|window| usage_tone(window.used_percent) != UsageTone::Danger))
}

fn stuck(login: &LoginView) -> bool {
    match &login.usage {
        LoginUsage::Blocked { .. } => true,
        LoginUsage::Windows { windows, .. } => {
            windows.iter().any(|window| window.used_percent >= 100.)
        }
        _ => false,
    }
}

pub fn account_primary_action(
    view: &ProviderLogins,
    login: &LoginView,
    failed: bool,
    snapshot: Option<&AccountsSnapshot>,
) -> Option<AccountPrimaryAction> {
    if failed {
        return Some(AccountPrimaryAction::Retry);
    }
    if refresh_unresolved(login.status)
        && login.kind == LoginKind::Oauth
        && view.provider != LoginProvider::Opencode
    {
        return Some(AccountPrimaryAction::SignIn);
    }
    if !behind_token(view, login).is_empty() {
        return account_places(view, login)
            .into_iter()
            .find(|item| item.behind_token && !unavailable(snapshot, &item.place.id))
            .map(|item| AccountPrimaryAction::Use {
                place_id: item.place.id.clone(),
                label: format!("Use in {}", harness_title_text(item.place.harness.as_str())),
            });
    }
    if let Some(first) = login
        .place_ids
        .first()
        .filter(|_| stuck(login) && login.kind == LoginKind::Oauth)
    {
        let next = view.logins.iter().find(|other| {
            other.id != login.id
                && other.place_ids.is_empty()
                && other.kind == LoginKind::Oauth
                && other.status == AccountStatus::Ok
                && healthy_windows(other)
                && account_destinations(view, other, snapshot)
                    .iter()
                    .any(|row| row.place.id == *first)
        });
        if let Some(next) = next {
            return Some(AccountPrimaryAction::Switch {
                login_id: next.id.clone(),
                label: format!("Switch to {}", next.display_name(view.provider.as_str())),
            });
        }
    }
    account_place_action(view, login, snapshot).and_then(|action| match action {
        PlaceAction::Activate => Some(AccountPrimaryAction::Activate),
        PlaceAction::Move => Some(AccountPrimaryAction::Move),
        PlaceAction::Park => None,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UseConfirmation {
    pub title: String,
    pub body: String,
}

pub fn account_use_confirmation(
    view: &ProviderLogins,
    login: &LoginView,
    place_id: &str,
) -> Option<UseConfirmation> {
    let place = view.places.iter().find(|place| place.id == place_id)?;
    let count = place.live_sessions.max(1);
    let where_ = harness_title_text(place.harness.as_str());
    let sessions = format!(
        "{count} running {}",
        if count == 1 { "session" } else { "sessions" }
    );
    Some(UseConfirmation {
        title: format!(
            "Activate {} in {where_}?",
            login.display_name(view.provider.as_str())
        ),
        body: format!(
            "{where_} has {sessions}. Kept running, they stay on the login they started with until their Claude process restarts. Stopped, each continues with its next message on the new login, and queued messages wait."
        ),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountMenuActions {
    pub primary: Option<AccountPrimaryAction>,
    pub place: Option<PlaceAction>,
    pub park: bool,
    pub reset: bool,
    pub sign_in: bool,
    pub token: bool,
    pub forget_issue: Option<&'static str>,
}

pub fn account_menu_actions(
    view: &ProviderLogins,
    login: &LoginView,
    failed: bool,
    snapshot: Option<&AccountsSnapshot>,
) -> AccountMenuActions {
    let primary = account_primary_action(view, login, failed, snapshot);
    let place = account_place_action(view, login, snapshot).filter(|place| {
        primary
            .as_ref()
            .and_then(AccountPrimaryAction::place_action)
            != Some(*place)
    });
    let sign_in = login.kind == LoginKind::Oauth
        && view.provider != LoginProvider::Opencode
        && !matches!(primary, Some(AccountPrimaryAction::SignIn));
    AccountMenuActions {
        park: account_places(view, login)
            .iter()
            .any(|item| !item.behind_token),
        reset: can_use_reset(&login.place_ids, &login.resets, &view.places),
        sign_in,
        token: matches!(login.kind, LoginKind::Token | LoginKind::ApiKey),
        forget_issue: forget_issue(login),
        primary,
        place,
    }
}
