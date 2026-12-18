use minicode_kernel::LogCause;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, UNIX_EPOCH};

use async_trait::async_trait;
use bytes::Bytes;
use futures::FutureExt;
use futures::future::{BoxFuture, Shared};
use hyper::http::Method;
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use minicode_harness::admission::{NATIVE_PLACE, OccupantOwner, RunControl};
use minicode_harness::api::accounts::NoHeldLogin;
use minicode_harness::api::{
    CodeSignIn, Harness, HarnessError, PROBE_DISCOVERY, PROBE_REQUEST, ProbeSpawn,
};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::testing;
use minicode_platform::http::{HttpOutcome, HttpReadLimit, HttpRequest};
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::HarnessId;
use minicode_protocol::accounts::{
    AccountIdentity, AccountProvider, LimitWindow, LimitWindowKind, PiUsageProvider, UsageFailure,
    UsageFailureReason, UsageFetch, UsageGet, UsageReport, UsageResult, UsageSource, UsageTopic,
};
use minicode_runtime::{Events, Registrar, TopicItem, WorkFence};

use super::cli::{AccountCli, harness_error, place_login, token_for_place};
use super::env::AccountsEnv;
use super::error::{AccountsError, Refusal};
use super::http::{OAUTH_BETA, RESPONSE_BYTES, bearer, claude_profile, header, https};
use super::identity::{codex_plan_label, object, text};
use super::manager::AccountsLock;
use super::meters::{self, Meters};
use super::operations::active_here;
use super::operations::{Pool, ProbeToken, TokenProbe};
use super::places::PI;
use super::records::{Credential, Record, RecordKind, bare_token, token_digest};
use super::slots::{slot, stamp};
use super::{AccountsModule, Provider};

mod agent;
mod binding;
pub(crate) use binding::PlaceObservation;
mod capacity;
pub use capacity::ActiveCapacity;
mod antigravity;
mod antigravity_cloud;
#[cfg(test)]
mod antigravity_tests;
use antigravity::GoogleCustody;
pub(crate) use antigravity::{PrivateHome, google_offered_resets};
pub(crate) use antigravity_cloud::fetch_google_plan;
mod claude;
use claude::{ClaudeProbe, OAUTH_USAGE_WITHOUT_RESETS_URL, claude_probe};
mod codex;
use codex::codex_usage;
mod failures;
use failures::*;
mod opencode;
use opencode::{go_usage, opencode_go_usage};
mod identity;
mod moved_logins;
#[cfg(test)]
mod recovery_tests;
mod stream;
pub use stream::{UsageIngress, UsageStream};
mod pi;
mod service;

pub(crate) use pi::pi_provider;
use pi::*;

const OAUTH_USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage?cedar_ember=1";
pub(crate) const CLAUDE_USER_AGENT: &str = "claude-cli/2.1.330 (external, cli)";
pub(crate) const APP_USER_AGENT: &str = "minicode";

const CODEX_USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";
const CODEX_CREDITS_URL: &str = "https://chatgpt.com/backend-api/wham/rate-limit-reset-credits";
const CLAUDE_MESSAGES_URL: &str = "https://api.anthropic.com/v1/messages";
const CODEX_WHOAMI_URL: &str =
    "https://auth.openai.com/api/accounts/v1/user-auth-credential/whoami";
const OPENCODE_GO_USAGE_URL: &str = "https://opencode.ai/zen/go/v1/usage";
const GOOGLE_QUOTA_URL: &str = "https://aicode.googleapis.com/v1alpha:fetchQuotaStatus";
const GEMINI_MODELS_URL: &str =
    "https://generativelanguage.googleapis.com/v1beta/models?pageSize=1";
const GEMINI_KEY_QUOTA: &str = "A Gemini API key has no Antigravity plan quota; Google shows its project's rate limits in AI Studio";

pub(crate) const USAGE_TIMEOUT: Duration = Duration::from_secs(10);
const CREDITS_TIMEOUT: Duration = Duration::from_secs(15);

