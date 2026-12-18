use std::collections::HashMap;
use std::future::Future;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::Value;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use minicode_harness::api::CodeCheck;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::accounts::{SignInFlow, SignInProgress, SignInState};
use minicode_runtime::TopicItem;

use super::loopback::Callback;
use crate::{Provider, lock};

pub(super) const SIGNIN_TIMEOUT: Duration = Duration::from_secs(600);

const DETAIL_CHARS: usize = 240;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Failure {
    pub reason: String,
    pub message: String,
}

impl Failure {
    pub(crate) fn new(reason: &str, message: impl Into<String>) -> Failure {
        Failure {
            reason: reason.to_owned(),
            message: message.into(),
        }
    }

    pub(super) fn from_error(error: BackendError, fallback: &str) -> Failure {
        Failure {
            reason: error.reason.unwrap_or_else(|| fallback.to_owned()),
            message: error.message,
        }
    }
}

#[derive(Debug)]
pub(super) enum Ended {
    Succeeded {
        account_id: String,
        reason: Option<String>,
        error: Option<String>,
    },
    Failed(Failure),
    Cancelled,
    Expired {
        after: Duration,
        then: &'static str,
    },
}

pub(super) struct Run {
    pub(super) progress: SignInProgress,
    pub(super) cancel: CancellationToken,
    pub(super) custody: Custody,
}

pub(super) enum Custody {
    Browser {
        committing: bool,
        code: Option<Submission>,
    },
    Agy {
        code: Option<oneshot::Sender<String>>,
        check: Option<CodeCheck>,
    },
}

pub(super) struct Submission {
    pub(super) sender: mpsc::Sender<Callback>,
    pub(super) state: String,
    pub(super) redirect: String,
}

struct Published {
    sender: watch::Sender<TopicItem>,
    revision: u64,
}

impl Default for Published {
    fn default() -> Published {
        Published {
            sender: watch::Sender::new(TopicItem {
                data: Value::Null.into(),
                cursor: "0".to_owned(),
            }),
            revision: 0,
        }
    }
}

#[derive(Default)]
pub(super) struct Runs {
    runs: Mutex<HashMap<Provider, Run>>,
    topics: Mutex<HashMap<Provider, Published>>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    stop: CancellationToken,
}

impl Runs {
    pub(super) fn claim(
        &self,
        provider: Provider,
        progress: SignInProgress,
        custody: Custody,
    ) -> Result<CancellationToken, BackendError> {
        let mut runs = lock(&self.runs);
        if runs.contains_key(&provider) {
            let running = match provider {
                Provider::Antigravity => "An Antigravity sign-in".to_owned(),
                _ => format!("A {} sign-in", provider.title()),
            };
            return Err(BackendError::new(
                ErrorCode::Conflict,
                format!("{running} is already running; finish or cancel it first"),
            )
            .with_reason("signin_running"));
        }
        let cancel = self.stop.child_token();
        runs.insert(
            provider,
            Run {
                progress,
                cancel: cancel.clone(),
                custody,
            },
        );
        Ok(cancel)
    }

    pub(super) fn release(&self, provider: Provider) {
        lock(&self.runs).remove(&provider);
    }

    pub(super) fn update<T>(
        &self,
        provider: Provider,
        change: impl FnOnce(&mut Run) -> T,
    ) -> Option<T> {
        lock(&self.runs).get_mut(&provider).map(change)
    }

    pub(super) fn find<T>(
        &self,
        signin_id: &str,
        act: impl FnOnce(Provider, &mut Run) -> Result<T, BackendError>,
    ) -> Result<T, BackendError> {
        let mut runs = lock(&self.runs);
        let (provider, run) = runs
            .iter_mut()
            .find(|(_, run)| run.progress.signin_id == signin_id)
            .ok_or_else(|| {
                BackendError::new(ErrorCode::NotFound, "No such sign-in is running")
                    .with_reason("signin_not_found")
            })?;
        act(*provider, run)
    }

