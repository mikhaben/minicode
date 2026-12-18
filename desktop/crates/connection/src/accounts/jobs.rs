use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    App, AppContext, AsyncApp, Context, Entity, EntityId, EventEmitter, Global, Task, WeakEntity,
};
use minicode_app_client::accounts::{
    AccountCall, CallOutput, CommandFailure, Failure, Finished, JobBook, JobError, JobResult, Op,
    PlaceChange, ResetIntent, reset_failure, saved_account_labels,
};
use minicode_protocol::Method;
use minicode_protocol::accounts::{
    AccountProvider, AccountsActivate, AccountsAddToken, AccountsForget, AccountsMove,
    AccountsPark, AccountsReplaceToken, AccountsRevealToken, AccountsRotationSet, ResetOutcome,
    UsageConsumeResetCredit, UsageConsumeResetCreditParams,
};
use minicode_protocol::settings::{
    SettingChange, SettingKey, SettingsGet, SettingsGetParams, SettingsSet, SettingsSetParams,
};

use super::ledger::ResetLedger;
use super::{AccountsSession, Scope};
use crate::link::CommandError;
use crate::machines::{MachineId, Machines};

pub fn failure_of(error: &CommandError) -> CommandFailure {
    CommandFailure {
        message: error.to_string(),
        reason: match error {
            CommandError::Server(wire) => wire.reason.clone(),
            _ => None,
        },
        uncertain: match error {
            CommandError::Uncertain { command_id } => Some(command_id.clone()),
            _ => None,
        },
    }
}

#[derive(Default)]
struct Shared(HashMap<(EntityId, MachineId), Entity<AccountJobs>>);

impl Global for Shared {}

pub struct AccountJobs {
    machines: Entity<Machines>,
    machine: MachineId,
    book: JobBook,
    pending_errors: HashMap<Scope, String>,
    tasks: HashMap<(AccountProvider, Op), Task<()>>,
    label_writes: Rc<futures::lock::Mutex<()>>,
}

impl EventEmitter<Finished> for AccountJobs {}

pub struct Run {
    pub call: AccountCall,
    pub op: Op,
    pub change: Option<PlaceChange>,
    pub retry: Option<String>,
    pub ledger: Option<Rc<ResetLedger>>,
}

impl AccountJobs {
    pub fn shared(machines: &Entity<Machines>, machine: &MachineId, cx: &mut App) -> Entity<Self> {
        let key = (machines.entity_id(), machine.clone());
        if let Some(jobs) = cx.default_global::<Shared>().0.get(&key) {
            return jobs.clone();
        }
        let jobs = cx.new(|_| Self {
            machines: machines.clone(),
            machine: machine.clone(),
            book: JobBook::default(),
            pending_errors: HashMap::new(),
            tasks: HashMap::new(),
            label_writes: Rc::default(),
        });
        cx.global_mut::<Shared>().0.insert(key, jobs.clone());
        jobs
    }

    pub fn book(&self) -> &JobBook {
        &self.book
    }

    pub fn settle(
        &mut self,
        provider: AccountProvider,
        settles: impl Fn(&Op) -> bool,
        cx: &mut Context<Self>,
    ) {
        if self.book.settle(provider, settles) {
            cx.notify();
        }
    }

    pub fn dismiss(&mut self, provider: AccountProvider, account: &str, cx: &mut Context<Self>) {
        if self.book.dismiss(provider, account) {
            cx.notify();
        }
    }

    pub fn name_when_stored(&mut self, provider: AccountProvider, op: &Op, name: String) {
        self.book.name_when_stored(provider, op, name);
    }

    pub fn run(&mut self, run: Run, cx: &mut Context<Self>) -> bool {
        self.start(run, None, cx)
    }

    pub(super) fn take_error(&mut self, scope: &Scope) -> Option<String> {
        self.pending_errors.remove(scope)
    }

    pub(super) fn run_from(
        &mut self,
        run: Run,
        origin: WeakEntity<AccountsSession>,
        scope: Scope,
        cx: &mut Context<Self>,
    ) -> bool {
        self.start(run, Some((origin, scope)), cx)
    }

    fn start(
        &mut self,
        run: Run,
        origin: Option<(WeakEntity<AccountsSession>, Scope)>,
        cx: &mut Context<Self>,
    ) -> bool {
        let provider = run.call.provider();
        if !self
            .book
            .begin(provider, run.op.clone(), run.call.shown(run.change.clone()))
        {
            return false;
        }
        let title = run.op.failure_title(run.change.as_ref());
        let machines = self.machines.clone();
        let machine = self.machine.clone();
        let label_writes = self.label_writes.clone();
        let call = run.call.clone();
        let op = run.op.clone();
        let task = cx.spawn(async move |jobs, cx| {
            let result = execute(
                Execute {
                    machines,
                    machine,
                    call: call.clone(),
                    retry: run.retry,
                    ledger: run.ledger,
                    label_writes,
                    title,
                },
                cx,
            )
            .await;
            let _ = jobs.update(cx, |jobs, cx| {
                jobs.finish(provider, op, call, result, origin, cx)
            });
        });
        self.tasks.insert((provider, run.op), task);
        cx.notify();
        true
    }

    fn finish(
        &mut self,
        provider: AccountProvider,
        op: Op,
        call: AccountCall,
        result: JobResult,
        origin: Option<(WeakEntity<AccountsSession>, Scope)>,
        cx: &mut Context<Self>,
    ) {
        self.tasks.remove(&(provider, op.clone()));
        let stored = self.book.finish(provider, &op, &result);
        if let (Err(error), None, Some((session, scope))) = (&result, op.account(), &origin) {
            if let Some(session) = session.upgrade() {
                session.update(cx, |session, cx| {
                    session.flow.error = Some(error.failure.message.clone());
                    cx.notify();
                });
            } else {
                self.pending_errors
                    .insert(scope.clone(), error.failure.message.clone());
            }
        }
        cx.emit(Finished {
            provider,
            op,
            call,
            result,
        });
        if let Some((account, label)) = stored {
            let call = AccountCall::Rename {
                provider,
                account: account.clone(),
                label,
            };
            self.start(
                Run {
                    op: call.op(None),
                    call,
                    change: None,
                    retry: None,
                    ledger: None,
                },
                origin,
                cx,
            );
        }
        cx.notify();
    }
}