const PROBE_MODEL: &str = "claude-haiku-4-5-20251001";
const PROBE_SYSTEM: &str = "You are Claude Code, Anthropic's official CLI for Claude.";
const ANTHROPIC_VERSION: &str = "2023-06-01";
const UNIFIED: &str = "anthropic-ratelimit-unified-";

const JS_DATE_MS: i64 = 8_640_000_000_000_000;

#[derive(Clone, Copy)]
enum Brand {
    Claude,
    Codex,
    OpencodeGo,
    Google,
}

impl Brand {
    fn of(provider: Provider) -> Brand {
        match provider {
            Provider::Claude => Brand::Claude,
            Provider::Codex => Brand::Codex,
            Provider::Opencode => Brand::OpencodeGo,
            Provider::Antigravity => Brand::Google,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Brand::Claude => "Claude",
            Brand::Codex => "Codex",
            Brand::OpencodeGo => "OpenCode Go",
            Brand::Google => "Google",
        }
    }
}

#[derive(Debug, Clone)]
struct Read {
    usage: UsageReport,
    failed: bool,
    restriction: Option<super::provider_error::Restriction>,
    resets_read: ResetsRead,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum ResetsRead {
    Answered,
    NotAsked,
    Unanswered,
    Refused,
}

#[derive(Clone, Copy, PartialEq)]
enum Miss {
    Failed,
    NoUsage,
}

fn missed(miss: Miss, reason: UsageFailureReason, message: &str) -> Read {
    Read {
        usage: report(
            Meters::default(),
            Some(UsageFailure {
                reason,
                message: message.to_owned(),
            }),
        ),
        failed: miss == Miss::Failed,
        restriction: None,
        resets_read: ResetsRead::NotAsked,
    }
}

fn restricted(restriction: super::provider_error::Restriction) -> Read {
    let mut read = missed(
        Miss::Failed,
        UsageFailureReason::AccountRestricted,
        restriction.message(),
    );
    read.restriction = Some(restriction);
    read
}

fn answered(meters: Result<Meters, &str>, empty: &str) -> Read {
    match meters {
        Ok(meters) if !meters.is_empty() => Read {
            usage: report(meters, None),
            failed: false,
            restriction: None,
            resets_read: ResetsRead::Answered,
        },
        Ok(_) => missed(Miss::NoUsage, UsageFailureReason::NotReported, empty),
        Err(message) => missed(
            Miss::Failed,
            UsageFailureReason::UnexpectedResponse,
            message,
        ),
    }
}

fn report(meters: Meters, failure: Option<UsageFailure>) -> UsageReport {
    UsageReport {
        windows: meters.windows,
        resets: meters.resets,
        failure,
        fetched_at: None,
        retry_at: None,
        identity_key: None,
    }
}

fn retry_from(mut read: Read, env: &AccountsEnv, headers: &[(String, String)]) -> Read {
    read.usage.retry_at = retry_after(headers, env.clock.now_ms());
    read
}

pub(crate) fn retry_after(headers: &[(String, String)], now: i64) -> Option<i64> {
    let value = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("retry-after"))?
        .1
        .trim();
    if let Ok(seconds) = value.parse::<i64>() {
        return now.checked_add(seconds.checked_mul(1000)?);
    }
    let at = httpdate::parse_http_date(value).ok()?;
    Some(match at.duration_since(UNIX_EPOCH) {
        Ok(since) => i64::try_from(since.as_millis()).unwrap_or(i64::MAX),
        Err(before) => -i64::try_from(before.duration().as_millis()).unwrap_or(i64::MAX),
    })
}

fn get(url: &str, headers: Vec<(String, String)>, timeout: Duration) -> HttpRequest {
    https(Method::GET, url, headers, None, timeout, RESPONSE_BYTES)
}

fn success(status: u16) -> bool {
    (200..300).contains(&status)
}

fn body_text(body: &Bytes) -> String {
    String::from_utf8_lossy(body).into_owned()
}

enum Reply {
    Response {
        status: u16,
        body: Bytes,
        headers: Vec<(String, String)>,
    },
    Failed(String),
    TooLong(String),
}

pub(crate) fn response_limit(limit: HttpReadLimit) -> String {
    format!(
        "the answer is too long: response_bytes={}, asked for {}",
        limit.max, limit.actual
    )
}

