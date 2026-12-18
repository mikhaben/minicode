use minicode_kernel::LogCause;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures::FutureExt;
use futures::future::{BoxFuture, Shared};
use rusqlite::{OptionalExtension, params};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use minicode_harness::admission::{OccupantOwner, RunControl};
use minicode_harness::api::{BeforeDispatch, PROBE_DISCOVERY, PROBE_REQUEST, ProbeSpawn};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::testing;
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::accounts::{
    AccountProvider, ResetOutcome, UsageConsumeResetCredit, UsageConsumeResetCreditParams,
    UsageSource,
};
use minicode_runtime::{Registrar, WorkFence, WorkLease};

use super::cli::{AccountCli, harness_error};
use super::usage::{UsageService, codex_place_identity};
use super::{AccountsModule, Provider};

mod antigravity;
#[cfg(test)]
mod antigravity_tests;
mod claim;
#[cfg(test)]
mod claim_tests;
mod claude;
#[cfg(test)]
mod claude_tests;

const AFTER_INTENT: &str = "accounts.credit.after_intent";

const UNCERTAIN: &str = "Codex reset-credit consumption may have completed. Check usage before \
                         starting a new operation.";

const CLAUDE_UNCERTAIN: &str = "Couldn't confirm the Claude reset went through. Check usage in a \
                                moment before using another reset.";

const GOOGLE_UNCERTAIN: &str = "Couldn't confirm the Google reset went through. Check usage in a \
                                moment before using another reset.";

fn uncertain_text(provider: AccountProvider) -> &'static str {
    match provider {
        AccountProvider::Claude => CLAUDE_UNCERTAIN,
        AccountProvider::Antigravity => GOOGLE_UNCERTAIN,
        _ => UNCERTAIN,
    }
}

fn signature(params: &UsageConsumeResetCreditParams) -> Result<String, BackendError> {
    let bytes = serde_json::to_vec(params).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!("cannot encode the reset parameters: {error}"),
        )
    })?;
    Ok(hex::encode(Sha256::digest(bytes)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CreditState {
    Pending,
    Completed,
    Uncertain,
}

impl CreditState {
    fn as_str(self) -> &'static str {
        match self {
            CreditState::Pending => "pending",
            CreditState::Completed => "completed",
            CreditState::Uncertain => "uncertain",
        }
    }

    fn parse(raw: &str) -> Option<CreditState> {
        match raw {
            "pending" => Some(CreditState::Pending),
            "completed" => Some(CreditState::Completed),
            "uncertain" => Some(CreditState::Uncertain),
            _ => None,
        }
    }
}

fn spent_nothing(outcome: ResetOutcome) -> bool {
    matches!(
        outcome,
        ResetOutcome::NothingToReset
            | ResetOutcome::Cooldown
            | ResetOutcome::Paused
            | ResetOutcome::Expired
            | ResetOutcome::Ineligible
    )
}

fn outcome_text(outcome: ResetOutcome) -> Option<&'static str> {
    match outcome {
        ResetOutcome::Reset => Some("reset"),
        ResetOutcome::NothingToReset => Some("nothingToReset"),
        ResetOutcome::NoCredit => Some("noCredit"),
        ResetOutcome::AlreadyRedeemed => Some("alreadyRedeemed"),
        ResetOutcome::Cooldown => Some("cooldown"),
        ResetOutcome::Paused => Some("paused"),
        ResetOutcome::Expired => Some("expired"),
        ResetOutcome::Ineligible => Some("ineligible"),
        ResetOutcome::Unknown => None,
    }
}

fn parse_outcome(raw: &str) -> Option<ResetOutcome> {
    [
        ResetOutcome::Reset,
        ResetOutcome::NothingToReset,
        ResetOutcome::NoCredit,
        ResetOutcome::AlreadyRedeemed,
        ResetOutcome::Cooldown,
        ResetOutcome::Paused,
        ResetOutcome::Expired,
        ResetOutcome::Ineligible,
    ]
    .into_iter()
    .find(|outcome| outcome_text(*outcome) == Some(raw))
}

struct Stored {
    signature: String,
    state: CreditState,
    outcome: Option<ResetOutcome>,
}

fn uncertain(message: impl Into<String>) -> BackendError {
    BackendError::new(ErrorCode::Unavailable, message)
        .with_reason("reset_credit_uncertain")
        .uncertain()
}

