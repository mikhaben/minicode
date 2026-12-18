use std::collections::{BTreeMap, HashMap, HashSet};

use minicode_protocol::accounts::{
    AccountProvider, AccountsSnapshot, SignInProgress, UsageReport, UsageResult, UsageSource,
};

use super::login_provider;
use crate::rules::account_store;
use crate::rules::accounts::{self as rules, LoginProvider, LoginView, ProviderLogins};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Feed {
    Accounts(AccountProvider),
    Labels,
    SignIn(AccountProvider),
    Usage(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeedProblem {
    Unavailable(String),
    Failed(String),
    Ended(String),
    UnknownResult,
}

impl FeedProblem {
    pub fn text(&self, ended: Option<&str>) -> String {
        match self {
            FeedProblem::Unavailable(error) | FeedProblem::Failed(error) => error.clone(),
            FeedProblem::Ended(reason) => ended.unwrap_or(reason).to_owned(),
            FeedProblem::UnknownResult => "This machine returned an unknown usage result.".into(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct AccountStore {
    pub snapshots: HashMap<AccountProvider, AccountsSnapshot>,
    pub labels: BTreeMap<String, String>,
    pub manage_credentials: bool,
    pub usage: HashMap<String, UsageReport>,
    pub sign_ins: HashMap<AccountProvider, SignInProgress>,
    pub sign_ins_read: HashSet<AccountProvider>,
    pub feed_problems: HashMap<Feed, FeedProblem>,
    pub now: i64,
}

impl AccountStore {
    pub fn receive_accounts(&mut self, provider: AccountProvider, snapshot: AccountsSnapshot) {
        self.feed_problems.remove(&Feed::Accounts(provider));
        self.snapshots.insert(provider, snapshot);
    }

    pub fn receive_settings(&mut self, labels: BTreeMap<String, String>, manage_credentials: bool) {
        self.feed_problems.remove(&Feed::Labels);
        self.labels = labels;
        self.manage_credentials = manage_credentials;
    }

    pub fn receive_usage(&mut self, key: &str, result: Option<UsageResult>) {
        let feed = Feed::Usage(key.to_owned());
        if matches!(result, Some(UsageResult::Unknown)) {
            self.feed_problems.insert(feed, FeedProblem::UnknownResult);
        } else {
            self.feed_problems.remove(&feed);
        }
        account_store::receive_usage(&mut self.usage, key.to_owned(), result);
    }

    pub fn receive_sign_in(&mut self, provider: AccountProvider, progress: Option<SignInProgress>) {
        self.feed_problems.remove(&Feed::SignIn(provider));
        self.sign_ins_read.insert(provider);
        account_store::receive_sign_in(&mut self.sign_ins, provider, progress);
    }

    pub fn feed_failed(&mut self, feed: Feed, problem: FeedProblem) {
        if let Feed::SignIn(provider) = &feed {
            self.sign_ins_read.remove(provider);
        }
        self.feed_problems.insert(feed, problem);
    }

    pub fn snapshot(&self, provider: AccountProvider) -> Option<&AccountsSnapshot> {
        self.snapshots.get(&provider)
    }

    pub fn view(
        &self,
        provider: AccountProvider,
        labels: &BTreeMap<String, String>,
    ) -> Option<ProviderLogins> {
        Some(rules::provider_logins_view(
            login_provider(provider)?,
            self.snapshot(provider),
            &self.usage,
            labels,
        ))
    }

    pub fn login_sources(&self, providers: &[AccountProvider]) -> BTreeMap<String, UsageSource> {
        providers
            .iter()
            .filter_map(|provider| Some((*provider, login_provider(*provider)?)))
            .flat_map(|(provider, kind)| self.sources_of(provider, kind))
            .collect()
    }

    fn sources_of(
        &self,
        provider: AccountProvider,
        kind: LoginProvider,
    ) -> Vec<(String, UsageSource)> {
        let Some(snapshot) = self.snapshot(provider) else {
            return Vec::new();
        };
        let view =
            rules::provider_logins_view(kind, Some(snapshot), &HashMap::new(), &BTreeMap::new());
        snapshot
            .accounts
            .iter()
            .filter(|account| {
                !(provider == AccountProvider::Opencode && account.place_ids.is_empty())
            })
            .map(|account| {
                let slot = rules::usage_slot(&account.id, &account.place_ids, &view.places);
                let source = rules::login_usage_source(kind, &account.id, &slot);
                (rules::usage_source_key(&source), source)
            })
            .collect()
    }

    pub fn refresh_sources(&self, providers: &[AccountProvider]) -> Vec<UsageSource> {
        self.login_sources(providers).into_values().collect()
    }

    pub fn active_login(
        &self,
        provider: AccountProvider,
        place_id: &str,
        labels: &BTreeMap<String, String>,
    ) -> Option<LoginView> {
        let view = self.view(provider, labels)?;
        let account = view
            .places
            .iter()
            .find(|place| place.id == place_id)?
            .login
            .as_ref()?
            .account_id
            .clone();
        view.logins.into_iter().find(|login| login.id == account)
    }

    pub fn source_report(&self, source: &UsageSource) -> Option<&UsageReport> {
        let report = self.usage.get(&rules::usage_source_key(source))?;
        let UsageSource::Place { provider, place_id } = source else {
            return Some(report);
        };
        let Some(snapshot) = self.snapshot(*provider) else {
            return Some(report);
        };
        let here = snapshot
            .places
            .iter()
            .find(|place| place.id == *place_id)
            .and_then(|place| place.login.as_ref())
            .map(|login| login.account_id.as_str());
        let read_for_another = report.identity_key.as_deref().is_some_and(|read_for| {
            snapshot.accounts.iter().any(|account| {
                account.identity_key == read_for && Some(account.id.as_str()) != here
            })
        });
        (!read_for_another).then_some(report)
    }
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