async fn send(env: &AccountsEnv, request: HttpRequest) -> Reply {
    match env.http.send(request).await {
        Ok(HttpOutcome::Response {
            status,
            body,
            headers,
        }) => Reply::Response {
            status,
            body,
            headers,
        },
        Ok(HttpOutcome::Declined(detail) | HttpOutcome::Ambiguous(detail)) => Reply::Failed(detail),
        Err(limit) => Reply::TooLong(response_limit(limit)),
    }
}

async fn claude_oauth_usage(
    env: &AccountsEnv,
    access: &str,
    personal: bool,
    ask_inventory: bool,
) -> Read {
    let read = claude_oauth_read(env, access, ask_inventory).await;
    if personal && read.restriction == Some(super::provider_error::Restriction::Organization) {
        return claude::paused_subscription(claude::LIKELY_PAST_DUE, &read);
    }
    if claude::may_be_paused(&read) && claude::subscription_paused(env, access).await {
        return claude::paused_subscription(claude::SUBSCRIPTION_PAUSED, &read);
    }
    read
}

async fn claude_oauth_read(env: &AccountsEnv, access: &str, ask_inventory: bool) -> Read {
    let (reply, resets_read) = claude::oauth_usage_reply(env, access, ask_inventory).await;
    let mut read = match reply {
        Reply::Response { status, body, .. } if success(status) => {
            claude_answer(&body_text(&body), env.clock.now_ms())
        }
        Reply::Response {
            status,
            body,
            headers,
        } => {
            let read = if let Some(restriction) = super::provider_error::Restriction::parse(&body) {
                restricted(restriction)
            } else {
                provider_failure(Brand::Claude, status, &body)
            };
            retry_from(read, env, &headers)
        }
        reply => unanswered(Brand::Claude, reply),
    };
    read.resets_read = resets_read;
    read
}

fn claude_answer(body: &str, now: i64) -> Read {
    answered(
        meters::claude(body, now),
        "Claude reported no usage for this account",
    )
}

fn token_usage(status: u16, unified: &HashMap<String, String>, now: i64) -> Read {
    if matches!(status, 401 | 403) {
        return usage_error(Brand::Claude, status);
    }
    let window = |key: &str| -> Option<Value> {
        let raw = unified.get(&format!("{key}-utilization"))?.trim();
        if raw.is_empty() {
            return None;
        }
        let fraction = raw.parse::<f64>().ok().filter(|n| n.is_finite())?;
        let resets_at = unified
            .get(&format!("{key}-reset"))
            .filter(|reset| is_signed_integer(reset))
            .and_then(|reset| reset.parse::<i64>().ok())
            .and_then(|seconds| seconds.checked_mul(1000))
            .filter(|ms| ms.abs() <= JS_DATE_MS)
            .map(stamp);
        Some(json!({ "utilization": fraction * 100.0, "resets_at": resets_at }))
    };
    let five_hour = window("5h");
    let seven_day = window("7d");
    if five_hour.is_none() && seven_day.is_none() {
        return if success(status) || unified.contains_key("5h-utilization") {
            missed(
                Miss::NoUsage,
                UsageFailureReason::NotReported,
                "Claude reported no usage for this token",
            )
        } else {
            usage_error(Brand::Claude, status)
        };
    }
    let body = json!({ "five_hour": five_hour, "seven_day": seven_day }).to_string();
    claude_answer(&body, now)
}

fn is_signed_integer(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
}