    pub(super) fn step(&self, provider: Provider, state: SignInState) {
        let current = self.update(provider, |run| {
            run.progress.state = state;
            run.progress.clone()
        });
        if let Some(current) = current {
            self.publish(provider, &current);
        }
    }

    pub(super) fn finish(&self, provider: Provider, ended: Ended) {
        let Some(run) = lock(&self.runs).remove(&provider) else {
            return;
        };
        let last = ended_progress(run.progress, ended);
        self.publish(provider, &last);
    }

    pub(super) fn publish(&self, provider: Provider, progress: &SignInProgress) {
        let data = serde_json::to_value(progress).unwrap_or(Value::Null);
        let mut topics = lock(&self.topics);
        let published = topics.entry(provider).or_default();
        published.revision += 1;
        published.sender.send_replace(TopicItem {
            data: data.into(),
            cursor: published.revision.to_string(),
        });
    }

    pub(super) fn subscribe(&self, provider: Provider) -> watch::Receiver<TopicItem> {
        lock(&self.topics)
            .entry(provider)
            .or_default()
            .sender
            .subscribe()
    }

    pub(super) fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        let task = tokio::spawn(task);
        let mut tasks = lock(&self.tasks);
        tasks.retain(|task| !task.is_finished());
        tasks.push(task);
    }

    pub(super) async fn stop(&self) {
        self.stop.cancel();
        let tasks = std::mem::take(&mut *lock(&self.tasks));
        for task in tasks {
            let _ = task.await;
        }
    }
}

fn ended_progress(mut last: SignInProgress, ended: Ended) -> SignInProgress {
    match ended {
        Ended::Succeeded {
            account_id,
            reason,
            error,
        } => {
            last.state = SignInState::Succeeded;
            last.account_id = Some(account_id);
            last.reason = reason;
            last.error = error.as_deref().map(safe_detail);
        }
        Ended::Failed(failure) => {
            last.state = SignInState::Failed;
            last.error = Some(safe_detail(&failure.message));
            last.reason = Some(failure.reason);
        }
        Ended::Cancelled => last.state = SignInState::Cancelled,
        Ended::Expired { after, then } => {
            last.state = SignInState::Expired;
            last.error = Some(format!(
                "The sign-in expired after {} minutes (signin_timeout={} s). {then}",
                after.as_secs() / 60,
                after.as_secs()
            ));
            last.reason = Some("timeout".to_owned());
        }
    }
    last
}

pub(super) fn waiting(
    signin_id: &str,
    provider: Provider,
    flow: SignInFlow,
    account_id: Option<String>,
) -> SignInProgress {
    SignInProgress {
        signin_id: signin_id.to_owned(),
        provider: provider.into(),
        flow,
        state: SignInState::Waiting,
        url: None,
        user_code: None,
        expires_at: None,
        account_id,
        error: None,
        reason: None,
    }
}

pub(super) fn not_waiting() -> BackendError {
    BackendError::new(ErrorCode::Conflict, "This sign-in already has its code")
        .with_reason("signin_not_waiting")
}

pub(super) fn safe_detail(value: &str) -> String {
    let mut linked = String::with_capacity(value.len());
    let mut rest = value;
    while !rest.is_empty() {
        let at_link = ["http://", "https://"].iter().any(|scheme| {
            rest.get(..scheme.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(scheme))
        });
        if at_link {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            linked.push_str("sign-in link");
            rest = &rest[end..];
            continue;
        }
        let mut chars = rest.chars();
        if let Some(c) = chars.next() {
            linked.push(c);
        }
        rest = chars.as_str();
    }
    let folded = linked.split_whitespace().collect::<Vec<_>>().join(" ");
    if folded.chars().count() <= DETAIL_CHARS {
        return folded;
    }
    let mut cut: String = folded.chars().take(DETAIL_CHARS - 3).collect();
    cut.push('…');
    cut
}
