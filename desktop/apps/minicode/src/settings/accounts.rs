mod components;
mod details;
mod flows;
mod notices;
mod overview;
mod rotation;
mod signin;
mod view;
pub(crate) use details::{clock as usage_clock, usage as usage_details};
pub use overview::AccountsOverview;
pub(crate) use overview::remaining as show_remaining;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod action_tests;
#[cfg(test)]
mod antigravity_tests;
#[cfg(test)]
mod flow_tests;
#[cfg(test)]
mod manage_tests;
#[cfg(test)]
mod overview_tests;
#[cfg(test)]
mod pending_tests;
#[cfg(test)]
mod ruling_tests;
#[cfg(test)]
mod signin_tests;
#[cfg(test)]
mod test_support;

use gpui::{App, Context, Entity, Render, Subscription, Window, prelude::*};
use minicode_app_client::accounts::{
    AccountFlow, Dialog, Feed, FeedProblem, JobBook, Op, PlaceChange, login_provider,
};
use minicode_app_client::rules::accounts::{self as rules, LoginProvider, ProviderLogins};
use minicode_connection::accounts::{AccountsEvent, AccountsSession, Scope, Wording};
use minicode_connection::minicode_protocol::accounts::*;
use minicode_ui::input::secret_field;
use minicode_ui::popover::AnchorSlot;
use minicode_ui::{Field, FieldEvent};

use crate::machine::Machine;

pub(crate) const WORDING: Wording = Wording {
    incomplete_secret: "Enter a complete token",
    no_destination: "Choose an available destination.",
    offline: "This machine is offline. Reconnect before changing accounts.",
};

pub(super) struct Facts {
    pub(super) snapshot: Option<AccountsSnapshot>,
    pub(super) view: ProviderLogins,
    pub(super) flow: AccountFlow,
    pub(super) jobs: JobBook,
    pub(super) sign_in: Option<SignInProgress>,
    pub(super) manage_credentials: bool,
    pub(super) online: bool,
    pub(super) problem: Option<String>,
}

impl Facts {
    fn read(session: &AccountsSession, provider: AccountProvider, cx: &App) -> Self {
        let store = session.store();
        let kind = login_provider(provider).expect("account pages only offer pool providers");
        let snapshot = store.snapshot(provider).cloned();
        let labels = session.labels(provider, cx);
        let view = rules::provider_logins_view(kind, snapshot.as_ref(), &store.usage, &labels);
        let flow = session.flow().clone();
        let sign_in = store
            .sign_ins
            .get(&provider)
            .filter(|progress| flow.shows_sign_in(progress))
            .cloned();
        Self {
            snapshot,
            view,
            jobs: session.jobs(cx).clone(),
            sign_in,
            manage_credentials: store.manage_credentials,
            online: session.online(),
            problem: page_problem(&store.feed_problems),
            flow,
        }
    }
}

fn page_problem(problems: &std::collections::HashMap<Feed, FeedProblem>) -> Option<String> {
    let mut worded = problems
        .iter()
        .map(|(feed, problem)| {
            let ended = match feed {
                Feed::Accounts(_) => "Accounts stream ended; reopen Accounts to reconnect",
                Feed::Labels => "Account settings updates ended. Refresh accounts to retry.",
                Feed::SignIn(_) => "Sign-in updates ended; reopen Accounts to reconnect",
                Feed::Usage(_) => "Usage updates ended; reopen Accounts to reconnect",
            };
            let text = match (feed, problem) {
                (Feed::Labels, FeedProblem::Unavailable(error)) => {
                    format!("Could not read account labels: {error}")
                }
                _ => problem.text(Some(ended)),
            };
            let order = match feed {
                Feed::Accounts(_) => 0,
                Feed::Labels => 1,
                Feed::SignIn(_) => 2,
                Feed::Usage(_) => 3,
            };
            (order, text)
        })
        .collect::<Vec<_>>();
    worded.sort();
    worded.into_iter().next().map(|(_, text)| text)
}

pub struct AccountsPage {
    machine: Machine,
    provider: AccountProvider,
    session: Entity<AccountsSession>,
    f: Facts,
    secret: Entity<Field>,
    token_name: Entity<Field>,
    dialog_focus: minicode_ui::modal::ModalFocus,
    menu: Option<String>,
    menu_anchor: AnchorSlot,
    notice: Option<(String, gpui::SharedString)>,
    notice_anchor: AnchorSlot,
    add_menu: bool,
    add_anchor: AnchorSlot,
    seen_generation: u64,
    seen_sign_in: Option<SignInProgress>,
    name_blur: Option<Subscription>,
    copied: bool,
    signin_code_edited: bool,
    dialog_only: bool,
    _session: Subscription,
    _events: Subscription,
    _secret_changed: Subscription,
    _name_changed: Subscription,
}

