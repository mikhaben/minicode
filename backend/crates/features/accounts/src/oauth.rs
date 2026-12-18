use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use hyper::http::Method;
use serde_json::{Map, Value};

use super::{AccountEvents, AccountsChanged, AccountsModule};
use minicode_harness::api::accounts::UnnamedLogin;
use minicode_harness::api::json_text::JsonObjectText;
use minicode_kernel::LogCause;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::testing;
use minicode_platform::http::{HttpOutcome, HttpRequest};
use minicode_protocol::accounts::{AccountIdentity, AccountsKeepAlive};
use minicode_runtime::{Registrar, WorkFence};

use super::Provider;
use super::error::AccountsError;
use super::http::{RESPONSE_BYTES, claude_profile, header, https};
use super::identity::{claude_organization, claude_plan, object, text};
use super::journal::{JournalEntry, OperationKind};
use super::manager::{AccountsGuard, AccountsLock, CredentialManager};
use super::notices::{AccountNotice, NoticeSink};
use super::operations::{Pool, RefreshLocked, RefreshOutcome, annotated, conflict, in_place};
use super::places::{PI, places};
use super::reconcile::Reconciler;
use super::records::{
    Credential, CredentialExt, HarnessMark, Record, RecordKind, new_record, token_digest,
};
use super::slots::{slot, stamp};
use super::snapshot::PlaceWatch;
use super::store::SecretSlot;
use super::sweep::Sweeper;
use super::usage::{response_limit, retry_after};

pub(crate) const CLAUDE_TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
pub(crate) const CLAUDE_CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";

pub(crate) const CODEX_TOKEN_URL: &str = "https://auth.openai.com/oauth/token";
pub(crate) const CODEX_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";

pub(crate) const REFRESH_TIMEOUT: Duration = Duration::from_secs(30);

const CLAUDE_EXPIRY_MARGIN_S: f64 = 300.0;

pub(crate) const PROFILE_TIMEOUT: Duration = Duration::from_secs(15);

const IDENTIFY_EVERY_MS: i64 = 3_600_000;

const AFTER_INTENT: &str = "accounts.refresh.after_intent";

const AFTER_SECRET: &str = "accounts.refresh.after_secret";

pub(crate) mod google;
mod reply;
pub(crate) use google::{GOOGLE_CLIENT_ID, GOOGLE_CLIENT_SECRET, GOOGLE_TOKEN_URL};
use reply::{Classified, Tokens, classify};

fn refresh_request(provider: Provider, refresh: &str) -> Option<HttpRequest> {
    let (url, content_type, body) = match provider {
        Provider::Claude => {
            let mut body = Map::new();
            body.insert("client_id".to_owned(), CLAUDE_CLIENT_ID.into());
            body.insert("grant_type".to_owned(), "refresh_token".into());
            body.insert("refresh_token".to_owned(), refresh.into());
            (
                CLAUDE_TOKEN_URL,
                "application/json",
                Value::Object(body).to_string(),
            )
        }
        Provider::Codex => (
            CODEX_TOKEN_URL,
            "application/x-www-form-urlencoded",
            format!(
                "grant_type=refresh_token&refresh_token={}&client_id={}",
                form_value(refresh),
                form_value(CODEX_CLIENT_ID)
            ),
        ),
        Provider::Antigravity => return Some(google::google_refresh_request(refresh)),
        Provider::Opencode => return None,
    };
    Some(https(
        Method::POST,
        url,
        vec![
            header("Accept", "application/json"),
            header("Content-Type", content_type),
        ],
        Some(body),
        REFRESH_TIMEOUT,
        RESPONSE_BYTES,
    ))
}

pub(crate) fn claude_lifetime_ms(expires_in: f64) -> i64 {
    ((expires_in - CLAUDE_EXPIRY_MARGIN_S).max(0.0) * 1000.0).trunc() as i64
}

