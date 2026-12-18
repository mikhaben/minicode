use gpui::{App, Context};
use minicode_app_client::accounts::{
    AccountCall, Dialog, Op, PlaceChange, PlaceDraft, PlaceProblem, ResetIntent, StartOutcome,
    label_problem, login_provider,
};
use minicode_app_client::rules::accounts as rules;
use minicode_protocol::accounts::{
    AccountProvider, AccountRotationSetParams, AccountsAddTokenParams, AccountsForgetParams,
    AccountsReplaceTokenParams, AccountsRevealTokenParams, AccountsSignInCancel,
    AccountsSignInCancelParams, AccountsSignInCode, AccountsSignInCodeParams, AccountsSignInStart,
    AccountsSignInStartParams, SignInFlow, SignInProgress,
};

use super::jobs::{Run, failure_of};
use super::{AccountsEvent, AccountsSession};

impl AccountsSession {
    pub fn open(&mut self, dialog: Dialog, cx: &mut Context<Self>) {
        self.flow.open(dialog);
        cx.notify();
    }

    pub fn edit_dialog(&mut self, edit: impl FnOnce(&mut Dialog), cx: &mut Context<Self>) {
        if let Some(dialog) = &mut self.flow.dialog {
            edit(dialog);
        }
        cx.notify();
    }

    pub fn set_error(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        self.flow.error = error;
        cx.notify();
    }

    pub fn set_open_page(&mut self, open: bool) {
        self.flow.open_page = open;
    }

    pub fn dismiss(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(dialog) = self.flow.close() else {
            return false;
        };
        if let Some(signin_id) = dialog.cancels() {
            self.cancel_sign_in(signin_id, cx);
        }
        cx.notify();
        true
    }

    pub fn dismiss_sign_in(&mut self, signin_id: String, cx: &mut Context<Self>) {
        self.flow.dismissed.insert(signin_id);
        cx.notify();
    }

    pub fn receive_sign_in(&mut self, provider: AccountProvider, progress: Option<SignInProgress>) {
        let previous = self.store.sign_ins.get(&provider).cloned();
        self.flow
            .receive_sign_in(provider, progress.as_ref(), previous.as_ref());
        self.store.receive_sign_in(provider, progress);
    }

    pub fn sign_in_pending(&self, provider: AccountProvider, cx: &App) -> bool {
        self.flow.busy
            || self
                .jobs(cx)
                .any_running(provider, |op| matches!(op, Op::Token(_)))
            || self
                .store
                .sign_ins
                .get(&provider)
                .is_some_and(|progress| !rules::sign_in_ended(progress.state))
    }

    pub fn can_start_sign_in(&self, provider: AccountProvider, standalone: bool, cx: &App) -> bool {
        !self.flow.busy
            && (provider != AccountProvider::Antigravity
                || standalone
                || (self.store.sign_ins_read.contains(&provider)
                    && !self.sign_in_pending(provider, cx)))
    }