struct Execute {
    machines: Entity<Machines>,
    machine: MachineId,
    call: AccountCall,
    retry: Option<String>,
    ledger: Option<Rc<ResetLedger>>,
    label_writes: Rc<futures::lock::Mutex<()>>,
    title: String,
}

impl Execute {
    async fn request<M: Method>(
        &self,
        params: M::Params,
        cx: &mut AsyncApp,
    ) -> Result<M::Result, JobError> {
        let task = cx.update(|cx| match &self.retry {
            Some(command_id) => self
                .machines
                .read(cx)
                .retry::<M>(&self.machine, command_id, cx),
            None => self
                .machines
                .read(cx)
                .request::<M>(&self.machine, params, cx),
        });
        task.await.map_err(|error| {
            JobError::command(self.title.clone(), &failure_of(&error), self.call.clone())
        })
    }
}

async fn execute(run: Execute, cx: &mut AsyncApp) -> JobResult {
    match run.call.clone() {
        AccountCall::Activate(params) => done::<AccountsActivate>(&run, params, cx).await,
        AccountCall::Park(params) => done::<AccountsPark>(&run, params, cx).await,
        AccountCall::Move(params) => done::<AccountsMove>(&run, params, cx).await,
        AccountCall::Forget(params) => done::<AccountsForget>(&run, params, cx).await,
        AccountCall::AddToken(params) => run
            .request::<AccountsAddToken>(params, cx)
            .await
            .map(|login| CallOutput::Login(login.id)),
        AccountCall::ReplaceToken(params) => run
            .request::<AccountsReplaceToken>(params, cx)
            .await
            .map(|login| CallOutput::Login(login.id)),
        AccountCall::Reveal(params) => run
            .request::<AccountsRevealToken>(params, cx)
            .await
            .map(|token| CallOutput::Token(token.token)),
        AccountCall::Rotation(params) => done::<AccountsRotationSet>(&run, params, cx).await,
        AccountCall::ManageCredentials(enabled) => {
            done::<SettingsSet>(
                &run,
                SettingsSetParams {
                    key: SettingKey::AccountsManageCredentials,
                    value: serde_json::json!(enabled),
                },
                cx,
            )
            .await
        }
        AccountCall::Rename { account, label, .. } => rename(&run, &account, &label, cx).await,
        AccountCall::Reset(intent) => reset(&run, &intent, cx).await,
    }
}

async fn done<M: Method>(run: &Execute, params: M::Params, cx: &mut AsyncApp) -> JobResult {
    run.request::<M>(params, cx).await.map(|_| CallOutput::Done)
}

async fn rename(run: &Execute, account: &str, label: &str, cx: &mut AsyncApp) -> JobResult {
    let _turn = run.label_writes.lock().await;
    let current = run
        .request::<SettingsGet>(
            SettingsGetParams {
                keys: vec![SettingKey::AccountsLabels],
            },
            cx,
        )
        .await?;
    let Some(labels) = current.values.into_iter().find_map(|change| match change {
        SettingChange::AccountsLabels(labels) => Some(labels),
        _ => None,
    }) else {
        return Err(JobError::failed(Failure::error(
            "Rename failed",
            "The machine did not return accounts.labels",
        )));
    };
    done::<SettingsSet>(
        run,
        SettingsSetParams {
            key: SettingKey::AccountsLabels,
            value: serde_json::json!(saved_account_labels(&labels, account, label)),
        },
        cx,
    )
    .await
}

async fn reset(run: &Execute, intent: &ResetIntent, cx: &mut AsyncApp) -> JobResult {
    let failed = |message: String| JobError::failed(Failure::error("Reset failed", message));
    let ledger = run
        .ledger
        .clone()
        .ok_or_else(|| failed("No reset ledger for this machine.".into()))?;
    let key = ledger.begin(intent).map_err(failed)?;
    let request = cx.update(|cx| {
        run.machines.read(cx).request_as::<UsageConsumeResetCredit>(
            &run.machine,
            UsageConsumeResetCreditParams {
                idempotency_key: key.clone(),
                credit_id: Some(intent.credit.clone()),
                provider: intent.provider,
                account_id: intent.place_id.clone(),
                expected_identity_key: Some(intent.identity.clone()),
            },
            key.clone(),
            cx,
        )
    });
    let result = request.await;
    let uncertain = matches!(
        &result,
        Ok(ResetOutcome::Unknown) | Err(CommandError::Uncertain { .. })
    ) || matches!(&result, Err(CommandError::Server(error)) if error.uncertain);
    if uncertain {
        ledger.settle(intent, &key, true).map_err(failed)?;
        if !matches!(&result, Err(CommandError::Server(_))) {
            cx.update(|cx| run.machines.read(cx).discard(&run.machine, &key));
        }
        return Err(failed(
            super::ledger::uncertain_text(intent.provider).to_owned(),
        ));
    }
    match result {
        Ok(outcome) => {
            ledger.settle(intent, &key, false).map_err(failed)?;
            match reset_failure(outcome) {
                None => Ok(CallOutput::Reset(outcome)),
                Some(failure) => Err(JobError::failed(failure)),
            }
        }
        Err(error) => Err(failed(error.to_string())),
    }
}
