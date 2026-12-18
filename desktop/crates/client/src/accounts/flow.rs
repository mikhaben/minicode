use std::collections::HashSet;

use minicode_protocol::accounts::{
    AccountProvider, AccountsSnapshot, SignInFlow, SignInProgress, SignInState,
};

use super::calls::{CallOutput, CommandFailure};
use super::jobs::{Finished, Op};
use super::requests::{PlaceDraft, ResetIntent, sign_in_fallback};
use crate::rules::accounts::{self as rules, LoginProvider};

#[derive(Clone, Debug, PartialEq)]
pub enum Dialog {
    Add(AccountProvider),
    SignIn(SignInProgress),
    Name {
        provider: AccountProvider,
        account: String,
    },
    Secret {
        provider: AccountProvider,
        account: Option<String>,
    },
    Reveal {
        provider: AccountProvider,
        account: String,
        value: Option<String>,
    },
    Place(PlaceDraft),
    Race {
        draft: PlaceDraft,
        message: String,
    },
    OwnUse {
        provider: AccountProvider,
        account: String,
        place: String,
    },
    Forget {
        provider: AccountProvider,
        account: String,
        name: String,
    },
    Blocked(String),
    Reset {
        intent: ResetIntent,
        name: String,
        title: String,
        expires_at: Option<i64>,
    },
}

impl Dialog {
    pub fn shows(&self, op: &Op) -> bool {
        match (self, op) {
            (Dialog::Place(draft), Op::Place(account)) => draft.account == *account,
            (Dialog::Reset { intent, .. }, Op::Reset(account)) => intent.account == *account,
            (Dialog::Secret { account, .. }, Op::Token(token)) => account == token,
            (Dialog::Reveal { account, .. }, Op::Reveal(revealed)) => account == revealed,
            _ => false,
        }
    }

