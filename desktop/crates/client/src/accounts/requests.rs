use std::collections::BTreeMap;

use minicode_kernel::js_trim;
use minicode_protocol::accounts::{
    AccountProvider, AccountsActivateParams, AccountsMoveParams, AccountsParkParams,
    AccountsSnapshot, SignInFlow,
};

use super::calls::AccountCall;
use super::jobs::PlaceChange;
use crate::rules::accounts::{
    self as rules, ChangePreview, LoginProvider, LoginView, PickerRow, PlaceAction, ProviderLogins,
};

pub const LABEL_LIMIT: usize = 48;

pub fn label_problem(label: &str) -> Option<String> {
    let length = label.encode_utf16().count();
    (length > LABEL_LIMIT).then(|| {
        format!("Name is limited to {LABEL_LIMIT} characters; entered {length}. Shorten it.")
    })
}

pub fn saved_account_labels(
    current: &BTreeMap<String, String>,
    login_id: &str,
    name: &str,
) -> BTreeMap<String, String> {
    let mut labels = current.clone();
    let key = rules::account_label_key(login_id);
    let label = js_trim(name);
    if label.is_empty() {
        labels.remove(&key);
    } else {
        labels.insert(key, label.to_owned());
    }
    labels
}

pub fn sign_in_fallback(
    provider: LoginProvider,
    flow: SignInFlow,
    reason: Option<&str>,
) -> Option<SignInFlow> {
    (flow == SignInFlow::Loopback
        && (reason == Some("loopback_not_local")
            || provider == LoginProvider::Codex && reason == Some("port_in_use")))
    .then(|| rules::sign_in_flow(false, provider))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaceDraft {
    pub provider: AccountProvider,
    pub account: String,
    pub action: PlaceAction,
    pub from: String,
    pub to: String,
    pub keep: bool,
    pub force: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceProblem {
    LoginGone,
    NoDestination,
}

impl PlaceDraft {
    pub fn new(
        view: &ProviderLogins,
        login: &LoginView,
        action: PlaceAction,
        snapshot: Option<&AccountsSnapshot>,
    ) -> Self {
        let rows = rules::account_picker_rows(view, login, action, snapshot);
        let to = rows
            .first()
            .filter(|_| rows.len() == 1)
            .map(|row| row.place.id.clone())
            .unwrap_or_default();
        Self {
            provider: view.provider.account_provider(),
            account: login.id.clone(),
            action,
            from: login.place_ids.first().cloned().unwrap_or_default(),
            to,
            keep: false,
            force: false,
        }
    }

    pub fn park(provider: AccountProvider, login: &LoginView, place_id: &str) -> Self {
        Self {
            provider,
            account: login.id.clone(),
            action: PlaceAction::Park,
            from: place_id.to_owned(),
            to: place_id.to_owned(),
            keep: false,
            force: false,
        }
    }

    pub fn login<'a>(&self, view: &'a ProviderLogins) -> Option<&'a LoginView> {
        view.logins.iter().find(|login| login.id == self.account)
    }

    pub fn rows(
        &self,
        view: &ProviderLogins,
        snapshot: Option<&AccountsSnapshot>,
    ) -> Vec<PickerRow> {
        self.login(view)
            .map(|login| rules::account_picker_rows(view, login, self.action, snapshot))
            .unwrap_or_default()
    }

    pub fn preview(&self, view: &ProviderLogins) -> Option<ChangePreview> {
        let login = self.login(view)?;
        Some(rules::account_change_preview(
            view,
            login,
            &self.to,
            self.action,
            self.keep,
        ))
    }

    pub fn choose(&mut self, to: &str) {
        if self.to != to {
            self.to = to.to_owned();
            self.keep = false;
        }
    }

    pub fn forced(self) -> Self {
        Self {
            force: true,
            keep: false,
            ..self
        }
    }

    fn behind_another_login(&self, login: &LoginView, snapshot: Option<&AccountsSnapshot>) -> bool {
        self.action == PlaceAction::Activate
            && login.place_ids.contains(&self.to)
            && snapshot
                .and_then(|snapshot| snapshot.places.iter().find(|place| place.id == self.to))
                .and_then(|place| place.login.as_ref())
                .is_some_and(|active| active.account_id != self.account)
    }

    pub fn prepare(
        &self,
        view: &ProviderLogins,
        snapshot: Option<&AccountsSnapshot>,
    ) -> Result<(AccountCall, PlaceChange), PlaceProblem> {
        let login = self.login(view).ok_or(PlaceProblem::LoginGone)?;
        if !self.behind_another_login(login, snapshot)
            && !rules::account_picker_rows(view, login, self.action, snapshot)
                .iter()
                .any(|row| row.place.id == self.to)
        {
            return Err(PlaceProblem::NoDestination);
        }
        let preview = rules::account_change_preview(view, login, &self.to, self.action, self.keep);
        let keep_running = self.keep && preview.can_keep_running;
        let force = self.force || preview.sessions > 0 && !keep_running;
        let harness = view
            .places
            .iter()
            .find(|place| place.id == self.to)
            .map_or_else(
                || self.to.clone(),
                |place| place.harness.as_str().to_owned(),
            );
        let change = PlaceChange {
            action: self.action,
            place_id: self.to.clone(),
            progress: rules::place_change_progress(self.action, &harness),
        };
        let call = match self.action {
            PlaceAction::Activate => AccountCall::Activate(AccountsActivateParams {
                provider: self.provider,
                account_id: self.account.clone(),
                place_id: self.to.clone(),
                force,
                keep_running,
            }),
            PlaceAction::Park => AccountCall::Park(AccountsParkParams {
                provider: self.provider,
                place_id: self.to.clone(),
                force,
                keep_running,
            }),
            PlaceAction::Move => AccountCall::Move(AccountsMoveParams {
                provider: self.provider,
                from_place_id: self.from.clone(),
                to_place_id: self.to.clone(),
                force,
            }),
        };
        Ok((call, change))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResetIntent {
    pub provider: AccountProvider,
    pub account: String,
    pub place_id: String,
    pub credit: String,
    pub identity: String,
    pub key: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetProblem {
    NoIdentity,
    NoPlace,
}

pub struct ResetRequest<'a> {
    pub provider: AccountProvider,
    pub account: &'a str,
    pub place_id: Option<&'a str>,
    pub credit: &'a str,
    pub identity: Option<&'a str>,
    pub key: String,
}

pub fn reset_intent(request: ResetRequest<'_>) -> Result<ResetIntent, ResetProblem> {
    let identity = request.identity.ok_or(ResetProblem::NoIdentity)?;
    let place_id = request.place_id.ok_or(ResetProblem::NoPlace)?;
    Ok(ResetIntent {
        provider: request.provider,
        account: request.account.to_owned(),
        place_id: place_id.to_owned(),
        credit: request.credit.to_owned(),
        identity: identity.to_owned(),
        key: request.key,
    })
}

#[cfg(test)]
#[path = "requests_tests.rs"]
mod tests;
