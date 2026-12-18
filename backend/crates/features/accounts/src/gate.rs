use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use futures::FutureExt;
use futures::future::BoxFuture;

use minicode_harness::admission::{AccountGatePort, NATIVE_PLACE, OccupantOwner};
use minicode_harness::api::HarnessRegistry;
use minicode_harness::api::accounts::Credential;
use minicode_harness::api::{AccountBinding, ResumeAccount};
use minicode_kernel::LogCause;
use minicode_kernel::error::BackendError;
use minicode_kernel::{EnvMap, GuardConfig, SpawnAdmission, SpawnRetention};
use minicode_protocol::HarnessId;

use super::Provider;
use super::cli::token_for_place;
use super::error::AccountsError;
use super::leases::{AccountLeases, BindingWatch};
use super::manager::{CredentialManager, ManagerStatus};
use super::operations::Pool;
use super::records::matches;

#[derive(Clone)]
pub struct AccountGate {
    inner: Arc<Inner>,
}

struct Inner {
    usage: Mutex<Option<Arc<dyn minicode_harness::api::AccountUsage>>>,
    leases: Arc<AccountLeases>,
    pool: Pool,
    manager: CredentialManager,
}

impl AccountGate {
    pub fn new(leases: Arc<AccountLeases>, pool: Pool, manager: CredentialManager) -> AccountGate {
        AccountGate {
            inner: Arc::new(Inner {
                usage: Mutex::new(None),
                leases,
                pool,
                manager,
            }),
        }
    }

    pub(crate) fn pool(&self) -> &Pool {
        &self.inner.pool
    }

    pub fn bind_usage(&self, usage: Arc<dyn minicode_harness::api::AccountUsage>) {
        *self
            .inner
            .usage
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(usage);
    }

    pub(crate) fn harnesses(&self) -> &HarnessRegistry {
        self.inner.leases.harnesses()
    }

    pub fn guard(
        &self,
        base: &GuardConfig,
        harness: HarnessId,
        owner: OccupantOwner,
        watch: Option<Arc<BindingWatch>>,
    ) -> GuardConfig {
        GuardConfig {
            guard_exe: base.guard_exe.clone(),
            admission: Some(Arc::new(GateAdmission {
                manager: self.inner.manager.clone(),
                leased: self
                    .inner
                    .leases
                    .harnesses()
                    .get(harness)
                    .is_some_and(|descriptor| descriptor.account_folder.is_some()),
                lease: self.inner.leases.admission(harness, owner, watch),
            })),
        }
    }

    pub(crate) fn watch(&self) -> Arc<BindingWatch> {
        Arc::new(self.inner.leases.watch())
    }

    pub(crate) async fn binding(
        &self,
        harness: HarnessId,
        place_id: Option<&str>,
    ) -> Result<Bound, BackendError> {
        let provider = self
            .inner
            .leases
            .harnesses()
            .get(harness)
            .and_then(|descriptor| descriptor.account_provider)
            .and_then(Provider::parse);
        let Some(provider) = provider else {
            return Ok(Bound {
                binding: None,
                watch: None,
            });
        };
        let watch = self.watch();
        let place_id = place_id.filter(|id| !id.is_empty()).unwrap_or(NATIVE_PLACE);
        Ok(Bound {
            binding: Some(self.provider_binding(provider, place_id).await?),
            watch: Some(watch),
        })
    }

