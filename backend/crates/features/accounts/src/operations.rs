use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use futures::FutureExt;
use futures::future::BoxFuture;
use tokio::sync::oneshot;

use super::{AccountEvents, AccountsChanged};
use minicode_harness::api::json_text::JsonObjectText;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::testing;
use minicode_protocol::accounts::{
    AccountIdentity, AccountMoveResult, AccountView, AccountsSnapshot,
};
use minicode_runtime::{Events, WorkFence, WorkLease};

use super::Provider;
use super::backups::{self, backup};
use super::env::{AccountsEnv, OpencodeKeys};
use super::error::{AccountsError, Refusal};
use super::ghost::{Cleared, GHOST_DELAY, ghost_check};
use super::journal::{Journal, JournalEntry, JournalPlace, OpId, OperationKind};
use super::manager::{AccountsGuard, AccountsLock, CredentialManager};
use super::notices::{AccountNotice, NoticeSink};
use super::occupancy::{Occupancy, canonical_folder};
use super::places::{existing_place, place_path, spawnable};
use super::reconcile::Reconciler;
use super::records::{
    Credential, CredentialExt, Fingerprint, HarnessMark, Record, RecordKind, account_view,
    key_hint, matches, new_record, token_digest,
};
use super::slots::{LoginSlot, slot};
use super::snapshot::{OpencodeSource, snapshot_locked};
use super::store::{AccountStore, SecretSlot};
use super::usage::{UsageService, pool_key};

const AFTER_CLEAR: &str = "accounts.op.after_clear";

const AFTER_WRITE: &str = "accounts.op.after_write";

const AFTER_SIGNIN_SECRET: &str = "accounts.signin.after_secret";

const AFTER_SIGNIN_WRITTEN: &str = "accounts.signin.after_written";

const AFTER_SIGNIN_SLOT: &str = "accounts.signin.after_slot";

const BEFORE_FINISH: &str = "accounts.op.before_finish";

mod opencode;

pub(crate) use self::opencode::active_here;
mod logins;
pub(crate) use self::logins::*;
mod journaled;
mod landing;
mod op;
mod op_moves;
mod rotation_activation;

