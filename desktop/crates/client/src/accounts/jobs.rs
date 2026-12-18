use std::collections::{BTreeMap, HashMap};

use minicode_protocol::accounts::{AccountProvider, ResetOutcome};

use super::calls::{AccountCall, CallOutput, CommandFailure};
use crate::rules::accounts::{self as rules, PlaceAction};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Op {
    Place(String),
    Reset(String),
    Rotation,
    RotationLogin(String),
    ManageCredentials,
    Forget(String),
    Label(String),
    Token(Option<String>),
    Reveal(String),
}

impl Op {
    pub fn account(&self) -> Option<&str> {
        match self {
            Op::Place(account)
            | Op::Reset(account)
            | Op::Forget(account)
            | Op::Label(account)
            | Op::Reveal(account)
            | Op::Token(Some(account)) => Some(account.as_str()),
            Op::Rotation | Op::RotationLogin(_) | Op::ManageCredentials | Op::Token(None) => None,
        }
    }

    pub fn failure_title(&self, change: Option<&PlaceChange>) -> String {
        if let Some(change) = change {
            return rules::place_change_failure(change.action).into();
        }
        match self {
            Op::Forget(_) => "Forget failed",
            Op::Token(Some(_)) => "Token not replaced",
            Op::Token(None) => "Token not added",
            Op::Label(_) => "Rename failed",
            Op::Reset(_) => "Reset failed",
            _ => "Change failed",
        }
        .into()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pending {
    pub value: Option<bool>,
    pub text: Option<String>,
    pub change: Option<PlaceChange>,
    pub live: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaceChange {
    pub action: PlaceAction,
    pub place_id: String,
    pub progress: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Retry {
    pub call: AccountCall,
    pub command_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub word: &'static str,
    pub title: String,
    pub message: String,
    pub warning: bool,
    pub retry: Option<Retry>,
}

impl Failure {
    pub fn error(title: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            word: rules::FAILURE_BADGE,
            title: title.into(),
            message: message.into(),
            warning: false,
            retry: None,
        }
    }

    fn warning(word: &'static str, title: &str, message: &str) -> Self {
        Self {
            word,
            title: title.into(),
            message: message.into(),
            warning: true,
            retry: None,
        }
    }
}

pub const RESET_PROGRESS: &str = "Using reset";

pub fn reset_failure(outcome: ResetOutcome) -> Option<Failure> {
    let (word, title) = match outcome {
        ResetOutcome::Reset => return None,
        ResetOutcome::NoCredit => ("No reset", "No reset available"),
        ResetOutcome::AlreadyRedeemed => ("Spent", "Reset already spent"),
        ResetOutcome::NothingToReset => ("No usage", "Nothing to reset"),
        ResetOutcome::Cooldown => ("Wait", "Another reset is going through"),
        ResetOutcome::Paused => ("Paused", "Reset paused"),
        ResetOutcome::Expired => ("Expired", "Reset expired"),
        ResetOutcome::Ineligible => ("Unavailable", "Reset not available"),
        ResetOutcome::Unknown => {
            return Some(Failure::error(
                "Reset outcome unknown",
                "Unknown reset outcome. Refresh usage before starting another reset.",
            ));
        }
    };
    let message = rules::reset_outcome_message(outcome).unwrap_or(title);
    Some(Failure::warning(word, title, message))
}

#[derive(Clone, PartialEq)]
pub struct JobError {
    pub failure: Box<Failure>,
    pub in_use: bool,
}

impl JobError {
    pub fn command(title: impl Into<String>, error: &CommandFailure, call: AccountCall) -> Self {
        let mut failure = Failure::error(title, error.message.clone());
        failure.retry = Some(Retry {
            call,
            command_id: error.uncertain.clone(),
        });
        Self {
            failure: Box::new(failure),
            in_use: error.in_use(),
        }
    }

    pub fn failed(failure: Failure) -> Self {
        Self {
            failure: Box::new(failure),
            in_use: false,
        }
    }
}

pub type JobResult = Result<CallOutput, JobError>;

#[derive(Clone)]
pub struct Finished {
    pub provider: AccountProvider,
    pub op: Op,
    pub call: AccountCall,
    pub result: JobResult,
}

#[derive(Clone)]
struct Job {
    shown: Pending,
    name: Option<String>,
}

#[derive(Clone, Default)]
pub struct JobBook {
    jobs: HashMap<(AccountProvider, Op), Job>,
    failures: HashMap<(AccountProvider, String), Failure>,
}

impl JobBook {
    pub fn running(&self, provider: AccountProvider, op: &Op) -> bool {
        self.jobs
            .get(&(provider, op.clone()))
            .is_some_and(|job| job.shown.live)
    }

    pub fn any_running(&self, provider: AccountProvider, matches: impl Fn(&Op) -> bool) -> bool {
        self.jobs
            .iter()
            .any(|((owner, op), job)| *owner == provider && job.shown.live && matches(op))
    }

    pub fn pending(&self, provider: AccountProvider, op: &Op) -> Option<Pending> {
        self.jobs
            .get(&(provider, op.clone()))
            .map(|job| job.shown.clone())
    }

    pub fn shown_value(&self, provider: AccountProvider, op: &Op, saved: bool) -> bool {
        self.pending(provider, op)
            .and_then(|pending| pending.value)
            .unwrap_or(saved)
    }

    pub fn place_change(&self, provider: AccountProvider, account: &str) -> Option<PlaceChange> {
        self.pending(provider, &Op::Place(account.to_owned()))
            .filter(|pending| pending.live)
            .and_then(|pending| pending.change)
    }

    pub fn changing_places(&self, provider: AccountProvider) -> bool {
        self.any_running(provider, |op| matches!(op, Op::Place(_)))
    }

    pub fn shown_labels(
        &self,
        provider: AccountProvider,
        saved: &BTreeMap<String, String>,
    ) -> BTreeMap<String, String> {
        let mut labels = saved.clone();
        for ((owner, op), job) in &self.jobs {
            if let (true, Op::Label(account), Some(text)) =
                (*owner == provider, op, &job.shown.text)
            {
                let key = rules::account_label_key(account);
                if text.is_empty() {
                    labels.remove(&key);
                } else {
                    labels.insert(key, text.clone());
                }
            }
        }
        labels
    }

    pub fn failure(&self, provider: AccountProvider, account: &str) -> Option<&Failure> {
        self.failures.get(&(provider, account.to_owned()))
    }

    pub fn failures(&self, provider: AccountProvider) -> HashMap<String, Failure> {
        self.failures
            .iter()
            .filter(|((owner, _), _)| *owner == provider)
            .map(|((_, account), failure)| (account.clone(), failure.clone()))
            .collect()
    }

    pub fn begin(&mut self, provider: AccountProvider, op: Op, shown: Pending) -> bool {
        if self.running(provider, &op) {
            return false;
        }
        if let Some(account) = op.account() {
            self.failures.remove(&(provider, account.to_owned()));
        }
        self.jobs.insert(
            (provider, op),
            Job {
                shown: Pending {
                    live: true,
                    ..shown
                },
                name: None,
            },
        );
        true
    }

    pub fn name_when_stored(&mut self, provider: AccountProvider, op: &Op, name: String) {
        if let Some(job) = self.jobs.get_mut(&(provider, op.clone()))
            && job.shown.live
        {
            job.name = Some(name);
        }
    }

    pub fn finish(
        &mut self,
        provider: AccountProvider,
        op: &Op,
        result: &JobResult,
    ) -> Option<(String, String)> {
        let mut stored_name = None;
        if let Some(job) = self.jobs.remove(&(provider, op.clone())) {
            if let (Ok(CallOutput::Login(login)), Some(name)) = (result, job.name) {
                stored_name = Some((login.clone(), name));
            }
            if result.is_ok() && (job.shown.value.is_some() || job.shown.text.is_some()) {
                self.jobs.insert(
                    (provider, op.clone()),
                    Job {
                        shown: Pending {
                            live: false,
                            ..job.shown
                        },
                        name: None,
                    },
                );
            }
        }
        if let (Err(error), Some(account)) = (result, op.account()) {
            self.failures
                .insert((provider, account.to_owned()), (*error.failure).clone());
        }
        stored_name
    }

    pub fn settle(&mut self, provider: AccountProvider, settles: impl Fn(&Op) -> bool) -> bool {
        let before = self.jobs.len();
        self.jobs
            .retain(|(owner, op), job| *owner != provider || job.shown.live || !settles(op));
        self.jobs.len() != before
    }

    pub fn dismiss(&mut self, provider: AccountProvider, account: &str) -> bool {
        self.failures
            .remove(&(provider, account.to_owned()))
            .is_some()
    }
}

#[cfg(test)]
#[path = "jobs_tests.rs"]
mod tests;