pub(crate) fn form_value(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'*' | b'-' | b'.' | b'_' => encoded.push(char::from(byte)),
            byte if byte.is_ascii_alphanumeric() => encoded.push(char::from(byte)),
            b' ' => encoded.push('+'),
            byte => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

fn with_tokens(
    credential: &Credential,
    tokens: &Tokens,
    now: i64,
) -> Result<Credential, AccountsError> {
    let bad = |_| AccountsError::BadCredential { what: "credential" };
    match credential {
        Credential::ClaudeOauth {
            blob,
            oauth_account,
        } => {
            let mut root = JsonObjectText::parse(blob.as_str()).map_err(bad)?;
            let mut held = root
                .object("claudeAiOauth")
                .ok_or(AccountsError::BadCredential { what: "credential" })?;
            held.set_value("accessToken", &tokens.access.as_str().into())
                .map_err(bad)?;
            if let Some(refresh) = &tokens.refresh {
                held.set_value("refreshToken", &refresh.as_str().into())
                    .map_err(bad)?;
            }
            let expires_at = now.saturating_add(claude_lifetime_ms(tokens.expires_in));
            held.set_value("expiresAt", &expires_at.into())
                .map_err(bad)?;
            root.set_raw("claudeAiOauth", held.as_str()).map_err(bad)?;
            Ok(Credential::ClaudeOauth {
                blob: root.into_string(),
                oauth_account: oauth_account.clone(),
            })
        }
        Credential::CodexAuth { auth_json } => {
            let mut root = JsonObjectText::parse(auth_json.as_str()).map_err(bad)?;
            let mut held = root
                .object("tokens")
                .ok_or(AccountsError::BadCredential { what: "credential" })?;
            held.set_value("access_token", &tokens.access.as_str().into())
                .map_err(bad)?;
            if let Some(refresh) = &tokens.refresh {
                held.set_value("refresh_token", &refresh.as_str().into())
                    .map_err(bad)?;
            }
            if let Some(id_token) = &tokens.id_token {
                held.set_value("id_token", &id_token.as_str().into())
                    .map_err(bad)?;
            }
            root.set_raw("tokens", held.as_str()).map_err(bad)?;
            root.set_value("last_refresh", &stamp(now).into())
                .map_err(bad)?;
            Ok(Credential::CodexAuth {
                auth_json: root.into_string(),
            })
        }
        Credential::Token { .. } => Err(conflict(
            "nothing_to_refresh",
            "A token has nothing to refresh",
        )),
        Credential::AntigravityOauth { token_json } => google::with_google_tokens(
            token_json,
            &tokens.access,
            tokens.refresh.as_deref(),
            tokens.expires_in,
            tokens.id_token.as_deref(),
            now,
        ),
    }
}

pub struct RefreshDeps {
    pub pool: Pool,
    pub lock: AccountsLock,
    pub manager: CredentialManager,
    pub reconciler: Reconciler,
    pub fence: WorkFence,
    pub events: AccountEvents,
    pub notices: NoticeSink,
}

#[derive(Clone)]
pub struct Refresher {
    inner: Arc<Inner>,
}

struct Inner {
    deps: RefreshDeps,
    identified: Mutex<HashMap<String, i64>>,
    backoff: Mutex<HashMap<String, Hold>>,
    sweeper: Sweeper,
    places: PlaceWatch,
}

#[derive(Debug, Clone, Copy)]
struct Hold {
    next_at: i64,
    wait_ms: i64,
}

const DECLINED_FIRST_MS: i64 = 60_000;

const DECLINED_MAX_MS: i64 = 3_600_000;

impl Refresher {
    pub fn new(deps: RefreshDeps) -> Refresher {
        Refresher {
            inner: Arc::new(Inner {
                deps,
                identified: Mutex::default(),
                backoff: Mutex::default(),
                sweeper: Sweeper::default(),
                places: PlaceWatch::default(),
            }),
        }
    }

    pub(crate) fn deps(&self) -> &RefreshDeps {
        &self.inner.deps
    }

    pub(crate) fn bind_usage(&self, usage: super::usage::UsageIngress) {
        self.inner.places.bind_usage(usage);
    }

    fn backoff(&self) -> MutexGuard<'_, HashMap<String, Hold>> {
        self.inner
            .backoff
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn back_off(&self, account_id: &str, asked: Option<i64>, now: i64) {
        let mut backoff = self.backoff();
        let wait_ms = match asked {
            Some(at) => at.saturating_sub(now).max(0),
            None => backoff.get(account_id).map_or(DECLINED_FIRST_MS, |hold| {
                hold.wait_ms
                    .saturating_mul(2)
                    .clamp(DECLINED_FIRST_MS, DECLINED_MAX_MS)
            }),
        };
        backoff.insert(
            account_id.to_owned(),
            Hold {
                next_at: now.saturating_add(wait_ms),
                wait_ms,
            },
        );
    }

    fn pool(&self) -> &Pool {
        &self.inner.deps.pool
    }

    pub(crate) async fn refresh_record_locked(
        &self,
        _held: &AccountsGuard,
        provider: Provider,
        account_id: &str,
        force: bool,
    ) -> Result<RefreshOutcome, AccountsError> {
        let pool = self.pool();
        let mut record = pool.record(provider, account_id).await?;
        let credential = match (record.kind, pool.parked(provider, account_id).await?) {
            (RecordKind::Oauth, Some(credential)) => credential,
            _ => {
                return Err(conflict(
                    "nothing_to_refresh",
                    "This account holds no OAuth login to refresh",
                ));
            }
        };
        let parked = |error: AccountsError| match error {
            AccountsError::BadCredential { .. } => AccountsError::PlaceUnreadable {
                message: format!("The parked credential of account {account_id} is unreadable"),
            },
            other => other,
        };
        let now = pool.now();
        let expired = credential
            .expires_at()
            .map_err(AccountsError::from)
            .map_err(parked)?
            .is_some_and(|expiry| expiry <= now);
        if !force && !record.refresh_uncertain && !expired {
            return Ok(RefreshOutcome::NotDue);
        }
        if (!force || provider == Provider::Claude)
            && self
                .backoff()
                .get(account_id)
                .is_some_and(|hold| now < hold.next_at)
        {
            return Ok(RefreshOutcome::NotDue);
        }
        if record.refresh_uncertain && record.refresh_retried {
            return Err(conflict(
                "reconnect_needed",
                "This login needs to be reconnected",
            ));
        }
        if self.refresh_pending(account_id).await? {
            return Err(conflict(
                "refresh_pending",
                "An earlier refresh of this login hasn't been settled yet; try again after the \
                 next account pass",
            ));
        }
        let secrets = credential
            .secrets()
            .map_err(AccountsError::from)
            .map_err(parked)?;
        if self.held_elsewhere(provider, &record, &credential).await? {
            return Ok(RefreshOutcome::NotDue);
        }
        let Some(request) = secrets
            .refresh
            .as_deref()
            .and_then(|refresh| refresh_request(provider, refresh))
        else {
            return Err(conflict(
                "no_refresh_token",
                "This login has no refresh token",
            ));
        };
        let op = pool
            .journal
            .begin(OperationKind::Refresh, provider, &[])
            .await?;
        pool.journal
            .note(
                &op,
                JournalEntry::Refreshing {
                    account_id: account_id.to_owned(),
                    fingerprint: credential.fingerprint().map_err(parked)?,
                },
            )
            .await?;
        let prior = (record.refresh_uncertain, record.refresh_retried);
        if record.refresh_uncertain {
            record.refresh_retried = true;
        }
        record.refresh_uncertain = true;
        pool.store.save(&record).await?;
        let _ = tokio::task::spawn_blocking(|| testing::pause(AFTER_INTENT)).await;
        let mut restriction = None;
        let mut response_retry = None;
        let answer = match pool.env.http.send(request).await {
            Ok(outcome) => {
                let received_at = pool.now();
                if let HttpOutcome::Response {
                    status,
                    body,
                    headers,
                } = &outcome
                    && !(200..300).contains(status)
                {
                    if provider == Provider::Claude {
                        restriction = super::provider_error::Restriction::parse(body);
                    }
                    response_retry = retry_after(headers, received_at);
                }
                classify(outcome, received_at)
            }
            Err(limit) => {
                tracing::warn!(
                    event = "accounts.refresh_answer",
                    subsystem = "accounts",
                    outcome = "error",
                    error_kind = "limit.http_response_bytes",
                    max = limit.max as u64,
                    asked_for = limit.actual as u64,
                    "a refresh answer couldn't be read: {}",
                    response_limit(limit)
                );
                Classified::Ambiguous
            }
        };
        let outcome = match answer {
            Classified::Tokens(tokens) => {
                let refreshed = with_tokens(&credential, &tokens, now).map_err(parked)?;
                let old = credential
                    .identity_key()
                    .map_err(AccountsError::from)
                    .map_err(parked)?;
                let next = refreshed
                    .identity_key()
                    .map_err(AccountsError::from)
                    .map_err(parked)?;
                let changed_owner = match (&old, &next) {
                    (Some(old), Some(next)) => {
                        old != next && next.split('/').next() != Some(old.as_str())
                    }
                    _ => false,
                };
                if changed_owner {
                    record.refresh_uncertain = true;
                    record.refresh_retried = true;
                    pool.store.save(&record).await?;
                    RefreshOutcome::Failed
                } else {
                    pool.store
                        .write_secret(provider, account_id, SecretSlot::Credential, &refreshed)
                        .await?;
                    let _ = tokio::task::spawn_blocking(|| testing::pause(AFTER_SECRET)).await;
                    record.identity = refreshed
                        .identity()
                        .map_err(parked)?
                        .or(record.identity.take());
                    record.expires_at = refreshed
                        .expires_at()
                        .map_err(AccountsError::from)
                        .map_err(parked)?;
                    record.refresh_uncertain = false;
                    record.refresh_retried = false;
                    record.refreshed_at = Some(now);
                    pool.store.save(&record).await?;
                    self.backoff().remove(account_id);
                    RefreshOutcome::Refreshed
                }
            }
            Classified::Declined(asked) => {
                (record.refresh_uncertain, record.refresh_retried) = prior;
                pool.store.save(&record).await?;
                self.back_off(account_id, asked, now);
                RefreshOutcome::Declined
            }
            Classified::Rejected(asked) => {
                if !prior.0 {
                    (record.refresh_uncertain, record.refresh_retried) = prior;
                }
                pool.store.save(&record).await?;
                self.back_off(account_id, asked, now);
                if prior.0 {
                    RefreshOutcome::Failed
                } else {
                    RefreshOutcome::Declined
                }
            }
            Classified::Final => {
                record.refresh_uncertain = true;
                record.refresh_retried = true;
                pool.store.save(&record).await?;
                self.backoff().remove(account_id);
                RefreshOutcome::Failed
            }
            Classified::Ambiguous => {
                response_retry =
                    response_retry.max(Some(pool.now().saturating_add(DECLINED_MAX_MS)));
                RefreshOutcome::Failed
            }
        };
        pool.journal.finish(&op).await?;
        if let Some(at) = response_retry {
            self.back_off(account_id, Some(at), now);
        }
        if let Some(restriction) = restriction {
            let retry_at = self.backoff().get(account_id).map(|hold| hold.next_at);
            pool.store
                .note_restriction(&record, restriction, retry_at)
                .await?;
            self.failed(
                provider,
                &AccountsError::Backend(
                    BackendError::new(ErrorCode::Forbidden, restriction.message())
                        .with_reason(restriction.code()),
                ),
            )
            .await;
        }
        Ok(outcome)
    }

    pub(crate) async fn renew_parked_google(
        &self,
        account_id: &str,
        expected: &Credential,
    ) -> Result<Option<Credential>, AccountsError> {
        let deps = self.deps();
        let provider = Provider::Antigravity;
        let _work = deps
            .fence
            .admit(super::WORK_ACCOUNT_REFRESH, "antigravity.usage.refresh")
            .await?;
        let held = deps.lock.lock().await;
        deps.manager.require(&held)?;
        let record = deps.pool.record(provider, account_id).await?;
        if record.refresh_uncertain
            || self
                .retry_at(account_id)
                .is_some_and(|at| deps.pool.now() < at)
            || deps
                .pool
                .journal
                .pending()
                .await?
                .iter()
                .any(|op| op.involves(&record))
            || deps.pool.parked(provider, account_id).await?.as_ref() != Some(expected)
        {
            return Ok(None);
        }
        let outcome = self
            .refresh_record_locked(&held, provider, account_id, true)
            .await?;
        if matches!(outcome, RefreshOutcome::Refreshed | RefreshOutcome::Failed) {
            self.changed(provider);
        }
        if outcome == RefreshOutcome::Refreshed {
            deps.pool.parked(provider, account_id).await
        } else {
            Ok(None)
        }
    }

    async fn refresh_pending(&self, account_id: &str) -> Result<bool, AccountsError> {
        Ok(self
            .pool()
            .journal
            .pending()
            .await?
            .iter()
            .filter(|row| row.kind == OperationKind::Refresh)
            .flat_map(|row| &row.entries)
            .any(|entry| {
                matches!(entry, JournalEntry::Refreshing { account_id: id, .. } if id == account_id)
            }))
    }

    async fn held_elsewhere(
        &self,
        provider: Provider,
        record: &Record,
        credential: &Credential,
    ) -> Result<bool, AccountsError> {
        let pool = self.pool();
        let secrets = credential.secrets()?;
        let mut records = pool.records(provider).await?;
        if provider == Provider::Claude
            && let (Some(access), Some(refresh)) = (&secrets.access, &secrets.refresh)
            && let Some(own) = records.iter_mut().find(|r| r.id == record.id)
        {
            own.harness_marks.push(HarnessMark {
                place_id: PI.to_owned(),
                access_sha: token_digest(access),
                refresh_sha: token_digest(refresh),
            });
        }
        for place in places(&pool.env, provider).await? {
            let target = slot(&pool.env, provider, &place.id, &records)?;
            let held = match target.read().await {
                Ok(login) => login.map(|login| login.secrets()).transpose(),
                Err(error) => Err(error),
            }
            .map_err(AccountsError::from);
            let held = match held {
                Ok(held) => held.map(|held| [held.access, held.refresh]),
                Err(error) => {
                    let unreadable = || {
                        annotated(
                            error,
                            format!(
                                "Cannot refresh while the login in {} is unreadable",
                                pool.label(provider, &place.id)
                            ),
                        )
                    };
                    match target.held_secrets().await {
                        Ok(held) => held,
                        Err(_) => return Err(unreadable()),
                    }
                }
            };
            if held.is_some_and(|[access, refresh]| {
                access == secrets.access && refresh == secrets.refresh
            }) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(crate) async fn keep_alive_locked(
        &self,
        held: &AccountsGuard,
        provider: Provider,
    ) -> Result<bool, AccountsError> {
        if !Provider::OAUTH.contains(&provider) {
            return Ok(false);
        }
        let pool = self.pool();
        let pending = pool.journal.pending().await?;
        let mut changed = false;
        for record in pool.records(provider).await? {
            let reconnect = record.refresh_uncertain && record.refresh_retried;
            if record.kind != RecordKind::Oauth
                || reconnect
                || pending.iter().any(|op| op.involves(&record))
            {
                continue;
            }
            match pool.parked(provider, &record.id).await {
                Ok(Some(_)) => {}
                Ok(None) => continue,
                Err(error) => {
                    self.failed(provider, &error).await;
                    continue;
                }
            }
            match self
                .refresh_record_locked(held, provider, &record.id, false)
                .await
            {
                Ok(RefreshOutcome::Refreshed | RefreshOutcome::Failed) => changed = true,
                Ok(RefreshOutcome::NotDue | RefreshOutcome::Declined) => {}
                Err(error) => self.failed(provider, &error).await,
            }
        }
        match self.resolve_pi_identity(provider).await {
            Ok(named) => changed |= named,
            Err(error) => self.failed(provider, &error).await,
        }
        match google::resolve_antigravity_identity(self, provider).await {
            Ok(named) => changed |= named,
            Err(error) => self.failed(provider, &error).await,
        }
        Ok(changed)
    }

    pub(crate) async fn keep_alive(&self, provider: Provider) -> Result<bool, AccountsError> {
        let refresher = self.clone();
        detached(async move {
            let deps = refresher.deps();
            let label = format!("{}.keepAlive", provider.as_str());
            let _work = deps
                .fence
                .admit(super::WORK_ACCOUNT_REFRESH, &label)
                .await?;
            let guard = deps.lock.lock().await;
            deps.manager.require(&guard)?;
            refresher.retry_reconcile(&guard, provider).await;
            refresher.keep_alive_locked(&guard, provider).await
        })
        .await
    }

    pub(crate) async fn heartbeat_step(&self, provider: Provider) {
        let deps = self.deps();
        let label = format!("{}.heartbeat", provider.as_str());
        let Ok(_work) = deps.fence.admit(super::WORK_ACCOUNT_REFRESH, &label).await else {
            return;
        };
        let guard = deps.lock.lock().await;
        if deps.manager.require(&guard).is_err() {
            return;
        }
        self.retry_reconcile(&guard, provider).await;
        let refreshed = match self.keep_alive_locked(&guard, provider).await {
            Ok(changed) => changed,
            Err(error) => {
                self.failed(provider, &error).await;
                false
            }
        };
        let swept = match self.sweep_locked(&guard, provider).await {
            Ok(changed) => changed,
            Err(error) => {
                self.failed(provider, &error).await;
                false
            }
        };
        let moved = self
            .inner
            .places
            .moved(self.pool(), provider, &guard)
            .await
            .unwrap_or_else(|error| {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "accounts.places_watch",
                    subsystem = "accounts",
                    outcome = "error",
                    provider = provider.as_str(),
                    "the heartbeat couldn't compare the logins in their places: {error}"
                );
                false
            });
        drop(guard);
        if refreshed || swept || moved {
            self.changed(provider);
            self.inner.places.reread_failed_usage(provider).await;
        }
    }

    pub(crate) async fn sweep_locked(
        &self,
        _held: &AccountsGuard,
        provider: Provider,
    ) -> Result<bool, AccountsError> {
        self.inner.sweeper.sweep(self.pool(), provider).await
    }

    async fn retry_reconcile(&self, held: &AccountsGuard, provider: Provider) {
        let touched: HashSet<Provider> = match self.pool().journal.pending().await {
            Ok(rows) => rows.iter().map(|row| row.provider).collect(),
            Err(_) => HashSet::new(),
        };
        if let Err(error) = self.deps().reconciler.reconcile(held).await {
            self.failed(provider, &error).await;
        }
        for touched in touched {
            self.changed(touched);
        }
    }

    async fn resolve_pi_identity(&self, provider: Provider) -> Result<bool, AccountsError> {
        if provider != Provider::Claude {
            return Ok(false);
        }
        let pool = self.pool();
        let pooled = pool.records(provider).await?;
        let held = match slot(&pool.env, provider, PI, &pooled) {
            Ok(held) => held,
            Err(AccountsError::UnknownPlace { .. }) => return Ok(false),
            Err(error) => return Err(error),
        };
        let Some(UnnamedLogin {
            access,
            refresh,
            expires_at,
        }) = held.unnamed_login().await?
        else {
            return Ok(false);
        };
        let now = pool.now();
        if expires_at.is_some_and(|expires_at| expires_at <= now) {
            return Ok(false);
        }
        let (access_sha, refresh_sha) = (token_digest(&access), token_digest(&refresh));
        {
            let mut identified = self.identified();
            if identified
                .get(&access_sha)
                .is_some_and(|at| now.saturating_sub(*at) < IDENTIFY_EVERY_MS)
            {
                return Ok(false);
            }
            identified.insert(access_sha.clone(), now);
        }
        let answer = pool
            .env
            .http
            .send(claude_profile(&access, PROFILE_TIMEOUT))
            .await;
        let (status, body) = match answer {
            Ok(HttpOutcome::Response { status, body, .. }) => (status, body),
            Ok(_) => return Ok(false),
            Err(limit) => {
                tracing::warn!(
                    event = "accounts.profile_answer",
                    subsystem = "accounts",
                    outcome = "error",
                    error_kind = "limit.http_response_bytes",
                    max = limit.max as u64,
                    asked_for = limit.actual as u64,
                    "a Claude profile answer couldn't be read: {}",
                    response_limit(limit)
                );
                return Ok(false);
            }
        };
        if !(200..300).contains(&status) {
            if let Some(restriction) = super::provider_error::Restriction::parse(&body) {
                return Err(AccountsError::Backend(
                    BackendError::new(ErrorCode::Forbidden, restriction.message())
                        .with_reason(restriction.code()),
                ));
            }
            return Ok(false);
        }
        let Some((key, identity)) = parse_claude_profile(&body) else {
            return Ok(false);
        };
        let mut tokens = Map::new();
        tokens.insert("accessToken".to_owned(), access.as_str().into());
        tokens.insert("refreshToken".to_owned(), refresh.as_str().into());
        let mut blob = Map::new();
        blob.insert("claudeAiOauth".to_owned(), Value::Object(tokens));
        let named = Credential::ClaudeOauth {
            blob: Value::Object(blob).to_string(),
            oauth_account: claude_oauth_account(&key, &identity),
        };
        let mut record = match pooled
            .iter()
            .find(|r| r.kind == RecordKind::Oauth && r.identity_key == key)
        {
            Some(record) => record.clone(),
            None => new_record(uuid::Uuid::new_v4().to_string(), provider, &named, now)
                .map_err(in_place(PI))?,
        };
        for mut other in pooled {
            if other.id != record.id && other.harness_marks.iter().any(|m| m.place_id == PI) {
                other.harness_marks.retain(|m| m.place_id != PI);
                pool.store.save(&other).await?;
            }
        }
        record.identity = Some(identity);
        record.harness_marks.retain(|m| m.place_id != PI);
        record.harness_marks.push(HarnessMark {
            place_id: PI.to_owned(),
            access_sha,
            refresh_sha,
        });
        pool.store.save(&record).await?;
        Ok(true)
    }

    fn identified(&self) -> MutexGuard<'_, HashMap<String, i64>> {
        self.inner
            .identified
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn changed(&self, provider: Provider) {
        self.deps().events.publish(AccountsChanged {
            provider: provider.harness(),
        });
    }

    async fn failed(&self, provider: Provider, error: &AccountsError) {
        (self.deps().notices)(AccountNotice::Failed {
            provider: Some(provider),
            detail: error.to_string(),
        })
        .await;
    }
}

#[async_trait]
impl RefreshLocked for Refresher {
    fn retry_at(&self, account_id: &str) -> Option<i64> {
        self.backoff().get(account_id).map(|hold| hold.next_at)
    }

    async fn refresh_locked(
        &self,
        held: &AccountsGuard,
        provider: Provider,
        account_id: &str,
    ) -> Result<RefreshOutcome, AccountsError> {
        let label = format!("{}.activate.refresh", provider.as_str());
        let _work = self
            .deps()
            .fence
            .lease_admitted(super::WORK_ACCOUNT_REFRESH, &label)
            .await;
        self.refresh_record_locked(held, provider, account_id, true)
            .await
    }
}

pub(crate) fn claude_oauth_account(key: &str, identity: &AccountIdentity) -> String {
    let mut ids = key.split('/');
    let account = ids.next().unwrap_or_default();
    let organization = ids.next().unwrap_or_default();
    let mut oauth_account = Map::new();
    oauth_account.insert("accountUuid".to_owned(), account.into());
    oauth_account.insert("organizationUuid".to_owned(), organization.into());
    oauth_account.insert("emailAddress".to_owned(), identity.email.clone().into());
    oauth_account.insert("displayName".to_owned(), identity.name.clone().into());
    oauth_account.insert(
        "organizationType".to_owned(),
        identity
            .plan
            .as_ref()
            .map(|plan| format!("claude_{}", plan.to_lowercase()))
            .into(),
    );
    oauth_account.insert(
        "organizationName".to_owned(),
        identity.organization.clone().into(),
    );
    Value::Object(oauth_account).to_string()
}

pub(crate) fn parse_claude_profile(raw: &[u8]) -> Option<(String, AccountIdentity)> {
    let root = match serde_json::from_slice::<Value>(raw).ok()? {
        Value::Object(root) => root,
        _ => return None,
    };
    let value = |part: &str, keys: &[&str]| {
        for source in [object(root.get(part)), Some(&root)].into_iter().flatten() {
            for key in keys {
                if let Some(found) = text(source.get(*key)) {
                    return Some(found);
                }
            }
        }
        None
    };
    let account = value("account", &["uuid", "accountUuid", "account_uuid"])?;
    let organization = value(
        "organization",
        &["uuid", "organizationUuid", "organization_uuid"],
    )?;
    let plan = claude_plan(
        value("organization", &["rateLimitTier", "rate_limit_tier"]),
        value(
            "organization",
            &["organizationType", "organization_type", "plan"],
        ),
    );
    Some((
        format!("{account}/{organization}"),
        AccountIdentity {
            email: value("account", &["emailAddress", "email_address", "email"]),
            name: value(
                "account",
                &[
                    "displayName",
                    "display_name",
                    "name",
                    "fullName",
                    "full_name",
                ],
            ),
            plan,
            organization: claude_organization(&root),
        },
    ))
}

pub(crate) fn keep_alive_api(api: &mut Registrar<AccountsModule>) {
    api.method::<AccountsKeepAlive, _, _>(|m, _ctx, params| async move {
        let provider = super::wire_provider(params.provider)?;
        if provider == Provider::Opencode {
            m.ops.forget_opencode_read();
        }
        if m.refresher.keep_alive(provider).await? {
            m.refresher.changed(provider);
        }
        Ok(m.ops.snapshot(provider).await?)
    });
}

async fn detached<T: Send + 'static>(
    work: impl Future<Output = Result<T, AccountsError>> + Send + 'static,
) -> Result<T, AccountsError> {
    tokio::spawn(work).await.map_err(|error| {
        AccountsError::Backend(BackendError::new(
            ErrorCode::Internal,
            format!("the account pass stopped: {error}"),
        ))
    })?
}

#[cfg(test)]
mod tests;