impl AccountsPage {
    pub fn new(machine: Machine, provider: AccountProvider, cx: &mut Context<Self>) -> Self {
        let ledger = crate::reset_requests::DeviceLedger::of(cx);
        let session = cx.new(|cx| {
            AccountsSession::new(
                machine.machines.clone(),
                machine.id.clone(),
                Scope::Logins {
                    providers: vec![provider],
                },
                WORDING,
                ledger,
                cx,
            )
        });
        let observed = cx.observe(&session, |page: &mut Self, _, cx| page.sync(cx));
        let events = cx.subscribe(&session, |page: &mut Self, _, event: &AccountsEvent, cx| {
            page.session_event(event, cx)
        });
        let secret = cx.new(secret_field);
        let token_name = cx.new(|cx| {
            let mut field = Field::new(minicode_ui::FieldKind::SingleLine, cx);
            field.set_label("Name");
            field.set_placeholder("Optional", cx);
            field
        });
        let name_changed =
            cx.subscribe(&token_name, |page: &mut Self, _, event: &FieldEvent, cx| {
                if *event == FieldEvent::Changed {
                    page.set_error(None, cx);
                }
                if *event == FieldEvent::Submit {
                    page.confirm(cx);
                }
                cx.notify();
            });
        let changed = cx.subscribe(&secret, |page: &mut Self, _, event: &FieldEvent, cx| {
            if *event == FieldEvent::Submit {
                page.confirm(cx);
            }
            if *event == FieldEvent::Changed {
                page.signin_code_edited = true;
                page.set_error(None, cx);
            }
            cx.notify();
        });
        let f = Facts::read(session.read(cx), provider, cx);
        let page = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = page.update(cx, Self::sync);
        });
        Self {
            machine,
            provider,
            seen_generation: f.flow.generation,
            seen_sign_in: f.sign_in.clone(),
            f,
            session,
            secret,
            token_name,
            dialog_focus: minicode_ui::modal::ModalFocus::new(cx),
            menu: None,
            menu_anchor: AnchorSlot::default(),
            notice: None,
            notice_anchor: AnchorSlot::default(),
            add_menu: false,
            add_anchor: AnchorSlot::default(),
            name_blur: None,
            copied: false,
            signin_code_edited: false,
            dialog_only: false,
            _session: observed,
            _events: events,
            _secret_changed: changed,
            _name_changed: name_changed,
        }
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        self.f = Facts::read(self.session.read(cx), self.provider, cx);
        if self.f.sign_in != self.seen_sign_in {
            self.seen_sign_in = self.f.sign_in.clone();
            self.signin_code_edited = false;
        }
        if self.f.flow.generation != self.seen_generation {
            self.seen_generation = self.f.flow.generation;
            self.copied = false;
            match &self.f.flow.dialog {
                Some(Dialog::SignIn(progress)) => {
                    let label = if progress.flow == SignInFlow::Loopback {
                        "Callback URL"
                    } else {
                        "Code"
                    };
                    self.secret.update(cx, |field, cx| {
                        field.take(cx);
                        field.set_masked(false, cx);
                        field.set_label(label);
                    });
                }
                None => {
                    self.name_blur = None;
                    self.secret.update(cx, |field, cx| {
                        field.take(cx);
                    });
                }
                Some(_) => {}
            }
        }
        match &self.f.flow.dialog {
            Some(Dialog::Reveal {
                value: Some(token), ..
            }) if self.secret.read(cx).text() != token => {
                let token = token.clone();
                self.secret.update(cx, |field, cx| {
                    field.set_text(token, cx);
                    field.set_disabled(true, cx);
                });
            }
            Some(Dialog::SignIn(_)) => {
                let busy = self.f.flow.busy;
                self.secret
                    .update(cx, |field, cx| field.set_disabled(busy, cx));
            }
            _ => {}
        }
        cx.notify();
    }

    fn session_event(&mut self, event: &AccountsEvent, cx: &mut Context<Self>) {
        match event {
            AccountsEvent::OpenUrl(url) => cx.open_url(url),
            AccountsEvent::PlaceRefused { draft, message } => {
                let (draft, message) = (draft.clone(), message.clone());
                self.session.update(cx, |session, cx| {
                    session.open(
                        Dialog::Race {
                            draft,
                            message: message.clone(),
                        },
                        cx,
                    );
                    session.set_error(Some(message), cx);
                });
                self.seen_generation = self.session.read(cx).flow().generation;
            }
        }
    }

    pub(super) fn kind(&self) -> LoginProvider {
        login_provider(self.provider).expect("account pages only offer pool providers")
    }

    pub(super) fn view(&self) -> ProviderLogins {
        self.f.view.clone()
    }

    pub(super) fn busy(&self) -> bool {
        self.f.flow.busy || self.f.flow.refreshing
    }

    pub(super) fn dialog(&self) -> Option<&Dialog> {
        self.f.flow.dialog.as_ref()
    }

    pub(crate) fn error(&self) -> Option<String> {
        self.f.flow.error.clone().or_else(|| self.f.problem.clone())
    }

    pub(super) fn running(&self, op: &Op) -> bool {
        self.f.jobs.running(self.provider, op)
    }

    pub(super) fn shown_value(&self, op: &Op, saved: bool) -> bool {
        self.f.jobs.shown_value(self.provider, op, saved)
    }

    pub(super) fn place_change(&self, account: &str) -> Option<PlaceChange> {
        self.f.jobs.place_change(self.provider, account)
    }

    pub(super) fn changing_places(&self) -> bool {
        self.f.jobs.changing_places(self.provider)
    }

    fn local(&self) -> bool {
        self.machine.id == minicode_connection::machines::MachineId::local()
    }

    fn set_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        if self.f.flow.error != error {
            self.session
                .update(cx, |session, cx| session.set_error(error, cx));
        }
    }

    pub(super) fn open_dialog(&mut self, dialog: Dialog, cx: &mut Context<Self>) {
        self.menu = None;
        self.add_menu = false;
        self.copied = false;
        self.token_name.update(cx, |field, cx| {
            field.take(cx);
        });
        self.secret.update(cx, |field, cx| {
            field.take(cx);
            field.set_label("");
            field.set_disabled(false, cx);
            field.set_masked(true, cx);
        });
        self.session
            .update(cx, |session, cx| session.open(dialog, cx));
        self.seen_generation = self.session.read(cx).flow().generation;
    }

    pub(super) fn open_sign_in_dialog(&mut self, progress: SignInProgress, cx: &mut Context<Self>) {
        self.session
            .update(cx, |session, cx| session.open(Dialog::SignIn(progress), cx));
    }

    pub(super) fn close_dialog(&mut self, cx: &mut Context<Self>) {
        self.session.update(cx, |session, cx| {
            session.dismiss(cx);
        });
    }

    pub(super) fn confirm(&mut self, cx: &mut Context<Self>) {
        let text = self.secret.read(cx).text().to_owned();
        let name = self.token_name.read(cx).text().to_owned();
        if matches!(self.dialog(), Some(Dialog::Name { .. })) {
            self.name_blur = None;
        }
        self.session
            .update(cx, |session, cx| session.confirm(&text, &name, cx));
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.session.update(cx, |session, cx| session.refresh(cx));
    }

    pub(super) fn signin(
        &mut self,
        flow: SignInFlow,
        account: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let provider = self.provider;
        let standalone = self.dialog_only;
        self.session.update(cx, |session, cx| {
            if session.can_start_sign_in(provider, standalone, cx) {
                session.sign_in(provider, flow, account, cx);
            }
        });
    }

    pub(super) fn browser_flow(&self) -> SignInFlow {
        rules::sign_in_flow(self.local(), self.kind())
    }

    pub(super) fn can_start_signin(&self, cx: &App) -> bool {
        self.session
            .read(cx)
            .can_start_sign_in(self.provider, self.dialog_only, cx)
    }

    pub(super) fn rotate(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let provider = self.provider;
        self.session.update(cx, |session, cx| {
            session.set_rotation(AccountRotationSetParams::Provider { provider, enabled }, cx)
        });
    }

    pub(super) fn include_in_rotation(
        &mut self,
        account_id: String,
        included: bool,
        cx: &mut Context<Self>,
    ) {
        let provider = self.provider;
        self.session.update(cx, |session, cx| {
            session.set_rotation(
                AccountRotationSetParams::Account {
                    provider,
                    account_id,
                    included,
                },
                cx,
            )
        });
    }

    pub(super) fn dismiss_failure(&mut self, account: &str, cx: &mut Context<Self>) {
        let provider = self.provider;
        self.session.update(cx, |session, cx| {
            session.dismiss_failure(provider, account, cx)
        });
    }

    pub(crate) fn sign_in_only(
        machine: Machine,
        provider: AccountProvider,
        account: Option<String>,
        token: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut page = Self::new(machine, provider, cx);
        page.dialog_only = true;
        if token {
            page.open_dialog(Dialog::Secret { provider, account }, cx);
        } else {
            let flow = page.browser_flow();
            page.signin(flow, account, cx);
        }
        page
    }

    pub(crate) fn sign_in_succeeded(&self) -> bool {
        self.f.flow.fresh_login.is_some()
            || self
                .f
                .sign_in
                .as_ref()
                .is_some_and(|progress| progress.state == SignInState::Succeeded)
    }

    pub(crate) fn sign_in_pending(&self) -> bool {
        self.f.flow.busy
            || self
                .f
                .jobs
                .any_running(self.provider, |op| matches!(op, Op::Token(_)))
            || self
                .f
                .sign_in
                .as_ref()
                .is_some_and(|progress| !rules::sign_in_ended(progress.state))
    }

    pub(crate) fn sign_in_progress(&self) -> Option<&SignInProgress> {
        self.f.sign_in.as_ref()
    }
}

impl Render for AccountsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.dialog_only {
            return gpui::div()
                .children(self.render_dialog(window, cx))
                .into_any_element();
        }
        self.render_accounts(window, cx)
    }
}