fn changed_params() -> BackendError {
    BackendError::new(
        ErrorCode::Conflict,
        "Reset-credit key was already used with different parameters",
    )
    .with_reason("command_signature_mismatch")
}

fn store_error(error: StoreError) -> BackendError {
    BackendError::new(
        ErrorCode::Unavailable,
        format!("cannot read or write the reset-credit record: {error}"),
    )
}

type Spending = Shared<BoxFuture<'static, Result<ResetOutcome, BackendError>>>;

type Answer = Result<Option<ResetOutcome>, BackendError>;

#[derive(Clone)]
pub struct ResetCredits {
    inner: Arc<Inner>,
}

struct Inner {
    cli: AccountCli,
    fence: WorkFence,
    store: Store,
    usage: UsageService,
    admission: tokio::sync::Mutex<()>,
    active: Mutex<HashMap<String, (String, Spending)>>,
    stop: CancellationToken,
}

impl ResetCredits {
    pub fn new(
        cli: AccountCli,
        fence: WorkFence,
        store: Store,
        usage: UsageService,
    ) -> ResetCredits {
        ResetCredits {
            inner: Arc::new(Inner {
                cli,
                fence,
                store,
                usage,
                admission: tokio::sync::Mutex::new(()),
                active: Mutex::default(),
                stop: CancellationToken::new(),
            }),
        }
    }