fn codex_whoami(raw: &[u8]) -> Result<TokenProbe, AccountsError> {
    let value = match serde_json::from_slice::<Value>(raw) {
        Ok(Value::Object(value)) => value,
        _ => {
            return Err(token_check(
                "Codex token check returned an unreadable answer",
            ));
        }
    };
    let account = text(value.get("chatgpt_account_id"))
        .ok_or_else(|| token_check("Codex did not name the account this token belongs to"))?;
    let user = text(value.get("chatgpt_user_id")).or_else(|| text(value.get("email")));
    let expires_at = ["expires_at", "expiration", "expires"]
        .iter()
        .find_map(|key| match value.get(*key)? {
            Value::Number(number) => number
                .as_f64()
                .filter(|seconds| *seconds > 0.0)
                .map(|seconds| (seconds * 1000.0).trunc())
                .filter(|ms| ms.is_finite() && ms.abs() <= JS_DATE_MS as f64)
                .map(|ms| ms as i64),
            Value::String(text) if text.contains('T') => parse_time(text),
            _ => None,
        });
    let plan = text(value.get("chatgpt_plan_type"));
    Ok(TokenProbe {
        owner: user.map(|user| format!("{account}/{}", user.to_lowercase())),
        expires_at,
        identity: Some(AccountIdentity {
            email: text(value.get("email")),
            name: None,
            plan: plan.and_then(|plan| codex_plan_label(&plan)),
            organization: None,
        }),
    })
}

fn token_check(message: impl Into<String>) -> AccountsError {
    AccountsError::Backend(
        BackendError::new(ErrorCode::Unavailable, message).with_reason("token_check_failed"),
    )
}

fn token_rejected() -> AccountsError {
    AccountsError::BadInput {
        message: "Token rejected".to_owned(),
    }
}

pub struct ProviderTokenProbe {
    env: Arc<AccountsEnv>,
}

impl ProviderTokenProbe {
    pub fn new(env: Arc<AccountsEnv>) -> ProviderTokenProbe {
        ProviderTokenProbe { env }
    }
}

#[async_trait]
impl ProbeToken for ProviderTokenProbe {
    async fn probe(&self, provider: Provider, token: &str) -> Result<TokenProbe, AccountsError> {
        match provider {
            Provider::Claude => {
                let ClaudeProbe {
                    status,
                    unified,
                    restriction,
                    ..
                } = claude_probe(&self.env, token)
                    .await
                    .map_err(|(reason, message)| {
                        if reason == UsageFailureReason::Forbidden {
                            AccountsError::Backend(
                                BackendError::new(ErrorCode::Forbidden, message)
                                    .with_reason("token_forbidden"),
                            )
                        } else {
                            token_check(message)
                        }
                    })?;
                if let Some(restriction) = restriction {
                    return Err(AccountsError::Backend(
                        BackendError::new(ErrorCode::Forbidden, restriction.message())
                            .with_reason(restriction.code()),
                    ));
                }
                if status == 401 {
                    return Err(token_rejected());
                }
                if status == 403 {
                    return Err(AccountsError::Backend(
                        BackendError::new(
                            ErrorCode::Forbidden,
                            "Claude denied access for this token. Check the account's permissions and subscription in the browser.",
                        )
                        .with_reason("token_forbidden"),
                    ));
                }
                if !success(status) && !unified.contains_key("5h-utilization") {
                    return Err(token_check(format!("Claude token check failed ({status})")));
                }
                Ok(TokenProbe::default())
            }
            Provider::Codex => {
                let request = get(
                    CODEX_WHOAMI_URL,
                    vec![
                        header("Authorization", format!("Bearer {token}")),
                        header("Accept", "application/json"),
                    ],
                    USAGE_TIMEOUT,
                );
                match send(&self.env, request).await {
                    Reply::TooLong(limit) => {
                        Err(token_check(format!("Codex token check failed: {limit}")))
                    }
                    Reply::Failed(_) => Err(token_check("Codex token check failed")),
                    Reply::Response {
                        status: 401 | 403, ..
                    } => Err(token_rejected()),
                    Reply::Response { status, .. } if !success(status) => {
                        Err(token_check(format!("Codex token check failed ({status})")))
                    }
                    Reply::Response { body, .. } => codex_whoami(&body),
                }
            }
            Provider::Opencode => {
                let request = get(
                    OPENCODE_GO_USAGE_URL,
                    vec![header("Authorization", format!("Bearer {token}"))],
                    USAGE_TIMEOUT,
                );
                match send(&self.env, request).await {
                    Reply::TooLong(limit) => {
                        Err(token_check(format!("OpenCode key check failed: {limit}")))
                    }
                    Reply::Failed(_) => Err(token_check("OpenCode key check failed")),
                    Reply::Response { status: 401, .. } => Err(key_rejected()),
                    Reply::Response { status, .. } if success(status) || status == 403 => {
                        Ok(TokenProbe::default())
                    }
                    Reply::Response { status, .. } => {
                        Err(token_check(format!("OpenCode key check failed ({status})")))
                    }
                }
            }
            Provider::Antigravity => {
                let request = get(
                    GEMINI_MODELS_URL,
                    vec![
                        header("x-goog-api-key", token),
                        header("User-Agent", APP_USER_AGENT),
                    ],
                    USAGE_TIMEOUT,
                );
                match send(&self.env, request).await {
                    Reply::TooLong(limit) => {
                        Err(token_check(format!("Gemini key check failed: {limit}")))
                    }
                    Reply::Failed(_) => Err(token_check("Gemini key check failed")),
                    Reply::Response {
                        status: 400 | 401, ..
                    } => Err(key_rejected()),
                    Reply::Response {
                        status: 403, body, ..
                    } => Err(AccountsError::Backend(
                        BackendError::new(
                            ErrorCode::Forbidden,
                            format!(
                                "Google refused this key (403 {}). Enable the Gemini API for its project or lift the key's restrictions, then add it again.",
                                body_text(&body).chars().take(200).collect::<String>()
                            ),
                        )
                        .with_reason("token_forbidden"),
                    )),
                    Reply::Response { status, .. } if success(status) => Ok(TokenProbe::default()),
                    Reply::Response { status, .. } => {
                        Err(token_check(format!("Gemini key check failed ({status})")))
                    }
                }
            }
        }
    }
}