pub(crate) fn key_hint_of(record: &Record, parked: Option<&Credential>) -> Option<String> {
    match (record.kind, parked) {
        (RecordKind::Key, Some(Credential::Token { token, .. })) => Some(key_hint(token)),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Adopted {
    pub account_id: String,
    pub reason: Option<String>,
    pub error: Option<String>,
}

pub(super) const UNKNOWN_ACCOUNT: &str = "unknown_account";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Activation {
    Switch,
    EmptyOnly,
}

fn automatic_place_changed(place: &str) -> AccountsError {
    conflict(
        "place_changed",
        format!("{place} now holds another login; it was left unchanged"),
    )
}

const REFRESH_GUARD_S: i64 = 600;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TokenProbe {
    pub identity: Option<AccountIdentity>,
    pub expires_at: Option<i64>,
    pub owner: Option<String>,
}

#[async_trait]
pub trait ProbeToken: Send + Sync {
    async fn probe(&self, provider: Provider, token: &str) -> Result<TokenProbe, AccountsError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshOutcome {
    NotDue,
    Refreshed,
    Declined,
    Failed,
}

#[async_trait]
pub trait RefreshLocked: Send + Sync {
    async fn refresh_locked(
        &self,
        held: &AccountsGuard,
        provider: Provider,
        account_id: &str,
    ) -> Result<RefreshOutcome, AccountsError>;

    fn retry_at(&self, _account_id: &str) -> Option<i64> {
        None
    }
}

#[derive(Clone)]
pub struct Pool {
    pub env: Arc<AccountsEnv>,
    pub store: AccountStore,
    pub journal: Journal,
    pub occupancy: Occupancy,
}

impl Pool {
    pub(crate) fn now(&self) -> i64 {
        self.env.clock.now_ms()
    }

    pub(crate) async fn records(&self, provider: Provider) -> Result<Vec<Record>, AccountsError> {
        self.store.records(provider).await
    }

    pub(crate) async fn slot(
        &self,
        provider: Provider,
        id: &str,
    ) -> Result<Box<dyn LoginSlot>, AccountsError> {
        let records = self.records(provider).await?;
        slot(&self.env, provider, id, &records)
    }

    pub(crate) async fn record(
        &self,
        provider: Provider,
        id: &str,
    ) -> Result<Record, AccountsError> {
        self.store
            .record(provider, id)
            .await?
            .ok_or_else(|| AccountsError::UnknownAccount { id: id.to_owned() })
    }

    pub(crate) async fn parked(
        &self,
        provider: Provider,
        id: &str,
    ) -> Result<Option<Credential>, AccountsError> {
        self.store
            .read_secret(provider, id, SecretSlot::Credential)
            .await
    }

    pub(crate) fn label(&self, provider: Provider, id: &str) -> String {
        if let Some(name) = id.strip_prefix('@') {
            return name.to_owned();
        }
        match place_path(&self.env, provider, id) {
            Ok(path) => match path.strip_prefix(&self.env.home) {
                Ok(rest) => format!("~/{}", rest.display()),
                Err(_) => path.display().to_string(),
            },
            Err(_) => id.to_owned(),
        }
    }

    pub(crate) async fn places_state(
        &self,
        provider: Provider,
        record: &Record,
    ) -> Result<(Vec<String>, Vec<String>), AccountsError> {
        let mut held = Vec::new();
        let mut unknown = Vec::new();
        let assigned = match record.kind {
            RecordKind::Token => provider == Provider::Claude,
            RecordKind::Key => true,
            RecordKind::Oauth => false,
        };
        if assigned {
            for id in &record.token_place_ids {
                match existing_place(&self.env, provider, id).await {
                    Ok(_) => held.push(id.clone()),
                    Err(AccountsError::UnknownPlace { .. }) => {}
                    Err(_) => unknown.push(id.clone()),
                }
            }
            return Ok((held, unknown));
        }
        let records = self.records(provider).await?;
        for place in super::places::places(&self.env, provider).await? {
            let read = match slot(&self.env, provider, &place.id, &records) {
                Ok(target) => target.read().await.map_err(AccountsError::from),
                Err(error) => Err(error),
            };
            match read.and_then(|credential| match credential {
                Some(credential) => matches(record, &credential),
                None => Ok(false),
            }) {
                Ok(true) => held.push(place.id),
                Ok(false) => {}
                Err(_) => unknown.push(place.id),
            }
        }
        Ok((held, unknown))
    }

    pub(crate) async fn view(
        &self,
        provider: Provider,
        record: &Record,
    ) -> Result<AccountView, AccountsError> {
        let (held, _) = self.places_state(provider, record).await?;
        let parked = self.parked(provider, &record.id).await?;
        let mut view = account_view(
            record,
            held,
            parked.is_some(),
            record.identity.clone(),
            record.expires_at,
        );
        view.key_hint = key_hint_of(record, parked.as_ref());
        Ok(view)
    }

    pub(crate) async fn save_parked(
        &self,
        record: &Record,
        credential: Option<&Credential>,
    ) -> Result<(), AccountsError> {
        match credential {
            Some(credential) => {
                self.store
                    .write_secret(
                        record.provider,
                        &record.id,
                        SecretSlot::Credential,
                        credential,
                    )
                    .await?
            }
            None => {
                self.store
                    .clear_secret(record.provider, &record.id, SecretSlot::Credential)
                    .await?
            }
        }
        self.store.save(record).await
    }

    pub(crate) async fn release(
        &self,
        provider: Provider,
        id: &str,
        leaves_pool: bool,
    ) -> Result<(), AccountsError> {
        self.store
            .clear_secret(provider, id, SecretSlot::Tracked)
            .await?;
        if !leaves_pool || self.parked(provider, id).await?.is_some() {
            return Ok(());
        }
        self.store
            .clear_secret(provider, id, SecretSlot::Shell)
            .await?;
        self.store.remove(provider, id).await?;
        self.store.remove_usage(pool_key(provider, id)).await
    }

    pub(crate) async fn put_secret(
        &self,
        provider: Provider,
        id: &str,
        slot: SecretSlot,
        credential: Option<&Credential>,
    ) -> Result<(), AccountsError> {
        match credential {
            Some(credential) => {
                self.store
                    .write_secret(provider, id, slot, credential)
                    .await
            }
            None => self.store.clear_secret(provider, id, slot).await,
        }
    }
}

pub struct OperationsDeps {
    pub settings: minicode_runtime::settings::SettingsService,
    pub opencode: Arc<dyn OpencodeKeys>,
    pub pool: Pool,
    pub reconciler: Reconciler,
    pub lock: AccountsLock,
    pub manager: CredentialManager,
    pub fence: WorkFence,
    pub events: AccountEvents,
    pub notices: NoticeSink,
    pub probe: Arc<dyn ProbeToken>,
    pub refresh: Arc<dyn RefreshLocked>,
}

#[derive(Clone)]
pub struct AccountOperations {
    inner: Arc<OperationsDeps>,
    usage: Arc<Mutex<Option<UsageService>>>,
    opencode_read: Arc<Mutex<Option<Option<String>>>>,
    pub(crate) rotation: Arc<Mutex<super::rotation::RotationMemory>>,
    rotation_views: Events<Provider>,
}

impl AccountOperations {
    pub fn new(deps: OperationsDeps) -> AccountOperations {
        AccountOperations {
            inner: Arc::new(deps),
            usage: Arc::default(),
            opencode_read: Arc::default(),
            rotation: Arc::default(),
            rotation_views: Events::new(),
        }
    }

    pub(crate) fn forget_opencode_read(&self) {
        *self
            .opencode_read
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    pub(crate) fn bind_usage(&self, usage: UsageService) {
        *self.usage.lock().unwrap_or_else(PoisonError::into_inner) = Some(usage);
    }

    fn bound_usage(&self) -> Option<UsageService> {
        self.usage
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) async fn invalidate_usage(
        &self,
        provider: Provider,
        places: &[String],
        changing: bool,
    ) {
        if changing {
            *self
                .rotation
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .generations
                .entry(provider)
                .or_default() += 1;
        }
        if let Some(usage) = self.bound_usage() {
            for place in places {
                usage.invalidate_place(provider, place, changing).await;
            }
        }
    }

    pub(crate) fn manager(&self) -> &CredentialManager {
        &self.inner.manager
    }

    pub(crate) fn pool(&self) -> &Pool {
        &self.inner.pool
    }

    pub(crate) fn lock(&self) -> &AccountsLock {
        &self.inner.lock
    }

    pub(crate) fn work_fence(&self) -> &WorkFence {
        &self.inner.fence
    }

    pub(crate) async fn snapshot(
        &self,
        provider: Provider,
    ) -> Result<AccountsSnapshot, AccountsError> {
        let ops = self.clone();
        detached(async move {
            let guard = ops.inner.lock.lock().await;
            let manager = ops.inner.manager.status().view();
            let opencode = OpencodeSource {
                keys: &*ops.inner.opencode,
                last: &ops.opencode_read,
            };
            let usage = ops.bound_usage();
            let ingress = usage.as_ref().map(UsageService::ingress);
            let mut snapshot = snapshot_locked(
                &ops.inner.pool,
                provider,
                manager,
                &opencode,
                ingress.as_ref(),
                &guard,
            )
            .await?;
            if let Some(usage) = usage {
                usage.clear_usage_of_moved_logins(provider).await;
            }
            snapshot.rotation = Some(
                ops.rotation
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .views
                    .get(&provider)
                    .cloned()
                    .unwrap_or_default(),
            );
            let config = ops.inner.settings.snapshot().await?;
            if let Some(rotation) = &mut snapshot.rotation {
                rotation.enabled = config.accounts_auto_rotate.enabled(provider.into());
                rotation.excluded_account_ids = config.accounts_rotation_excluded;
                if !rotation.enabled {
                    rotation.state = minicode_protocol::accounts::AccountRotationState::Off;
                } else if rotation.state == minicode_protocol::accounts::AccountRotationState::Off {
                    rotation.state = minicode_protocol::accounts::AccountRotationState::Observing;
                }
            }
            Ok(snapshot)
        })
        .await
    }

    pub(crate) async fn park(
        &self,
        provider: Provider,
        place_id: String,
        running: Running,
    ) -> Result<AccountView, AccountsError> {
        self.run(provider, OperationKind::Park, move |op| async move {
            op.begin(std::slice::from_ref(&place_id)).await?;
            existing_place(&op.pool().env, provider, &place_id).await?;
            if running == Running::Keep {
                return match op.unassign(&place_id).await? {
                    Some(token) => Ok(token),
                    None => Err(keeps_no_token(&op.pool().label(provider, &place_id))),
                };
            }
            let force = running == Running::Stop;
            if provider == Provider::Opencode {
                return op.opencode_park(force).await;
            }
            op.park_locked(&place_id, force).await
        })
        .await
    }

    pub(crate) async fn activate(
        &self,
        provider: Provider,
        account_id: String,
        place_id: String,
        running: Running,
    ) -> Result<AccountMoveResult, AccountsError> {
        self.run(provider, OperationKind::Activate, move |op| async move {
            op.activate_account(account_id, place_id, running, Activation::Switch)
                .await
        })
        .await
    }

    pub(crate) fn events(&self) -> &AccountEvents {
        &self.inner.events
    }

    pub(crate) async fn move_login(
        &self,
        provider: Provider,
        from: String,
        to: String,
        force: bool,
    ) -> Result<AccountMoveResult, AccountsError> {
        self.run(provider, OperationKind::Move, move |op| async move {
            if provider == Provider::Opencode {
                return Err(AccountsError::BadInput {
                    message: "OpenCode has one place; activate a key instead".to_owned(),
                });
            }
            op.begin(&[from.clone(), to.clone()]).await?;
            op.move_locked(from, to, force).await
        })
        .await
    }

    pub(crate) async fn forget(
        &self,
        provider: Provider,
        account_id: String,
    ) -> Result<(), AccountsError> {
        self.run(provider, OperationKind::Forget, move |op| async move {
            op.begin(&[]).await?;
            let pool = op.pool();
            let record = pool.record(provider, &account_id).await?;
            let (held, unknown) = pool.places_state(provider, &record).await?;
            if let Some(id) = held.first() {
                return Err(conflict(
                    "account_active",
                    format!(
                        "This account is active in {}; park it first",
                        pool.label(provider, id)
                    ),
                ));
            }
            if let Some(id) = unknown.first() {
                return Err(AccountsError::PlaceUnreadable {
                    message: format!(
                        "Cannot tell whether this account is active in {}: its login could not be \
                         read",
                        pool.label(provider, id)
                    ),
                });
            }
            let _private = (provider == Provider::Antigravity)
                .then(|| crate::usage::PrivateHome::recover(&pool.env))
                .transpose()?;
            let kept = pool
                .records(provider)
                .await?
                .into_iter()
                .map(|other| other.id)
                .filter(|id| *id != record.id)
                .collect();
            backups::forget(&pool.env, provider, &record.id, kept).await?;
            for secret in [
                SecretSlot::Credential,
                SecretSlot::Tracked,
                SecretSlot::Shell,
            ] {
                pool.store
                    .clear_secret(provider, &record.id, secret)
                    .await?;
            }
            pool.store.remove(provider, &record.id).await?;
            pool.store
                .remove_usage(pool_key(provider, &record.id))
                .await
        })
        .await
    }

    pub(crate) async fn reveal_token(
        &self,
        provider: Provider,
        account_id: String,
    ) -> Result<String, AccountsError> {
        let pool = self.pool();
        let record = pool.record(provider, &account_id).await?;
        if record.kind == RecordKind::Oauth {
            return Err(conflict(
                "not_a_token",
                "A browser login has no token to show",
            ));
        }
        match pool.parked(provider, &record.id).await? {
            Some(Credential::Token { token, .. }) => Ok(token),
            _ => Err(conflict(
                "no_login",
                "This account holds no token; replace it to add one",
            )),
        }
    }

    pub(super) async fn add_token_parked(
        &self,
        provider: Provider,
        raw: String,
        work: Option<Arc<WorkLease>>,
    ) -> Result<AccountView, AccountsError> {
        self.run_with_work(
            provider,
            OperationKind::AddToken,
            work,
            move |op| async move {
                if provider == Provider::Opencode {
                    op.state().wait_for_finish = true;
                }
                op.begin(&[]).await?;
                let pool = op.pool();
                let token = normalize_token(provider, &raw)?;
                let digest = token_digest(&token);
                for record in pool.records(provider).await? {
                    if matches!(record.kind, RecordKind::Token | RecordKind::Key)
                        && record.token_fingerprint.as_ref() == Some(&digest)
                    {
                        return Err(conflict(
                            "token_exists",
                            "This token is already in the pool",
                        ));
                    }
                }
                let probe = op.ops.inner.probe.probe(provider, &token).await?;
                let credential = Credential::Token {
                    token,
                    identity: probe.identity.clone(),
                    expires_at: probe.expires_at,
                };
                let mut record = new_record(
                    uuid::Uuid::new_v4().to_string(),
                    provider,
                    &credential,
                    pool.now(),
                )?;
                record.token_owner = probe.owner;
                record.parked_at = Some(pool.now());
                op.note(JournalEntry::Parked {
                    account_id: record.id.clone(),
                })
                .await?;
                pool.save_parked(&record, Some(&credential)).await?;
                let mut view = account_view(
                    &record,
                    Vec::new(),
                    true,
                    record.identity.clone(),
                    record.expires_at,
                );
                view.key_hint = key_hint_of(&record, Some(&credential));
                Ok(view)
            },
        )
        .await
    }

    pub(super) async fn land_signin(
        &self,
        provider: Provider,
        credential: Credential,
        account_id: Option<String>,
    ) -> Result<Adopted, AccountsError> {
        self.run(provider, OperationKind::SignIn, move |op| async move {
            let pool = op.pool();
            if credential.identity_key()?.is_none() {
                return Err(AccountsError::BadCredential {
                    what: "signed-in login without an account",
                });
            }
            let mut found = None;
            for record in pool.records(provider).await? {
                if matches(&record, &credential)? {
                    found = Some(record);
                    break;
                }
            }
            let mut gone = false;
            if let Some(wanted) = &account_id
                && found.as_ref().is_none_or(|record| &record.id != wanted)
            {
                if pool.store.record(provider, wanted).await?.is_some() {
                    return Err(conflict(
                        "identity_mismatch",
                        "This sign-in is a different account than the one being signed in again",
                    ));
                }
                gone = true;
            }
            let Some(record) = found else {
                op.begin(&[]).await?;
                let adopted = op.save_signed_in(&credential).await?;
                return Ok(Adopted {
                    reason: gone.then(|| UNKNOWN_ACCOUNT.to_owned()),
                    ..adopted
                });
            };
            let (held, unknown) = pool.places_state(provider, &record).await?;
            let folders: Vec<String> = held.iter().filter(|id| spawnable(id)).cloned().collect();
            if let Err(refused) = op.begin(&folders).await {
                let AccountsError::Refused {
                    reason: "recovery_pending",
                    ..
                } = refused
                else {
                    return Err(refused);
                };
                op.begin(&[]).await?;
                return op
                    .replace_pooled(record, &credential, false, Some("recovery_pending"))
                    .await;
            }
            if folders.is_empty() {
                let was_active = pool.parked(provider, &record.id).await?.is_none()
                    && record.parked_at.is_none();
                let reason = if !was_active {
                    None
                } else if unknown.iter().any(|id| spawnable(id)) {
                    Some("place_unreadable")
                } else if held.is_empty() {
                    Some("place_changed")
                } else {
                    None
                };
                op.replace_pooled(record, &credential, was_active, reason)
                    .await
            } else {
                op.repair(record, &credential, &folders).await
            }
        })
        .await
    }

    pub(crate) async fn replace_token(
        &self,
        provider: Provider,
        account_id: String,
        raw: String,
    ) -> Result<AccountView, AccountsError> {
        self.run(
            provider,
            OperationKind::ReplaceToken,
            move |op| async move {
                let pool = op.pool();
                let mut record = pool.record(provider, &account_id).await?;
                let before = record.clone();
                let affected = match provider {
                    Provider::Claude => Vec::new(),
                    Provider::Codex | Provider::Opencode | Provider::Antigravity => {
                        pool.places_state(provider, &record).await?.0
                    }
                };
                op.begin(&affected).await?;
                if !matches!(record.kind, RecordKind::Token | RecordKind::Key) {
                    return Err(conflict(
                        "not_a_token_account",
                        "Only a token account can take a replacement token",
                    ));
                }
                let token = normalize_token(provider, &raw)?;
                let (held, unknown) = pool.places_state(provider, &record).await?;
                if let Some(id) = unknown.first() {
                    return Err(AccountsError::PlaceUnreadable {
                        message: format!(
                            "Cannot replace a token while {} is unreadable",
                            pool.label(provider, id)
                        ),
                    });
                }
                if provider != Provider::Claude {
                    for id in &held {
                        op.stop(id, false).await?;
                    }
                }
                let parked_before = pool.parked(provider, &record.id).await?;
                let old_key = match &parked_before {
                    Some(Credential::Token { token, .. }) => Some(token.clone()),
                    _ => None,
                };
                let probe = op.ops.inner.probe.probe(provider, &token).await?;
                let email = |identity: &Option<AccountIdentity>| {
                    identity
                        .as_ref()
                        .and_then(|identity| identity.email.as_deref())
                        .map(str::to_lowercase)
                };
                let other = match (&record.token_owner, &probe.owner) {
                    (Some(old), Some(new)) => old != new,
                    _ => match (email(&record.identity), email(&probe.identity)) {
                        (Some(old), Some(new)) => old != new,
                        _ => false,
                    },
                };
                if other {
                    return Err(conflict(
                        "different_owner",
                        "This token belongs to a different account than the one it replaces",
                    ));
                }
                record.token_owner = probe.owner.or(record.token_owner.take());
                record.token_fingerprint = Some(token_digest(&token));
                record.identity = probe.identity.clone();
                record.expires_at = probe.expires_at;
                let credential = Credential::Token {
                    token,
                    identity: probe.identity,
                    expires_at: probe.expires_at,
                };
                if provider == Provider::Claude {
                    op.state()
                        .places
                        .extend(record.token_place_ids.iter().cloned());
                    op.ops
                        .invalidate_usage(provider, &record.token_place_ids, true)
                        .await;
                }
                let saved = pool.save_parked(&record, Some(&credential)).await;
                if provider == Provider::Claude {
                    let paths: Vec<PathBuf> = record
                        .token_place_ids
                        .iter()
                        .filter_map(|id| place_path(&pool.env, provider, id).ok())
                        .collect();
                    pool.occupancy.leases().invalidate(&paths).await;
                }
                saved?;
                if provider == Provider::Opencode
                    && !held.is_empty()
                    && let Some(old) = &old_key
                    && let Err(error) = op.opencode_replace(&record, old, &credential).await
                {
                    return Err(match pool.save_parked(&before, parked_before.as_ref()).await {
                        Ok(()) => error,
                        Err(restore) => annotated(
                            error,
                            format!(
                                "The pool keeps the new key while OpenCode may keep the old one: \
                                 putting the pool back failed ({restore})"
                            ),
                        ),
                    });
                }
                if matches!(provider, Provider::Codex | Provider::Antigravity) {
                    for id in &held {
                        let target = pool.slot(provider, id).await?;
                        backup(
                            &pool.env,
                            provider,
                            id,
                            target.as_ref(),
                            "replace-token",
                            &[&record.id],
                        )
                        .await?;
                        op.note(JournalEntry::Written {
                            place_id: id.clone(),
                            account_id: record.id.clone(),
                            fingerprint: credential.fingerprint()?,
                            replaces: None,
                        })
                        .await?;
                        target.write(&credential, None).await?;
                    }
                }
                pool.view(provider, &record).await
            },
        )
        .await
    }

    fn stamp_change(&self, provider: Provider, kind: OperationKind) {
        if matches!(
            kind,
            OperationKind::Activate | OperationKind::Park | OperationKind::Move
        ) {
            self.rotation
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .last_change
                .insert(provider, self.pool().now());
        }
    }

    async fn unresolved(&self, provider: Provider, op: &OpId) {
        (self.inner.notices)(AccountNotice::Failed {
            provider: Some(provider),
            detail: format!(
                "account operation {} stays pending and its places stay fenced until a later \
                 pass settles it",
                op.0
            ),
        })
        .await;
    }

    pub fn rotation_views(&self) -> &Events<Provider> {
        &self.rotation_views
    }

    pub(crate) fn changed(&self, provider: Provider) {
        self.inner.events.publish(AccountsChanged {
            provider: provider.harness(),
        });
    }

    async fn failed(&self, provider: Provider, error: &AccountsError) {
        (self.inner.notices)(AccountNotice::Failed {
            provider: Some(provider),
            detail: error.to_string(),
        })
        .await;
    }
}

async fn detached<T: Send + 'static>(
    work: impl Future<Output = Result<T, AccountsError>> + Send + 'static,
) -> Result<T, AccountsError> {
    tokio::spawn(work).await.map_err(|error| {
        AccountsError::Backend(BackendError::new(
            ErrorCode::Internal,
            format!("the account work stopped: {error}"),
        ))
    })?
}

#[derive(Clone)]
struct Op {
    ops: AccountOperations,
    provider: Provider,
    kind: OperationKind,
    guard: Arc<AccountsGuard>,
    state: Arc<Mutex<OpState>>,
}

#[derive(Default)]
struct OpState {
    wait_for_finish: bool,
    activation_target: Option<(String, String)>,
    activation_confirmed: bool,
    id: Option<OpId>,
    wrote: bool,
    cleared: Vec<Cleared>,
    places: Vec<String>,
    opencode_identity: Option<String>,
}

impl Op {}