    fn active(&self) -> MutexGuard<'_, HashMap<String, (String, Spending)>> {
        self.inner
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) async fn consume(
        &self,
        params: UsageConsumeResetCreditParams,
    ) -> Result<ResetOutcome, BackendError> {
        if params.idempotency_key.is_empty() {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "usage.codex.consumeResetCredit needs an idempotencyKey",
            ));
        }
        let signature = signature(&params)?;
        let key = hex::encode(Sha256::digest(params.idempotency_key.as_bytes()));
        let spending = {
            let _admission = self.inner.admission.lock().await;
            let running = self.active().get(&key).cloned();
            if let Some((running, spending)) = running {
                if running != signature {
                    return Err(changed_params());
                }
                spending
            } else {
                match self.stored(&key).await.map_err(store_error)? {
                    Some(stored) if stored.signature != signature => {
                        return Err(changed_params());
                    }
                    Some(Stored {
                        state: CreditState::Completed,
                        outcome: Some(outcome),
                        ..
                    }) => return Ok(outcome),
                    Some(stored) => {
                        if stored.state == CreditState::Pending {
                            self.record(&key, &signature, CreditState::Uncertain, None)
                                .await
                                .map_err(store_error)?;
                        }
                        return Err(uncertain(uncertain_text(params.provider)));
                    }
                    None => self.start(params, key, signature).await?,
                }
            }
        };
        spending.await
    }

    pub(crate) async fn stop(&self) {
        self.inner.stop.cancel();
        let running: Vec<Spending> = self
            .active()
            .values()
            .map(|(_, spending)| spending.clone())
            .collect();
        for spending in running {
            let _ = spending.await;
        }
    }

    async fn start(
        &self,
        params: UsageConsumeResetCreditParams,
        key: String,
        signature: String,
    ) -> Result<Spending, BackendError> {
        let what = match params.provider {
            AccountProvider::Codex => "codex.consumeResetCredit",
            AccountProvider::Claude => "claude.consumeResetCredit",
            AccountProvider::Antigravity => "antigravity.claimBankedReset",
            _ => {
                return Err(BackendError::new(
                    ErrorCode::BadRequest,
                    "Only Codex, Claude and Google places have reset credits",
                ));
            }
        };
        let work = self
            .inner
            .fence
            .admit(super::WORK_ACCOUNT_OPERATION, what)
            .await?;
        let credits = self.clone();
        let task_key = key.clone();
        let task_signature = signature.clone();
        let mut active = self.active();
        let task = tokio::spawn(async move {
            let _entry = ActiveEntry {
                credits: credits.clone(),
                key: task_key.clone(),
            };
            credits
                .spend(params, &task_key, &task_signature, work)
                .await
        });
        let spending: Spending = async move {
            task.await
                .map_err(|error| uncertain(format!("the reset-credit work stopped: {error}")))?
        }
        .boxed()
        .shared();
        active.insert(key, (signature, spending.clone()));
        Ok(spending)
    }

    async fn spend(
        &self,
        params: UsageConsumeResetCreditParams,
        key: &str,
        signature: &str,
        work: WorkLease,
    ) -> Result<ResetOutcome, BackendError> {
        let committed = Arc::new(AtomicBool::new(false));
        let refused: Arc<Mutex<Option<BackendError>>> = Arc::default();
        let source = UsageSource::Place {
            provider: params.provider,
            place_id: params.account_id.clone(),
        };
        let spending = async {
            if params.provider == AccountProvider::Claude {
                return self
                    .redeem_claude(&params, key, signature, &committed)
                    .await;
            }
            if params.provider == AccountProvider::Antigravity {
                return self
                    .redeem_google(&params, key, signature, &committed)
                    .await;
            }
            let before = self.before_dispatch(&params, key, signature, &committed, &refused);
            self.dispatch(&params, before).await.map(|value| {
                value
                    .get("outcome")
                    .and_then(Value::as_str)
                    .and_then(parse_outcome)
            })
        };
        let answer = match self.inner.usage.gated(&source, spending).await {
            Ok(answer) => answer,
            Err(error) => Err(error),
        };
        if committed.load(Ordering::SeqCst) {
            let usage = self.inner.usage.clone();
            tokio::spawn(async move {
                let _ = usage.reread(source).await;
            });
        }
        let brand = match params.provider {
            AccountProvider::Claude => "Claude",
            AccountProvider::Antigravity => "Google",
            _ => "Codex",
        };
        let result = match answer {
            Ok(Some(outcome)) if spent_nothing(outcome) => match self.forget(key).await {
                Ok(()) => Ok(outcome),
                Err(error) => Err(self
                    .unsure(
                        key,
                        signature,
                        format!(
                            "{brand} answered {}, but the request couldn't be released for another try: {error}",
                            outcome_text(outcome).unwrap_or("an outcome")
                        ),
                    )
                    .await),
            },
            Ok(Some(outcome)) => {
                match self
                    .record(key, signature, CreditState::Completed, Some(outcome))
                    .await
                {
                    Ok(()) => Ok(outcome),
                    Err(error) => Err(self
                        .unsure(
                            key,
                            signature,
                            format!(
                                "{brand} answered {}, but it couldn't be recorded: {error}",
                                outcome_text(outcome).unwrap_or("an outcome")
                            ),
                        )
                        .await),
                }
            }
            Ok(None) => Err(self
                .unsure(
                    key,
                    signature,
                    format!("{brand} returned an unknown reset result"),
                )
                .await),
            Err(error) if committed.load(Ordering::SeqCst) => {
                Err(self.unsure(key, signature, error.message).await)
            }
            Err(error) => {
                let refusal = refused
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take();
                Err(refusal.unwrap_or(error))
            }
        };
        drop(work);
        result
    }

    async fn dispatch(
        &self,
        params: &UsageConsumeResetCreditParams,
        before: BeforeDispatch,
    ) -> Result<Value, BackendError> {
        let cli = &self.inner.cli;
        let probe = cli.harness(Provider::Codex)?.usage().ok_or_else(|| {
            BackendError::new(
                ErrorCode::Unsupported,
                "the Codex integration has no usage probe",
            )
        })?;
        let (control, done) = RunControl::new(self.inner.stop.child_token());
        let owner = OccupantOwner::Probe {
            id: OccupantOwner::new_id(),
            label: "Codex usage probe".to_owned(),
            stop: control.stop(),
        };
        let command = cli
            .command(Provider::Codex, &params.account_id, owner, None)
            .await?;
        let spawn = ProbeSpawn {
            binary: command.binary,
            env: command.env,
            cwd: command.cwd,
            guard: command.guard,
            cancel: control.cancel().clone(),
            discovery: PROBE_DISCOVERY,
            request: PROBE_REQUEST,
        };
        let mut request = Map::new();
        request.insert(
            "idempotencyKey".to_owned(),
            Value::String(params.idempotency_key.clone()),
        );
        if let Some(credit) = &params.credit_id {
            request.insert("creditId".to_owned(), Value::String(credit.clone()));
        }
        let answer = probe
            .consume_reset_credit(spawn, Value::Object(request), before)
            .await;
        drop(done);
        answer.map_err(harness_error)
    }

    fn before_dispatch(
        &self,
        params: &UsageConsumeResetCreditParams,
        key: &str,
        signature: &str,
        committed: &Arc<AtomicBool>,
        refused: &Arc<Mutex<Option<BackendError>>>,
    ) -> BeforeDispatch {
        let credits = self.clone();
        let place = params.account_id.clone();
        let expected = params.expected_identity_key.clone();
        let key = key.to_owned();
        let signature = signature.to_owned();
        let committed = committed.clone();
        let refused = refused.clone();
        Box::new(move || {
            async move {
                let result = async {
                    let actual = codex_place_identity(credits.inner.cli.pool(), &place).await?;
                    if actual != expected {
                        return Err(BackendError::new(
                            ErrorCode::Conflict,
                            "The Codex login in this folder changed since its usage was read. \
                             Refresh usage before using a reset.",
                        )
                        .with_reason("codex_login_changed"));
                    }
                    credits.intend(&key, &signature).await.map_err(store_error)
                }
                .await;
                match &result {
                    Ok(()) => {
                        committed.store(true, Ordering::SeqCst);
                        let _ = tokio::task::spawn_blocking(|| testing::pause(AFTER_INTENT)).await;
                    }
                    Err(error) => {
                        *refused.lock().unwrap_or_else(PoisonError::into_inner) =
                            Some(error.clone());
                    }
                }
                result
            }
            .boxed()
        })
    }

    async fn unsure(&self, key: &str, signature: &str, message: impl Into<String>) -> BackendError {
        if let Err(error) = self
            .record(key, signature, CreditState::Uncertain, None)
            .await
        {
            tracing::warn!(
                error_kind = %error.cause(),
                event = "accounts.credit_record",
                subsystem = "accounts",
                outcome = "error",
                "a reset credit stays pending, which reads as uncertain: {error}"
            );
        }
        uncertain(message)
    }

    async fn stored(&self, key: &str) -> Result<Option<Stored>, StoreError> {
        let key = key.to_owned();
        self.inner
            .store
            .read(move |conn| {
                let row: Option<(String, String, Option<String>)> = conn
                    .query_row(
                        "SELECT signature, state, outcome FROM account_reset_credits \
                         WHERE key_sha = ?1",
                        [&key],
                        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                    )
                    .optional()?;
                row.map(|(signature, state, outcome)| {
                    let state = CreditState::parse(&state).ok_or_else(|| StoreError::Decode {
                        what: format!("the state of reset credit {key}"),
                    })?;
                    Ok(Stored {
                        signature,
                        state,
                        outcome: outcome.as_deref().and_then(parse_outcome),
                    })
                })
                .transpose()
            })
            .await
    }

    async fn intend(&self, key: &str, signature: &str) -> Result<(), StoreError> {
        let (key, signature) = (key.to_owned(), signature.to_owned());
        let now = self.inner.cli.pool().now();
        self.inner
            .store
            .write(move |tx| {
                tx.execute(
                    "INSERT INTO account_reset_credits \
                     (key_sha, signature, state, outcome, created_at, updated_at) \
                     VALUES (?1, ?2, ?3, NULL, ?4, ?4)",
                    params![key, signature, CreditState::Pending.as_str(), now],
                )?;
                Ok(())
            })
            .await
    }

    async fn forget(&self, key: &str) -> Result<(), StoreError> {
        let key = key.to_owned();
        self.inner
            .store
            .write(move |tx| {
                tx.execute(
                    "DELETE FROM account_reset_credits WHERE key_sha = ?1",
                    [key],
                )?;
                Ok(())
            })
            .await
    }

    async fn record(
        &self,
        key: &str,
        signature: &str,
        state: CreditState,
        outcome: Option<ResetOutcome>,
    ) -> Result<(), StoreError> {
        let (key, signature) = (key.to_owned(), signature.to_owned());
        let outcome = outcome.and_then(outcome_text);
        let now = self.inner.cli.pool().now();
        self.inner
            .store
            .write(move |tx| {
                tx.execute(
                    "INSERT INTO account_reset_credits \
                     (key_sha, signature, state, outcome, created_at, updated_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?5) \
                     ON CONFLICT (key_sha) DO UPDATE SET state = excluded.state, \
                     outcome = excluded.outcome, updated_at = excluded.updated_at",
                    params![key, signature, state.as_str(), outcome, now],
                )?;
                Ok(())
            })
            .await
    }
}

struct ActiveEntry {
    credits: ResetCredits,
    key: String,
}

impl Drop for ActiveEntry {
    fn drop(&mut self) {
        self.credits.active().remove(&self.key);
    }
}

pub(crate) fn credits_api(api: &mut Registrar<AccountsModule>) {
    api.method::<UsageConsumeResetCredit, _, _>(|m, _ctx, params| async move {
        m.credits.consume(params).await
    });
}