fn key_rejected() -> AccountsError {
    AccountsError::BadInput {
        message: "Key rejected".to_owned(),
    }
}

async fn credential_usage(
    env: &AccountsEnv,
    provider: Provider,
    credential: &Credential,
    account_id: Option<&str>,
    ask_inventory: bool,
) -> Result<Read, AccountsError> {
    if let Credential::Token { token, .. } = credential {
        return Ok(match provider {
            Provider::Codex => codex_usage(env, token, None).await,
            Provider::Claude => match claude_probe(env, token).await {
                Ok(ClaudeProbe {
                    status,
                    unified,
                    restriction,
                    retry_at,
                }) => {
                    let mut read = match restriction {
                        Some(restriction) => restricted(restriction),
                        None => token_usage(status, &unified, env.clock.now_ms()),
                    };
                    read.usage.retry_at = retry_at;
                    read
                }
                Err((reason, detail)) => missed(Miss::Failed, reason, &detail),
            },
            Provider::Opencode => go_usage(env, token).await,
            Provider::Antigravity => missed(
                Miss::NoUsage,
                UsageFailureReason::NotReported,
                GEMINI_KEY_QUOTA,
            ),
        });
    }
    if credential
        .expires_at()?
        .is_some_and(|expiry| expiry <= env.clock.now_ms())
    {
        return Ok(missed(
            Miss::Failed,
            UsageFailureReason::NotReported,
            &format!(
                "{} usage is unavailable until its access token is renewed",
                Brand::of(provider).name()
            ),
        ));
    }
    let Some(access) = credential.secrets()?.access else {
        return Ok(missed(
            Miss::NoUsage,
            UsageFailureReason::NotSignedIn,
            &format!(
                "The parked {} login has no access token",
                Brand::of(provider).name()
            ),
        ));
    };
    Ok(match provider {
        Provider::Claude => {
            claude_oauth_usage(
                env,
                &access,
                claude::personal_plan(credential),
                ask_inventory,
            )
            .await
        }
        Provider::Codex => codex_usage(env, &access, account_id).await,
        Provider::Opencode => go_usage(env, &access).await,
        Provider::Antigravity => antigravity::google_usage(env, &access).await,
    })
}

pub(crate) async fn codex_place_identity(
    pool: &Pool,
    place_id: &str,
) -> Result<Option<String>, AccountsError> {
    let records = pool.records(Provider::Codex).await?;
    let login = slot(&pool.env, Provider::Codex, place_id, &records)?
        .read()
        .await?;
    match login {
        Some(login) => Ok(login.identity_key()?),
        None => Ok(None),
    }
}