    pub fn sign_in(
        &mut self,
        provider: AccountProvider,
        flow: SignInFlow,
        account: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(kind) = login_provider(provider) else {
            return;
        };
        if !self.online {
            self.set_error(Some(self.wording.offline.into()), cx);
            return;
        }
        let Some(attempt) = self.flow.begin_sign_in(account.clone()) else {
            return;
        };
        let prior = self.store.sign_ins.get(&provider).cloned();
        let request = self.machines.read(cx).request::<AccountsSignInStart>(
            &self.machine,
            AccountsSignInStartParams {
                provider,
                flow,
                account_id: account.clone(),
            },
            cx,
        );
        self.work = Some(cx.spawn(async move |session, cx| {
            let result = request.await.map_err(|error| failure_of(&error));
            let _ = session.update(cx, |session, cx| {
                let known = session.store.sign_ins.get(&provider).cloned();
                let landed_since = known != prior
                    && known.as_ref().is_some_and(|progress| {
                        progress.state == minicode_protocol::accounts::SignInState::Succeeded
                    });
                match session.flow.sign_in_started(
                    attempt,
                    kind,
                    flow,
                    result,
                    known.as_ref(),
                    landed_since,
                ) {
                    StartOutcome::CancelLate(signin_id) => {
                        let cancel = session.machines.read(cx).request::<AccountsSignInCancel>(
                            &session.machine,
                            AccountsSignInCancelParams { signin_id },
                            cx,
                        );
                        cx.spawn(async move |_, _| {
                            let _ = cancel.await;
                        })
                        .detach();
                    }
                    StartOutcome::Shown { open: Some(url) } => cx.emit(AccountsEvent::OpenUrl(url)),
                    StartOutcome::Fallback(next) => session.sign_in(provider, next, account, cx),
                    StartOutcome::Shown { open: None }
                    | StartOutcome::Landed
                    | StartOutcome::Failed
                    | StartOutcome::Superseded => {}
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub fn cancel_sign_in(&mut self, signin_id: String, cx: &mut Context<Self>) {
        let request = self.machines.read(cx).request::<AccountsSignInCancel>(
            &self.machine,
            AccountsSignInCancelParams { signin_id },
            cx,
        );
        cx.spawn(async move |session, cx| {
            let result = request.await;
            let _ = session.update(cx, |session, cx| {
                match result {
                    Ok(progress) => session.receive_sign_in(progress.provider, Some(progress)),
                    Err(error) => session.flow.error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn submit_code(&mut self, code: &str, cx: &mut Context<Self>) {
        let Some(Ok((signin_id, code, generation))) = self.flow.begin_code(code) else {
            cx.notify();
            return;
        };
        let request = self.machines.read(cx).request::<AccountsSignInCode>(
            &self.machine,
            AccountsSignInCodeParams { signin_id, code },
            cx,
        );
        self.work = Some(cx.spawn(async move |session, cx| {
            let result = request.await;
            let _ = session.update(cx, |session, cx| {
                session.flow.answered(
                    generation,
                    result.map(|_| ()).map_err(|error| error.to_string()),
                    false,
                );
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub fn run(&mut self, call: AccountCall, cx: &mut Context<Self>) -> bool {
        self.run_retrying(call, None, None, None, cx)
    }

    fn run_retrying(
        &mut self,
        call: AccountCall,
        account: Option<String>,
        change: Option<PlaceChange>,
        retry: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.online {
            self.set_error(Some(self.wording.offline.into()), cx);
            return false;
        }
        let account = account.or_else(|| match &call {
            AccountCall::Park(params) => self.account_at(params.provider, &params.place_id),
            AccountCall::Move(params) => self.account_at(params.provider, &params.from_place_id),
            _ => None,
        });
        let op = call.op(account.as_deref());
        self.flow.error = None;
        let ledger = matches!(call, AccountCall::Reset(_)).then(|| self.ledger.clone());
        let origin = cx.weak_entity();
        let started = self.jobs.update(cx, |jobs, cx| {
            jobs.run_from(
                Run {
                    call,
                    op,
                    change,
                    retry,
                    ledger,
                },
                origin,
                self.scope.clone(),
                cx,
            )
        });
        cx.notify();
        started
    }

    fn account_at(&self, provider: AccountProvider, place_id: &str) -> Option<String> {
        self.store
            .snapshot(provider)?
            .places
            .iter()
            .find(|place| place.id == place_id)?
            .login
            .as_ref()
            .map(|login| login.account_id.clone())
    }

    pub fn change_place(&mut self, draft: &PlaceDraft, cx: &mut Context<Self>) -> bool {
        let Some(view) = self.view(draft.provider, cx) else {
            return false;
        };
        match draft.prepare(&view, self.store.snapshot(draft.provider)) {
            Ok((call, change)) => {
                self.run_retrying(call, Some(draft.account.clone()), Some(change), None, cx)
            }
            Err(PlaceProblem::NoDestination | PlaceProblem::LoginGone) => {
                self.set_error(Some(self.wording.no_destination.into()), cx);
                false
            }
        }
    }

    pub fn store_token(
        &mut self,
        provider: AccountProvider,
        account: Option<String>,
        token: String,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let name = if account.is_none() {
            name
        } else {
            String::new()
        };
        if let Some(problem) = label_problem(&name) {
            self.set_error(Some(problem), cx);
            return;
        }
        let call = match account {
            Some(account_id) => AccountCall::ReplaceToken(AccountsReplaceTokenParams {
                provider,
                account_id,
                token,
            }),
            None => AccountCall::AddToken(AccountsAddTokenParams { provider, token }),
        };
        let op = call.op(None);
        if self.run(call, cx) && !name.is_empty() {
            self.jobs
                .update(cx, |jobs, _| jobs.name_when_stored(provider, &op, name));
        }
    }

    pub fn rename(
        &mut self,
        provider: AccountProvider,
        account: String,
        label: String,
        cx: &mut Context<Self>,
    ) {
        let label = label.trim().to_owned();
        if let Some(problem) = label_problem(&label) {
            self.set_error(Some(problem), cx);
            return;
        }
        let current = self
            .view(provider, cx)
            .and_then(|view| {
                view.logins
                    .into_iter()
                    .find(|login| login.id == account)
                    .and_then(|login| login.label)
            })
            .unwrap_or_default();
        if current == label {
            cx.notify();
            return;
        }
        self.run(
            AccountCall::Rename {
                provider,
                account,
                label,
            },
            cx,
        );
    }

    pub fn forget(&mut self, provider: AccountProvider, account: String, cx: &mut Context<Self>) {
        self.run(
            AccountCall::Forget(AccountsForgetParams {
                provider,
                account_id: account,
            }),
            cx,
        );
    }

    pub fn set_rotation(&mut self, params: AccountRotationSetParams, cx: &mut Context<Self>) {
        self.run(AccountCall::Rotation(params), cx);
    }

    pub fn manage_credentials(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.run(AccountCall::ManageCredentials(enabled), cx);
    }

    pub fn reveal(&mut self, provider: AccountProvider, account: String, cx: &mut Context<Self>) {
        self.flow.open(Dialog::Reveal {
            provider,
            account: account.clone(),
            value: None,
        });
        self.run(
            AccountCall::Reveal(AccountsRevealTokenParams {
                provider,
                account_id: account,
            }),
            cx,
        );
    }

    pub fn use_reset(&mut self, intent: ResetIntent, cx: &mut Context<Self>) {
        self.run(AccountCall::Reset(intent), cx);
    }

    pub fn retry(&mut self, provider: AccountProvider, account: &str, cx: &mut Context<Self>) {
        let Some(retry) = self
            .jobs(cx)
            .failure(provider, account)
            .and_then(|failure| failure.retry.clone())
        else {
            return;
        };
        if let AccountCall::Reveal(params) = &retry.call {
            self.flow.open(Dialog::Reveal {
                provider,
                account: params.account_id.clone(),
                value: None,
            });
        }
        self.run_retrying(
            retry.call,
            Some(account.to_owned()),
            None,
            retry.command_id,
            cx,
        );
    }

    pub fn dismiss_failure(
        &mut self,
        provider: AccountProvider,
        account: &str,
        cx: &mut Context<Self>,
    ) {
        self.jobs
            .update(cx, |jobs, cx| jobs.dismiss(provider, account, cx));
    }

    pub fn confirm(&mut self, text: &str, name: &str, cx: &mut Context<Self>) {
        if self.flow.busy {
            return;
        }
        match self.flow.dialog.clone() {
            Some(Dialog::Name { provider, account }) => {
                self.flow.close();
                self.rename(provider, account, text.to_owned(), cx);
            }
            Some(Dialog::Secret { provider, account }) => {
                let Some(kind) = login_provider(provider) else {
                    return;
                };
                let token = rules::normalize_token(text);
                if !rules::secret_ready(kind, &token) {
                    let problem = rules::secret_problem(kind, &token)
                        .unwrap_or_else(|| self.wording.incomplete_secret.into());
                    self.set_error(Some(problem), cx);
                    return;
                }
                self.store_token(provider, account, token, name.trim().to_owned(), cx);
            }
            Some(Dialog::SignIn(_)) => self.submit_code(text, cx),
            Some(Dialog::Place(draft)) => {
                self.change_place(&draft, cx);
            }
            Some(Dialog::Race { draft, .. }) => {
                let draft = draft.forced();
                self.flow.dialog = Some(Dialog::Place(draft.clone()));
                self.change_place(&draft, cx);
            }
            Some(Dialog::Reset { intent, .. }) => self.use_reset(intent, cx),
            Some(Dialog::Forget {
                provider, account, ..
            }) => {
                self.flow.close();
                self.forget(provider, account, cx);
            }
            Some(
                Dialog::Add(_) | Dialog::Reveal { .. } | Dialog::OwnUse { .. } | Dialog::Blocked(_),
            )
            | None => {}
        }
        cx.notify();
    }
}
