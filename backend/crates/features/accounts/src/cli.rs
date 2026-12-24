use std::path::PathBuf;
use std::sync::Arc;

use minicode_harness::admission::OccupantOwner;
use minicode_harness::api::{Harness, HarnessError};
use minicode_harness::binaries::HarnessBinaries;
use minicode_kernel::error::{BackendError, ErrorCode, LimitInfo};
use minicode_kernel::{EnvMap, GuardConfig};

use super::Provider;
use super::error::AccountsError;
use super::gate::AccountGate;
use super::leases::BindingWatch;
use super::operations::Pool;
use super::places::place_harness;
use super::records::{Credential, RecordKind, bare_token};

#[derive(Clone)]
pub struct AccountCli {
    gate: AccountGate,
    binaries: HarnessBinaries,
}

pub(crate) struct CliCommand {
    pub binary: PathBuf,
    pub env: EnvMap,
    pub cwd: PathBuf,
    pub guard: GuardConfig,
}

impl AccountCli {
    pub fn new(gate: AccountGate, binaries: HarnessBinaries) -> AccountCli {
        AccountCli { gate, binaries }
    }

    pub(crate) fn pool(&self) -> &Pool {
        self.gate.pool()
    }

    pub(crate) fn binaries(&self) -> &HarnessBinaries {
        &self.binaries
    }

    pub(crate) fn watch(&self) -> Arc<BindingWatch> {
        self.gate.watch()
    }

    pub(crate) fn harness(&self, provider: Provider) -> Result<&Arc<dyn Harness>, BackendError> {
        self.gate
            .harnesses()
            .for_account_provider(provider.as_str())
            .ok_or_else(|| {
                BackendError::new(
                    ErrorCode::Unsupported,
                    format!(
                        "this daemon has no {} account integration",
                        provider.as_str()
                    ),
                )
            })
    }

    pub(crate) async fn command(
        &self,
        provider: Provider,
        place_id: &str,
        owner: OccupantOwner,
        watch: Option<Arc<BindingWatch>>,
    ) -> Result<CliCommand, BackendError> {
        let gate = &self.gate;
        let watch = watch.unwrap_or_else(|| gate.watch());
        let binding = gate.provider_binding(provider, place_id).await?;
        let binary = self.binaries.resolve(provider.harness()).await?;
        let mut env = self.binaries.environment(&binary).await;
        let codec = self.harness(provider)?.account_env().ok_or_else(|| {
            BackendError::new(
                ErrorCode::Internal,
                format!("the {} integration has no account codec", provider.as_str()),
            )
        })?;
        codec.apply(Some(&binding), &mut env);
        let guard = gate.guard(
            self.binaries.guard(),
            place_harness(gate.harnesses(), provider, place_id),
            owner,
            Some(watch),
        );
        Ok(CliCommand {
            binary,
            env,
            cwd: gate.pool().env.home.clone(),
            guard,
        })
    }
}

pub(crate) async fn token_for_place(
    pool: &Pool,
    place_id: &str,
) -> Result<Option<String>, AccountsError> {
    if place_id.starts_with('@') {
        return Ok(None);
    }
    let records = pool.records(Provider::Claude).await?;
    let Some(record) = records.into_iter().find(|record| {
        record.kind == RecordKind::Token && record.token_place_ids.iter().any(|p| p == place_id)
    }) else {
        return Ok(None);
    };
    Ok(match pool.parked(Provider::Claude, &record.id).await? {
        Some(Credential::Token { token, .. }) => Some(token),
        _ => None,
    })
}

pub(crate) async fn place_login(
    pool: &Pool,
    provider: Provider,
    place_id: &str,
) -> Result<Option<Credential>, AccountsError> {
    if provider == Provider::Claude
        && let Some(token) = token_for_place(pool, place_id).await?
    {
        return Ok(Some(bare_token(token)));
    }
    Ok(pool.slot(provider, place_id).await?.read().await?)
}

pub(crate) fn harness_error(error: HarnessError) -> BackendError {
    let message = error.to_string();
    match error {
        HarnessError::TimedOut { .. } => BackendError::new(ErrorCode::Timeout, message),
        HarnessError::Cancelled => BackendError::new(ErrorCode::Cancelled, message),
        HarnessError::NotAuthenticated { .. } => {
            BackendError::new(ErrorCode::Unavailable, message).with_reason("not_signed_in")
        }
        HarnessError::LimitExceeded(limit) => {
            let mut wire = BackendError::new(ErrorCode::LimitExceeded, message);
            wire.limit = Some(Box::new(LimitInfo::from(limit)));
            wire
        }
        HarnessError::Refused(refused) => refused,
        HarnessError::Spawn { .. }
        | HarnessError::StartTimedOut { .. }
        | HarnessError::Protocol { .. }
        | HarnessError::Closed
        | HarnessError::Unsupported { .. }
        | HarnessError::Failed { .. }
        | HarnessError::ConversationLost { .. }
        | HarnessError::Unavailable { .. }
        | HarnessError::Unanswered { .. }
        | HarnessError::VersionUnsupported { .. } => {
            BackendError::new(ErrorCode::Unavailable, message)
        }
    }
}