async fn claude_place_usage(
    pool: &Pool,
    place_id: &str,
    ask_inventory: bool,
) -> Result<Read, AccountsError> {
    let Some(login) = place_login(pool, Provider::Claude, place_id).await? else {
        return Ok(missed(
            Miss::NoUsage,
            UsageFailureReason::NotSignedIn,
            "Claude not signed in",
        ));
    };
    let identity_key = usage_identity(&login)?;
    let mut result =
        credential_usage(&pool.env, Provider::Claude, &login, None, ask_inventory).await?;
    result.usage.identity_key = identity_key;
    Ok(result)
}

fn reads_as(place: &str, record: &Record, records: &[Record]) -> bool {
    !place.starts_with('@')
        && (record.kind == RecordKind::Token
            || !records.iter().any(|other| {
                other.kind == RecordKind::Token
                    && other.token_place_ids.iter().any(|id| id == place)
            }))
}

pub(crate) fn usage_identity(credential: &Credential) -> Result<Option<String>, AccountsError> {
    if let Some(identity) = credential.identity_key()? {
        return Ok(Some(identity));
    }
    Ok(credential
        .secrets()?
        .access
        .map(|token| format!("token:{}", token_digest(&token))))
}

pub(crate) fn parse_time(text: &str) -> Option<i64> {
    let ms = text.parse::<jiff::Timestamp>().ok()?.as_millisecond();
    (ms.abs() <= JS_DATE_MS).then_some(ms)
}

fn source_key(source: &UsageSource) -> Result<String, BackendError> {
    Ok(match source {
        UsageSource::Place { provider, place_id } => place_key(wire_provider(*provider)?, place_id),
        UsageSource::Pool {
            provider,
            account_id,
        } => pool_key(wire_provider(*provider)?, account_id),
        UsageSource::OpencodeGo => OPENCODE_GO_KEY.to_owned(),
        UsageSource::Pi { provider } => format!("pi:{}", pi_provider(*provider)?),
        UsageSource::Unknown => return Err(bad_source("an unknown usage source")),
    })
}

const OPENCODE_GO_KEY: &str = "opencodeGo";

pub(crate) fn place_key(provider: Provider, place_id: &str) -> String {
    format!("place:{}:{place_id}", provider.as_str())
}

pub(crate) fn pool_key(provider: Provider, account_id: &str) -> String {
    format!("pool:{}:{account_id}", provider.as_str())
}

fn wire_provider(provider: AccountProvider) -> Result<Provider, BackendError> {
    Provider::from_wire(provider).ok_or_else(|| bad_source("an unknown account provider"))
}

type Running = Shared<BoxFuture<'static, Result<UsageReport, BackendError>>>;

struct Published {
    sender: watch::Sender<TopicItem>,
    revision: u64,
    wake: Arc<Notify>,
    refreshing: bool,
}

#[derive(Clone, Copy)]
struct InventoryAsked {
    at: i64,
    refused: bool,
}

#[derive(Default)]
struct UsageBinding {
    generation: u64,
    identity_key: Option<String>,
    changing: bool,
    sequence: u64,
    runtime_revision: u64,
    runtime_identity: Option<String>,
}

#[derive(Clone)]
pub struct UsageService {
    inner: Arc<Inner>,
}

struct Inner {
    cli: AccountCli,
    lock: AccountsLock,
    fence: WorkFence,
    store: Store,
    running: Mutex<HashMap<String, Running>>,
    gates: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    topics: tokio::sync::Mutex<HashMap<String, Published>>,
    bindings: Mutex<HashMap<String, UsageBinding>>,
    inventory: Mutex<HashMap<String, InventoryAsked>>,
    refreshers: Mutex<Vec<JoinHandle<()>>>,
    renewal: crate::oauth::Refresher,
    stop: CancellationToken,
    changes: Events<()>,
}

pub(crate) const REFRESH_EVERY: Duration = Duration::from_secs(5 * 60);

const INVENTORY_EVERY_MS: i64 = 60 * 60_000;

const INVENTORY_REFUSED_EVERY_MS: i64 = 24 * 60 * 60_000;

const REFRESH_FLOOR: Duration = Duration::from_secs(5 * 60);

