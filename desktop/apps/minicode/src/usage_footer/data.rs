use super::*;
use gpui::AppContext;
use minicode_app_client::accounts::{
    Dialog, Feed, FeedProblem, Op, ResetProblem, ResetRequest, reset_intent,
};
use minicode_app_client::rules::accounts as rules;
use minicode_connection::accounts::{AccountsSession, Scope};

fn footer_problem(feed: &Feed, problem: &FeedProblem) -> (&'static str, String) {
    let (topic, ended) = match feed {
        Feed::Accounts(_) => (
            "Accounts",
            "Account updates ended. Refresh usage to reconnect.",
        ),
        Feed::Labels => (
            "Labels",
            "Account label updates ended. Refresh usage to reconnect.",
        ),
        Feed::Usage(_) | Feed::SignIn(_) => {
            ("Usage", "Usage updates ended. Refresh usage to reconnect.")
        }
    };
    (topic, problem.text(Some(ended)))
}

impl UsageFooter {
    pub(super) fn mount_accounts(&mut self, cx: &mut Context<Self>) {
        let (Some(machine), Some(source)) = (self.machine.clone(), self.source.clone()) else {
            return;
        };
        let ledger = crate::reset_requests::DeviceLedger::of(cx);
        let accounts = cx.new(|cx| {
            AccountsSession::new(
                machine.machines.clone(),
                machine.id.clone(),
                Scope::Source(source),
                crate::settings::accounts::WORDING,
                ledger,
                cx,
            )
        });
        self.accounts_changed = Some(cx.observe(&accounts, |footer, _, cx| footer.sync(cx)));
        self.accounts = Some(accounts);
        self.sync(cx);
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let (Some(accounts), Some(source)) = (self.accounts.clone(), self.source.clone()) else {
            return;
        };
        let accounts = accounts.read(cx);
        let store = accounts.store();
        let provider = minicode_connection::accounts::source_account_place(&source)
            .map(|(provider, _)| provider)
            .or_else(|| source_provider(&source));
        self.report = store.source_report(&source).cloned();
        self.snapshot = provider.and_then(|provider| store.snapshot(provider).cloned());
        self.labels =
            provider.map_or_else(Default::default, |provider| accounts.labels(provider, cx));
        let flow = accounts.flow();
        self.error = flow.error.clone();
        self.read_errors = store
            .feed_problems
            .iter()
            .map(|(feed, problem)| footer_problem(feed, problem))
            .collect();
        let jobs = accounts.jobs(cx);
        let resetting = provider
            .is_some_and(|provider| jobs.any_running(provider, |op| matches!(op, Op::Reset(_))));
        self.refreshing = flow.refreshing || resetting;
        self.reset = match &flow.dialog {
            Some(Dialog::Reset { intent, .. }) => Some(intent.credit.clone()),
            _ => None,
        };
        cx.notify();
    }

    fn with_accounts(
        &mut self,
        act: impl FnOnce(&mut AccountsSession, &mut Context<AccountsSession>),
        cx: &mut Context<Self>,
    ) {
        if let Some(accounts) = &self.accounts {
            accounts.update(cx, act);
        }
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refreshing {
            return;
        }
        self.with_accounts(|accounts, cx| accounts.refresh(cx), cx);
    }

    fn open_sign_in(
        &mut self,
        provider: AccountProvider,
        account: Option<String>,
        token: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(machine) = self.machine.clone() else {
            return;
        };
        let page = cx.new(|cx| {
            crate::settings::accounts::AccountsPage::sign_in_only(
                machine, provider, account, token, cx,
            )
        });
        self.signin_changed = Some(cx.observe(&page, |_, _, cx| cx.notify()));
        self.signin = Some(page);
        cx.notify();
    }

    pub(super) fn reconnect(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(provider) = self.source.as_ref().and_then(source_provider) else {
            return;
        };
        let login = self.active_login().map(|(_, login)| login);
        let token = login.as_ref().is_some_and(|login| {
            matches!(
                login.kind,
                rules::LoginKind::Token | rules::LoginKind::ApiKey
            )
        });
        self.open_sign_in(provider, login.map(|login| login.id), token, cx);
    }

    pub(super) fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.with_accounts(
            |accounts, cx| {
                accounts.dismiss(cx);
            },
            cx,
        );
    }

    pub(super) fn active_login(&self) -> Option<(rules::LoginProvider, rules::LoginView)> {
        let (account_provider, place_id) =
            minicode_connection::accounts::source_account_place(self.source.as_ref()?)?;
        let provider = minicode_app_client::accounts::login_provider(account_provider)?;
        let view = rules::provider_logins_view(
            provider,
            self.snapshot.as_ref(),
            &Default::default(),
            &self.labels,
        );
        let account = view
            .places
            .iter()
            .find(|place| place.id == place_id)?
            .login
            .as_ref()?
            .account_id
            .clone();
        view.logins
            .into_iter()
            .find(|login| login.id == account)
            .map(|login| (provider, login))
    }

    pub(super) fn confirm_reset(&mut self, credit: String, cx: &mut Context<Self>) {
        let Some(UsageSource::Place { provider, place_id }) = self.source.clone() else {
            return;
        };
        let account = self
            .active_login()
            .map(|(_, login)| login.id)
            .unwrap_or_default();
        let identity = self
            .report
            .as_ref()
            .and_then(|report| report.identity_key.clone());
        let intent = reset_intent(ResetRequest {
            provider,
            account: &account,
            place_id: Some(&place_id),
            credit: &credit,
            identity: identity.as_deref(),
            key: uuid::Uuid::new_v4().to_string(),
        });
        match intent {
            Ok(intent) => self.with_accounts(
                |accounts, cx| {
                    accounts.open(
                        Dialog::Reset {
                            intent,
                            name: String::new(),
                            title: String::new(),
                            expires_at: None,
                        },
                        cx,
                    )
                },
                cx,
            ),
            Err(ResetProblem::NoIdentity | ResetProblem::NoPlace) => self.with_accounts(
                |accounts, cx| {
                    accounts.set_error(
                        Some(
                            "Refresh usage before using a reset; the account identity is unavailable."
                                .into(),
                        ),
                        cx,
                    )
                },
                cx,
            ),
        }
    }

    pub(super) fn use_reset(&mut self, cx: &mut Context<Self>) {
        if self.refreshing
            || !matches!(
                self.source,
                Some(UsageSource::Place {
                    provider: AccountProvider::Codex
                        | AccountProvider::Claude
                        | AccountProvider::Antigravity,
                    ..
                })
            )
        {
            return;
        }
        self.with_accounts(|accounts, cx| accounts.confirm("", "", cx), cx);
    }
}
