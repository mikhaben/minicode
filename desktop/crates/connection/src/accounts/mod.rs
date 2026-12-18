mod feeds;
mod jobs;
mod ledger;
mod ops;

pub use jobs::{AccountJobs, Run, failure_of};
pub use ledger::{LedgerStore, MemoryLedger, ReadCursor, ResetLedger, uncertain_text};

use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::time::Duration;

use gpui::{App, Context, Entity, EventEmitter, Subscription, Task};
use minicode_app_client::accounts::{
    AccountFlow, AccountStore, Feed, Finished, JobBook, Op, PlaceDraft, Reaction,
};
use minicode_app_client::rules::accounts::ProviderLogins;
use minicode_protocol::accounts::{AccountProvider, PiUsageProvider, UsageSource};

use crate::link::MachineStatus;
use crate::machines::{MachineId, Machines};

const TICK: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Scope {
    Logins { providers: Vec<AccountProvider> },
    Names { providers: Vec<AccountProvider> },
    Source(UsageSource),
}

pub fn source_provider(source: &UsageSource) -> Option<AccountProvider> {
    match source {
        UsageSource::Place { provider, .. } | UsageSource::Pool { provider, .. } => Some(*provider),
        _ => None,
    }
}

pub fn source_account_place(source: &UsageSource) -> Option<(AccountProvider, &str)> {
    match source {
        UsageSource::Place { provider, place_id } => Some((*provider, place_id.as_str())),
        UsageSource::OpencodeGo => Some((AccountProvider::Opencode, "default")),
        UsageSource::Pi {
            provider: PiUsageProvider::Anthropic,
        } => Some((AccountProvider::Claude, "@pi")),
        UsageSource::Pi {
            provider: PiUsageProvider::OpenaiCodex,
        } => Some((AccountProvider::Codex, "@pi")),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Wording {
    pub incomplete_secret: &'static str,
    pub no_destination: &'static str,
    pub offline: &'static str,
}

#[derive(Clone, Debug)]
pub enum AccountsEvent {
    OpenUrl(String),
    PlaceRefused { draft: PlaceDraft, message: String },
}

pub struct AccountsSession {
    machines: Entity<Machines>,
    machine: MachineId,
    scope: Scope,
    wording: Wording,
    online: bool,
    store: AccountStore,
    flow: AccountFlow,
    jobs: Entity<AccountJobs>,
    ledger: Rc<ResetLedger>,
    feeds: HashMap<Feed, Task<()>>,
    work: Option<Task<()>>,
    _status: Subscription,
    _jobs_changed: Subscription,
    _jobs_finished: Subscription,
    _tick: Task<()>,
}

impl EventEmitter<AccountsEvent> for AccountsSession {}

impl AccountsSession {
    pub fn new(
        machines: Entity<Machines>,
        machine: MachineId,
        scope: Scope,
        wording: Wording,
        ledger: Box<dyn LedgerStore>,
        cx: &mut Context<Self>,
    ) -> Self {
        let online = open(&machines, &machine, cx);
        let status = cx.observe(&machines, |session: &mut Self, _, cx| {
            let online = open(&session.machines, &session.machine, cx);
            let reopened = online && !session.online;
            session.online = online;
            if reopened {
                session.feeds.clear();
                session.follow_all(cx);
            }
            cx.notify();
        });
        let jobs = AccountJobs::shared(&machines, &machine, cx);
        let jobs_changed = cx.observe(&jobs, |session: &mut Self, _, cx| {
            session.receive_pending_error(cx);
            cx.notify();
        });
        let jobs_finished = cx
            .subscribe(&jobs, |session: &mut Self, _, finished: &Finished, cx| {
                session.job_finished(finished, cx)
            });
        let tick = cx.spawn(async move |session, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if session
                    .update(cx, |session, cx| {
                        session.store.now = feeds::now();
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        });
        let ledger = Rc::new(ResetLedger::new(ledger, &machine));
        let mut session = Self {
            machines,
            machine,
            scope,
            wording,
            online,
            store: AccountStore {
                now: feeds::now(),
                ..AccountStore::default()
            },
            flow: AccountFlow::default(),
            jobs,
            ledger,
            feeds: HashMap::new(),
            work: None,
            _status: status,
            _jobs_changed: jobs_changed,
            _jobs_finished: jobs_finished,
            _tick: tick,
        };
        session.receive_pending_error(cx);
        session.follow_all(cx);
        session
    }

    pub fn machine(&self) -> &MachineId {
        &self.machine
    }

    pub fn machines(&self) -> &Entity<Machines> {
        &self.machines
    }

    pub fn scope(&self) -> &Scope {
        &self.scope
    }

    pub fn online(&self) -> bool {
        self.online
    }

    pub fn store(&self) -> &AccountStore {
        &self.store
    }

    pub fn flow(&self) -> &AccountFlow {
        &self.flow
    }

    pub fn jobs<'a>(&self, cx: &'a App) -> &'a JobBook {
        self.jobs.read(cx).book()
    }

    pub fn providers(&self) -> Vec<AccountProvider> {
        match &self.scope {
            Scope::Logins { providers } | Scope::Names { providers } => providers.clone(),
            Scope::Source(source) => source_account_place(source)
                .map(|(provider, _)| provider)
                .or_else(|| source_provider(source))
                .into_iter()
                .collect(),
        }
    }

    pub fn labels(&self, provider: AccountProvider, cx: &App) -> BTreeMap<String, String> {
        self.jobs(cx).shown_labels(provider, &self.store.labels)
    }

    pub fn view(&self, provider: AccountProvider, cx: &App) -> Option<ProviderLogins> {
        self.store.view(provider, &self.labels(provider, cx))
    }

    pub fn running(&self, provider: AccountProvider, op: &Op, cx: &App) -> bool {
        self.jobs(cx).running(provider, op)
    }

    fn receive_pending_error(&mut self, cx: &mut Context<Self>) {
        if let Some(message) = self.jobs.update(cx, |jobs, _| jobs.take_error(&self.scope)) {
            self.flow.error = Some(message);
        }
    }

    fn job_finished(&mut self, finished: &Finished, cx: &mut Context<Self>) {
        if !self.providers().contains(&finished.provider) {
            return;
        }
        match self.flow.job_finished(finished) {
            Reaction::None => {}
            Reaction::DismissFailure(account) => {
                self.jobs
                    .update(cx, |jobs, cx| jobs.dismiss(finished.provider, &account, cx));
            }
            Reaction::PlaceRefused { draft, message } => {
                self.jobs.update(cx, |jobs, cx| {
                    jobs.dismiss(finished.provider, &draft.account, cx)
                });
                cx.emit(AccountsEvent::PlaceRefused { draft, message });
            }
        }
        cx.notify();
    }
}

fn open(machines: &Entity<Machines>, machine: &MachineId, cx: &App) -> bool {
    matches!(
        machines.read(cx).status(machine),
        Some(MachineStatus::Open { .. })
    )
}

#[cfg(feature = "testing")]
impl AccountsSession {
    pub fn store_mut(&mut self) -> &mut AccountStore {
        &mut self.store
    }

    pub fn stop_following(&mut self) {
        self.feeds.clear();
    }

    pub fn set_online(&mut self, online: bool) {
        self.online = online;
    }
}
