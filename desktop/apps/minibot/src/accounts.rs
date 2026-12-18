mod details;
mod dialogs;
mod flows;
#[cfg(test)]
pub(crate) mod test_support;
mod view;
use flows::sign_in_words;

use std::collections::{BTreeMap, HashMap};

use gpui::{
    App, Context, Entity, EventEmitter, Global, IntoElement, Render, Subscription, Window, div,
    prelude::*,
};
use minicode_app_client::accounts::{
    AccountFlow, Dialog, Failure, Feed, JobBook, POOL_PROVIDERS, PlaceDraft, ResetRequest,
    login_provider, pending_cancel_offered, reset_intent,
};
use minicode_connection::accounts::{AccountsEvent, AccountsSession, MemoryLedger, Scope, Wording};
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_protocol::accounts::{
    AccountKind, AccountProvider, AccountRotationSetParams, AccountView, AccountsSnapshot,
    SignInFlow, SignInProgress, UsageReport,
};
use minicode_ui::controls::{Toggle, ToggleLook};
use minicode_ui::field::{Field, FieldEvent, FieldKind};
use minicode_ui::input::secret_field;
use minicode_ui::popover::{
    Align, Anchor, AnchorSlot, Popover, PopoverOptions, PopoverSurface, Side,
};

use crate::settings::action;
use minicode_app_client::rules::accounts as rules;
use minicode_minibot_logic::rules::accounts::{self as mini_rules, AccountPrimaryAction};

const WORDING: Wording = Wording {
    incomplete_secret: "Enter a complete token or API key",
    no_destination: "Choose an available destination",
    offline: "Can't change accounts while offline.",
};

pub fn provider_name(provider: AccountProvider) -> &'static str {
    match provider {
        AccountProvider::Claude => "Claude",
        AccountProvider::Codex => "Codex",
        AccountProvider::Opencode => "OpenCode",
        AccountProvider::Antigravity => "Antigravity",
        AccountProvider::Unknown => "Unknown",
    }
}

#[derive(Clone)]
pub enum AccountEvent {
    Machine(MachineId),
    RetryConnection,
    OpenUrl(String),
}

pub struct Facts {
    pub providers: Vec<(AccountProvider, AccountsSnapshot)>,
    pub labels: BTreeMap<String, String>,
    pub usage: HashMap<String, UsageReport>,
    pub flow: AccountFlow,
    pub jobs: JobBook,
    pub sign_ins: HashMap<AccountProvider, SignInProgress>,
    pub read_errors: HashMap<AccountProvider, String>,
    pub online: bool,
    pub now: i64,
}

impl Facts {
    fn read(session: &AccountsSession, cx: &App) -> Self {
        let store = session.store();
        let flow = session.flow().clone();
        Self {
            providers: POOL_PROVIDERS
                .iter()
                .filter_map(|provider| {
                    store
                        .snapshot(*provider)
                        .map(|snapshot| (*provider, snapshot.clone()))
                })
                .collect(),
            labels: store.labels.clone(),
            usage: store.usage.clone(),
            jobs: session.jobs(cx).clone(),
            sign_ins: store
                .sign_ins
                .iter()
                .filter(|(_, progress)| flow.shows_sign_in(progress))
                .map(|(provider, progress)| (*provider, progress.clone()))
                .collect(),
            read_errors: store
                .feed_problems
                .iter()
                .filter_map(|(feed, problem)| match feed {
                    Feed::Accounts(provider) => Some((*provider, problem.text(None))),
                    _ => None,
                })
                .collect(),
            online: session.online(),
            now: store.now,
            flow,
        }
    }
}

pub struct Accounts {
    pub machine: MachineId,
    pub machines: Vec<(MachineId, String)>,
    pub local: bool,
    pub machine_name: String,
    pub session: Entity<AccountsSession>,
    pub f: Facts,
    seen_generation: u64,
    add_account: Option<String>,
    shown: bool,
    copied: bool,
    menu: Option<String>,
    draft: Entity<Field>,
    secret: Entity<Field>,
    _session: Subscription,
    _events: Subscription,
    _input: Subscription,
    _secret_input: Subscription,
}

#[derive(Default)]
struct AppResetLedger(MemoryLedger);

impl Global for AppResetLedger {}

impl EventEmitter<AccountEvent> for Accounts {}