    pub fn cancels(&self) -> Option<String> {
        match self {
            Dialog::SignIn(progress)
                if !rules::sign_in_ended(progress.state)
                    && !rules::sign_in_finishing(progress.state) =>
            {
                Some(progress.signin_id.clone())
            }
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignInAttempt(u64);

#[derive(Clone, Debug, PartialEq)]
pub enum StartOutcome {
    Shown { open: Option<String> },
    Landed,
    CancelLate(String),
    Fallback(SignInFlow),
    Failed,
    Superseded,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Reaction {
    None,
    DismissFailure(String),
    PlaceRefused { draft: PlaceDraft, message: String },
}

pub fn pending_cancel_offered(progress: &SignInProgress) -> bool {
    !rules::sign_in_ended(progress.state) && !rules::sign_in_finishing(progress.state)
}

#[derive(Clone, Debug, Default)]
pub struct AccountFlow {
    pub dialog: Option<Dialog>,
    pub generation: u64,
    pub busy: bool,
    pub refreshing: bool,
    pub error: Option<String>,
    pub not_activated: Option<(String, String)>,
    pub fresh_login: Option<String>,
    pub signing_account: Option<String>,
    pub open_page: bool,
    pub dismissed: HashSet<String>,
    attempt: u64,
}

impl AccountFlow {
    pub fn open(&mut self, dialog: Dialog) {
        self.generation += 1;
        self.attempt += 1;
        self.dialog = Some(dialog);
        self.error = None;
    }

    pub fn close(&mut self) -> Option<Dialog> {
        self.generation += 1;
        self.attempt += 1;
        self.busy = false;
        self.open_page = false;
        self.dialog.take()
    }

    pub fn shows_sign_in(&self, progress: &SignInProgress) -> bool {
        !self.dismissed.contains(&progress.signin_id)
    }

    pub fn begin_sign_in(&mut self, account: Option<String>) -> Option<SignInAttempt> {
        if self.busy {
            return None;
        }
        self.attempt += 1;
        self.busy = true;
        self.error = None;
        self.not_activated = None;
        self.signing_account = account;
        Some(SignInAttempt(self.attempt))
    }

    pub fn sign_in_started(
        &mut self,
        attempt: SignInAttempt,
        provider: LoginProvider,
        flow: SignInFlow,
        result: Result<SignInProgress, CommandFailure>,
        known: Option<&SignInProgress>,
        landed_since: bool,
    ) -> StartOutcome {
        if attempt.0 != self.attempt {
            return match result {
                Ok(progress) => StartOutcome::CancelLate(progress.signin_id),
                Err(_) => StartOutcome::Superseded,
            };
        }
        self.busy = false;
        match result {
            Ok(progress) => {
                let progress = known
                    .filter(|known| known.signin_id == progress.signin_id)
                    .cloned()
                    .unwrap_or(progress);
                if progress.state == SignInState::Succeeded {
                    return StartOutcome::Landed;
                }
                let open = progress
                    .url
                    .clone()
                    .filter(|_| progress.flow == SignInFlow::Loopback || self.open_page);
                self.open_page = false;
                self.open(Dialog::SignIn(progress));
                StartOutcome::Shown { open }
            }
            Err(failure) => {
                if let Some(next) = sign_in_fallback(provider, flow, failure.reason.as_deref()) {
                    return StartOutcome::Fallback(next);
                }
                if provider == LoginProvider::Antigravity && landed_since {
                    return StartOutcome::Superseded;
                }
                self.error = Some(failure.message);
                StartOutcome::Failed
            }
        }
    }

    pub fn receive_sign_in(
        &mut self,
        provider: AccountProvider,
        progress: Option<&SignInProgress>,
        previous: Option<&SignInProgress>,
    ) {
        let Some(progress) = progress else {
            if provider == AccountProvider::Antigravity
                && matches!(&self.dialog, Some(Dialog::SignIn(open)) if open.provider == provider)
            {
                self.close();
            }
            return;
        };
        if self.dismissed.contains(&progress.signin_id) {
            return;
        }
        let succeeded = progress.state == SignInState::Succeeded;
        if provider == AccountProvider::Antigravity && succeeded {
            self.error = None;
        }
        let current = matches!(&self.dialog, Some(Dialog::SignIn(open)) if open.signin_id == progress.signin_id);
        let followed = previous.is_some_and(|previous| {
            previous.signin_id == progress.signin_id && !rules::sign_in_ended(previous.state)
        });
        if succeeded && progress.account_id.is_some() {
            self.fresh_login = progress.account_id.clone();
        }
        if succeeded && (current || followed) {
            self.not_activated = progress
                .account_id
                .clone()
                .zip(rules::sign_in_not_activated(progress));
        }
        if current {
            if succeeded {
                self.close();
            } else {
                self.dialog = Some(Dialog::SignIn(progress.clone()));
            }
        }
    }

    pub fn accounts_changed(&mut self, snapshot: &AccountsSnapshot) {
        if let Some((account, _)) = &self.not_activated
            && snapshot
                .accounts
                .iter()
                .any(|view| view.id == *account && !view.place_ids.is_empty())
        {
            self.not_activated = None;
        }
    }

    pub fn begin_code(&mut self, code: &str) -> Option<Result<(String, String, u64), ()>> {
        let Some(Dialog::SignIn(progress)) = &self.dialog else {
            return None;
        };
        if rules::sign_in_ended(progress.state) || rules::sign_in_finishing(progress.state) {
            return None;
        }
        let code = code.trim();
        if code.is_empty() {
            self.error = Some(
                if progress.flow == SignInFlow::Loopback {
                    "Enter the callback URL from the browser"
                } else {
                    "Enter the code from the sign-in page"
                }
                .into(),
            );
            return Some(Err(()));
        }
        self.busy = true;
        self.error = None;
        Some(Ok((
            progress.signin_id.clone(),
            code.to_owned(),
            self.generation,
        )))
    }

    pub fn begin_call(&mut self) -> Option<u64> {
        if self.busy {
            return None;
        }
        self.busy = true;
        self.error = None;
        Some(self.generation)
    }

    pub fn answered(&mut self, generation: u64, result: Result<(), String>, closes: bool) {
        if generation != self.generation {
            return;
        }
        self.busy = false;
        match result {
            Ok(()) if closes => {
                self.close();
            }
            Ok(()) => {}
            Err(error) => self.error = Some(error),
        }
    }

    pub fn job_finished(&mut self, finished: &Finished) -> Reaction {
        let open = self
            .dialog
            .as_ref()
            .is_some_and(|dialog| dialog.shows(&finished.op));
        match &finished.result {
            Ok(output) => {
                if let (Op::Token(_), CallOutput::Login(login)) = (&finished.op, output) {
                    self.fresh_login = Some(login.clone());
                }
                match (open, output, &mut self.dialog) {
                    (true, CallOutput::Token(token), Some(Dialog::Reveal { value, .. })) => {
                        *value = Some(token.clone());
                    }
                    (true, _, _) => {
                        self.close();
                    }
                    _ => {}
                }
                Reaction::None
            }
            Err(error) if open => {
                self.error = Some(error.failure.message.clone());
                if error.in_use
                    && let Some(Dialog::Place(draft)) = &self.dialog
                    && !draft.force
                    && !draft.keep
                {
                    return Reaction::PlaceRefused {
                        draft: draft.clone(),
                        message: error.failure.message.clone(),
                    };
                }
                match finished.op.account() {
                    Some(account) => Reaction::DismissFailure(account.to_owned()),
                    None => Reaction::None,
                }
            }
            Err(_) => Reaction::None,
        }
    }
}

#[cfg(test)]
#[path = "flow_tests.rs"]
mod tests;