    pub(crate) async fn provider_binding(
        &self,
        provider: Provider,
        place_id: &str,
    ) -> Result<AccountBinding, AccountsError> {
        if place_id.starts_with('@') {
            return Err(AccountsError::BadInput {
                message: "pi's folder is a login place, not a folder for Claude or Codex \
                          sessions"
                    .to_owned(),
            });
        }
        if place_id != NATIVE_PLACE {
            return Err(AccountsError::UnknownPlace {
                provider,
                id: place_id.to_owned(),
            });
        }
        let pool = &self.inner.pool;
        let usage = self
            .inner
            .usage
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let generation = usage
            .as_ref()
            .map(|usage| usage.generation(provider.into(), place_id));
        let binding = usage
            .as_ref()
            .map(|usage| (usage, usage.begin_binding(provider.into(), place_id)));
        let oauth_token = match provider {
            Provider::Claude => token_for_place(pool, place_id).await,
            Provider::Codex | Provider::Opencode | Provider::Antigravity => Ok(None),
        };
        if oauth_token.is_err()
            && let Some((usage, revision)) = binding
        {
            usage.note_binding(provider.into(), place_id, revision, None);
        }
        let oauth_token = oauth_token?;
        let credential = if usage.is_some() || provider == Provider::Antigravity {
            match &oauth_token {
                Some(token) => Some(super::records::bare_token(token.clone())),
                None => match pool.slot(provider, place_id).await {
                    Ok(slot) => slot.read().await.ok().flatten(),
                    Err(_) => None,
                },
            }
        } else {
            None
        };
        let observed = credential
            .as_ref()
            .and_then(|credential| super::usage::usage_identity(credential).ok().flatten());
        if let Some((usage, revision)) = binding {
            usage.note_binding(provider.into(), place_id, revision, observed.as_deref());
        }
        let account_id = match &credential {
            None => None,
            Some(credential) => match held_account(pool, provider, credential).await {
                Err(error) if provider != Provider::Antigravity => {
                    tracing::warn!(
                        error_kind = %error.cause(),
                        event = "accounts.bound_account",
                        subsystem = "accounts",
                        outcome = "error",
                        "cannot tell which account the session runs on: {error}"
                    );
                    None
                }
                held => held?,
            },
        };
        let mut resume = None;
        if provider == Provider::Antigravity
            && let Some(credential) = &credential
            && let Some(generation) = credential.resume_generation()?
        {
            resume = account_id
                .clone()
                .map(|id| ResumeAccount { id, generation });
        }
        let usage = usage
            .zip(generation)
            .zip(observed)
            .map(|((usage, generation), identity)| {
                let identity = minicode_harness::api::UsageIdentity {
                    provider: provider.into(),
                    place: place_id.to_owned(),
                    identity,
                    generation,
                };
                minicode_harness::api::UsageObservation {
                    observer: usage.bind(identity.clone()),
                    identity,
                }
            });
        Ok(AccountBinding {
            usage,
            account_id,
            resume,
            place_id: place_id.to_owned(),
            folder: pool
                .env
                .folders
                .effective(provider.harness())
                .and_then(|folder| folder.set_env)
                .map(|(_, path)| path),
            oauth_token,
        })
    }
}

async fn held_account(
    pool: &Pool,
    provider: Provider,
    credential: &Credential,
) -> Result<Option<String>, AccountsError> {
    for record in pool.records(provider).await? {
        if matches(&record, credential)? {
            return Ok(Some(record.id));
        }
    }
    Ok(None)
}

impl AccountGatePort for AccountGate {
    fn maintenance_stamp(&self) -> Option<String> {
        let tenure = self.inner.manager.maintenance_tenure()?;
        let stamp = self.inner.leases.maintenance_stamp()?;
        Some(format!("{tenure}:{stamp}"))
    }

    fn google_resume_account(&self) -> BoxFuture<'_, Result<Option<ResumeAccount>, BackendError>> {
        async move {
            Ok(self
                .provider_binding(Provider::Antigravity, NATIVE_PLACE)
                .await?
                .resume)
        }
        .boxed()
    }

    fn bind<'a>(
        &'a self,
        base: &'a GuardConfig,
        harness: HarnessId,
        place: Option<&'a str>,
        owner: OccupantOwner,
    ) -> BoxFuture<'a, Result<(Option<AccountBinding>, GuardConfig), BackendError>> {
        async move {
            let bound = self.binding(harness, place).await?;
            let guard = AccountGate::guard(self, base, harness, owner, bound.watch);
            Ok((bound.binding, guard))
        }
        .boxed()
    }

    fn guard(&self, base: &GuardConfig, harness: HarnessId, owner: OccupantOwner) -> GuardConfig {
        AccountGate::guard(self, base, harness, owner, None)
    }
}

pub(crate) struct Bound {
    pub binding: Option<AccountBinding>,
    pub watch: Option<Arc<BindingWatch>>,
}

struct GateAdmission {
    manager: CredentialManager,
    leased: bool,
    lease: Arc<dyn SpawnAdmission>,
}

impl SpawnAdmission for GateAdmission {
    fn admit(&self, env: &EnvMap, cwd: &Path) -> Result<Box<dyn SpawnRetention>, BackendError> {
        let leased = self.leased;
        if leased && self.manager.status() == ManagerStatus::Initializing {
            return Err(AccountsError::ManagerInitializing.into());
        }
        self.lease.admit(env, cwd)
    }
}