impl Accounts {
    pub fn new(machines: Entity<Machines>, machine: MachineId, cx: &mut Context<Self>) -> Self {
        let session = cx.new(|cx| {
            AccountsSession::new(
                machines,
                machine.clone(),
                Scope::Logins {
                    providers: POOL_PROVIDERS.to_vec(),
                },
                WORDING,
                Box::new(cx.default_global::<AppResetLedger>().0.clone()),
                cx,
            )
        });
        let observed = cx.observe(&session, |this: &mut Self, _, cx| this.sync(cx));
        let events = cx.subscribe(&session, |this: &mut Self, _, event: &AccountsEvent, cx| {
            this.session_event(event, cx)
        });
        let draft = cx.new(|cx| Field::new(FieldKind::SingleLine, cx));
        let secret = cx.new(secret_field);
        let secret_input = cx.subscribe(&secret, |this, _, event: &FieldEvent, cx| {
            if *event == FieldEvent::Submit {
                this.submit(cx);
            }
            cx.notify();
        });
        let input = cx.subscribe(&draft, |this, _, event: &FieldEvent, cx| {
            if *event == FieldEvent::Submit {
                this.submit(cx);
            }
            cx.notify();
        });
        let f = Facts::read(session.read(cx), cx);
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = this.update(cx, Self::sync);
        });
        Self {
            machine,
            machines: Vec::new(),
            local: false,
            machine_name: "This machine".into(),
            seen_generation: f.flow.generation,
            f,
            session,
            add_account: None,
            shown: false,
            copied: false,
            menu: None,
            draft,
            secret,
            _session: observed,
            _events: events,
            _input: input,
            _secret_input: secret_input,
        }
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        self.f = Facts::read(self.session.read(cx), cx);
        if self.f.flow.generation != self.seen_generation {
            self.seen_generation = self.f.flow.generation;
            self.shown = false;
            self.copied = false;
            match &self.f.flow.dialog {
                Some(Dialog::SignIn(progress)) => {
                    let label = if progress.flow == SignInFlow::Loopback {
                        "Callback URL"
                    } else {
                        "Code"
                    };
                    self.draft.update(cx, |field, cx| {
                        field.set_text("", cx);
                        field.set_label(label);
                    });
                }
                Some(Dialog::Secret { .. }) | None => self.clear_fields(cx),
                Some(_) => {}
            }
        }
        cx.notify();
    }

    fn session_event(&mut self, event: &AccountsEvent, cx: &mut Context<Self>) {
        match event {
            AccountsEvent::OpenUrl(url) => cx.emit(AccountEvent::OpenUrl(url.clone())),
            AccountsEvent::PlaceRefused { draft, message } => {
                let dialog = self.refused(draft, message.clone());
                self.session
                    .update(cx, |session, cx| session.open(dialog, cx));
            }
        }
    }

    fn refused(&self, draft: &PlaceDraft, message: String) -> Dialog {
        let behind_token = draft.action == rules::PlaceAction::Activate
            && self.view(draft.provider).is_some_and(|view| {
                draft.login(&view).is_some_and(|login| {
                    mini_rules::account_places(&view, login)
                        .iter()
                        .any(|at| at.place.id == draft.to && at.behind_token)
                })
            });
        if behind_token {
            Dialog::OwnUse {
                provider: draft.provider,
                account: draft.account.clone(),
                place: draft.to.clone(),
            }
        } else {
            Dialog::Race {
                draft: draft.clone(),
                message,
            }
        }
    }

    fn clear_fields(&mut self, cx: &mut Context<Self>) {
        self.draft.update(cx, |draft, cx| draft.set_text("", cx));
        self.secret.update(cx, |secret, cx| {
            secret.set_text("", cx);
            secret.set_masked(true, cx);
        });
    }

    pub fn busy(&self) -> bool {
        self.f.flow.busy
            || self.f.flow.dialog.as_ref().is_some_and(|dialog| {
                POOL_PROVIDERS
                    .into_iter()
                    .any(|provider| self.f.jobs.any_running(provider, |op| dialog.shows(op)))
            })
    }

    pub fn dialog(&self) -> Option<&Dialog> {
        self.f.flow.dialog.as_ref()
    }

    pub fn error(&self) -> Option<&String> {
        self.f.flow.error.as_ref()
    }

    fn snapshot(&self, provider: AccountProvider) -> Option<&AccountsSnapshot> {
        self.f
            .providers
            .iter()
            .find(|(id, _)| *id == provider)
            .map(|(_, snapshot)| snapshot)
    }

    fn pending(&self, provider: AccountProvider, account: &str) -> bool {
        self.f
            .jobs
            .any_running(provider, |op| op.account() == Some(account))
    }

    fn failure(&self, provider: AccountProvider, account: &str) -> Option<&Failure> {
        self.f.jobs.failure(provider, account)
    }

    fn with_session(
        &mut self,
        act: impl FnOnce(&mut AccountsSession, &mut Context<AccountsSession>),
        cx: &mut Context<Self>,
    ) {
        self.session.update(cx, act);
    }

    fn open(&mut self, dialog: Dialog, cx: &mut Context<Self>) {
        self.with_session(|session, cx| session.open(dialog, cx), cx);
    }

    pub fn dismiss_dialog(&mut self, cx: &mut Context<Self>) -> bool {
        let mut closed = false;
        self.with_session(|session, cx| closed = session.dismiss(cx), cx);
        closed
    }

    fn set_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.with_session(|session, cx| session.set_error(error, cx), cx);
    }

    fn name(&self, account: &AccountView) -> String {
        let kind = match account.kind {
            AccountKind::Oauth => rules::LoginKind::Oauth,
            AccountKind::Token => rules::LoginKind::Token,
            AccountKind::Key => rules::LoginKind::ApiKey,
            AccountKind::Unknown => rules::LoginKind::Unknown,
        };
        rules::login_display_name(
            self.f
                .labels
                .get(&rules::account_label_key(&account.id))
                .map(String::as_str),
            account.identity.as_ref(),
            kind,
            login_provider(account.provider).map_or("unknown", |provider| provider.as_str()),
        )
    }

    fn view(&self, provider: AccountProvider) -> Option<rules::ProviderLogins> {
        Some(rules::provider_logins_view(
            login_provider(provider)?,
            self.snapshot(provider),
            &self.f.usage,
            &self.f.labels,
        ))
    }

    fn sign_in(
        &mut self,
        provider: AccountProvider,
        flow: Option<SignInFlow>,
        account: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(kind) = login_provider(provider) else {
            return;
        };
        let flow = flow.unwrap_or_else(|| rules::sign_in_flow(self.local, kind));
        self.with_session(
            |session, cx| session.sign_in(provider, flow, account, cx),
            cx,
        );
    }

    fn sign_in_again(
        &mut self,
        provider: AccountProvider,
        account: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.busy() {
            return;
        }
        self.open_add(provider, account.clone(), cx);
        self.sign_in(provider, None, account, cx);
    }

    fn primary(
        &mut self,
        provider: AccountProvider,
        account: &str,
        primary: AccountPrimaryAction,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.view(provider) else {
            return;
        };
        let Some(login) = view.logins.iter().find(|login| login.id == account) else {
            return;
        };
        match primary {
            AccountPrimaryAction::Retry => {
                let account = account.to_owned();
                self.with_session(|session, cx| session.retry(provider, &account, cx), cx);
            }
            AccountPrimaryAction::SignIn => {
                self.sign_in_again(provider, Some(account.into()), cx);
            }
            AccountPrimaryAction::Use { place_id, .. } => {
                let mut draft = PlaceDraft::new(
                    &view,
                    login,
                    rules::PlaceAction::Activate,
                    self.snapshot(provider),
                );
                draft.choose(&place_id);
                let sessions = draft.preview(&view).map_or(0, |preview| preview.sessions);
                if sessions == 0 {
                    self.with_session(|session, cx| _ = session.change_place(&draft, cx), cx);
                } else {
                    self.open(
                        Dialog::OwnUse {
                            provider,
                            account: account.into(),
                            place: place_id,
                        },
                        cx,
                    );
                }
            }
            AccountPrimaryAction::Switch { login_id, .. } => {
                if let Some(switched) = view.logins.iter().find(|login| login.id == login_id) {
                    let action =
                        rules::account_place_action(&view, switched, self.snapshot(provider))
                            .unwrap_or(rules::PlaceAction::Activate);
                    let mut draft =
                        PlaceDraft::new(&view, switched, action, self.snapshot(provider));
                    if let Some(place) = login.place_ids.first() {
                        draft.choose(place);
                    }
                    self.open(Dialog::Place(draft), cx);
                }
            }
            AccountPrimaryAction::Activate | AccountPrimaryAction::Move => {
                self.open_place(provider, account, cx);
            }
        }
    }

    fn open_place(&mut self, provider: AccountProvider, account: &str, cx: &mut Context<Self>) {
        let Some(view) = self.view(provider) else {
            return;
        };
        let Some(login) = view.logins.iter().find(|login| login.id == account) else {
            return;
        };
        let snapshot = self.snapshot(provider);
        let action = rules::account_place_action(&view, login, snapshot)
            .unwrap_or(rules::PlaceAction::Activate);
        let draft = PlaceDraft::new(&view, login, action, snapshot);
        self.open(Dialog::Place(draft), cx);
    }

    pub fn open_forget(&mut self, account: &AccountView, cx: &mut Context<Self>) {
        let dialog = if account.place_ids.is_empty() {
            Dialog::Forget {
                provider: account.provider,
                account: account.id.clone(),
                name: self.name(account),
            }
        } else {
            Dialog::Blocked("Park it first".into())
        };
        self.open(dialog, cx);
    }

    pub fn open_name(&mut self, account: &AccountView, cx: &mut Context<Self>) {
        let name = self.name(account);
        self.open(
            Dialog::Name {
                provider: account.provider,
                account: account.id.clone(),
            },
            cx,
        );
        self.draft.update(cx, |draft, cx| {
            draft.set_label("Rename login");
            draft.set_text(name, cx);
        });
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let text = if matches!(self.dialog(), Some(Dialog::Secret { .. })) {
            self.secret.read(cx).text().to_owned()
        } else {
            self.draft.read(cx).text().to_owned()
        };
        self.with_session(|session, cx| session.confirm(&text, "", cx), cx);
    }
}