fn next_read(now: i64, read_at: Option<i64>, retry_at: Option<i64>, first: bool) -> i64 {
    let millis = |duration: Duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX);
    let due = match read_at {
        None => now,
        Some(at) if first && now.saturating_sub(at) >= millis(REFRESH_FLOOR) => now,
        Some(at) => at.saturating_add(millis(REFRESH_EVERY)),
    };
    retry_at.map_or(due, |retry| due.max(retry))
}

const RETRY_MIN_MS: i64 = 30_000;

fn settle(previous: Option<UsageReport>, read: Read, now: i64) -> UsageReport {
    let mut usage = read.usage;
    if !read.failed
        && read.resets_read != ResetsRead::Answered
        && usage.failure.is_none()
        && let Some(previous) = previous
            .as_ref()
            .filter(|previous| previous.identity_key == usage.identity_key)
    {
        usage.resets = previous.resets.clone();
    }
    if !read.failed {
        let observed_at = usage.fetched_at.unwrap_or(now);
        if usage.failure.is_none() || !usage.windows.is_empty() {
            usage.fetched_at = Some(observed_at);
            for window in &mut usage.windows {
                window.observed_at.get_or_insert(observed_at);
            }
        }
        if let Some(previous) =
            previous.filter(|previous| previous.identity_key == usage.identity_key)
        {
            merge_windows(
                &mut usage.windows,
                &previous.windows,
                previous.fetched_at,
                Some(observed_at),
            );
        }
        return usage;
    }
    let earliest = now.saturating_add(RETRY_MIN_MS);
    let retry_at = Some(usage.retry_at.map_or(earliest, |at| at.max(earliest)));
    match previous {
        Some(mut good) if has_usage(&good) && good.identity_key == usage.identity_key => {
            good.failure = usage.failure;
            good.retry_at = retry_at;
            good
        }
        _ => {
            usage.retry_at = retry_at;
            usage
        }
    }
}

fn merge_windows(
    windows: &mut Vec<LimitWindow>,
    previous: &[LimitWindow],
    previous_at: Option<i64>,
    complete_at: Option<i64>,
) {
    for old in previous {
        let old_at = old.observed_at.or(previous_at);
        if let Some(window) = windows
            .iter_mut()
            .find(|window| window.kind == old.kind && window.model == old.model)
        {
            if old_at > window.observed_at {
                *window = old.clone();
                window.observed_at = old_at;
            } else if complete_at.is_none() && window.resets_at.is_none() {
                window.resets_at = old.resets_at;
            }
        } else if complete_at.is_none() || old_at > complete_at {
            let mut old = old.clone();
            old.observed_at = old_at;
            windows.push(old);
        }
    }
    windows.sort_by_key(|window| match window.kind {
        LimitWindowKind::Session => 0,
        LimitWindowKind::Weekly => 1,
        LimitWindowKind::Monthly => 2,
        LimitWindowKind::ModelWeekly => 3,
        LimitWindowKind::Unknown => 4,
    });
}

fn has_usage(usage: &UsageReport) -> bool {
    !usage.windows.is_empty() || !usage.resets.is_empty()
}

fn wire(usage: UsageReport) -> UsageResult {
    UsageResult::Fetch(UsageFetch { usage })
}

fn not_installed(error: &BackendError) -> bool {
    matches!(
        error.reason.as_deref(),
        Some("harness_not_installed" | "harness_lookup_disabled")
    )
}

struct RunningEntry {
    service: UsageService,
    key: String,
}

impl Drop for RunningEntry {
    fn drop(&mut self) {
        self.service.running().remove(&self.key);
    }
}

const SERVED_USAGE_V1: &str = "served-usage-v1";

pub(crate) fn usage_api(api: &mut Registrar<AccountsModule>) {
    api.capability(SERVED_USAGE_V1);
    api.method::<UsageGet, _, _>(|m, _ctx, params| async move { m.usage.get(params.source).await });
    api.watch_topic::<UsageTopic, _, _>(|m, _ctx, params| async move {
        m.usage.subscribe(&params.source).await
    });
}

#[cfg(test)]
mod standing_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod watch_tests;
