use std::fmt;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use async_trait::async_trait;
use base64::Engine;
use base64::alphabet::URL_SAFE;
use base64::engine::DecodePaddingMode;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{Clock, EnvMap, LimitExceeded, testing};
use minicode_protocol::accounts::AccountIdentity;

const OPENAI_AUTH: &str = "https://api.openai.com/auth";
const OPENAI_PROFILE: &str = "https://api.openai.com/profile";
const GOOGLE_SUBJECT: &str = "google:";

const JWT_PAYLOAD: GeneralPurpose = GeneralPurpose::new(
    &URL_SAFE,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

pub use crate::shared::json::trimmed as text;

pub fn object(value: Option<&Value>) -> Option<&Map<String, Value>> {
    value?.as_object()
}

pub fn jwt_claims(token: &str) -> Option<Map<String, Value>> {
    let payload = token.split('.').nth(1)?.trim_end_matches('=');
    let base64url = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-';
    if payload.is_empty() || !payload.bytes().all(base64url) {
        return None;
    }
    let bytes = JWT_PAYLOAD.decode(payload).ok()?;
    match serde_json::from_slice::<Value>(&bytes).ok()? {
        Value::Object(claims) => Some(claims),
        _ => None,
    }
}

pub fn token_digest(token: &str) -> String {
    hex::encode(Sha256::digest(token))
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Credential {
    #[serde(rename_all = "camelCase")]
    ClaudeOauth { blob: String, oauth_account: String },
    #[serde(rename_all = "camelCase")]
    CodexAuth { auth_json: String },
    #[serde(rename_all = "camelCase")]
    AntigravityOauth { token_json: String },
    #[serde(rename_all = "camelCase")]
    Token {
        token: String,
        identity: Option<AccountIdentity>,
        expires_at: Option<i64>,
    },
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self {
            Credential::ClaudeOauth { .. } => "ClaudeOauth",
            Credential::CodexAuth { .. } => "CodexAuth",
            Credential::AntigravityOauth { .. } => "AntigravityOauth",
            Credential::Token { .. } => "Token",
        };
        f.debug_struct(kind).finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Secrets {
    pub access: Option<String>,
    pub refresh: Option<String>,
}

impl fmt::Debug for Secrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Secrets")
            .field("access", &self.access.as_ref().map(|_| "<redacted>"))
            .field("refresh", &self.refresh.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

impl Credential {
    fn auth(&self) -> Result<Option<Map<String, Value>>, SlotError> {
        let raw = match self {
            Credential::ClaudeOauth { blob, .. } => blob,
            Credential::CodexAuth { auth_json, .. } => auth_json,
            Credential::AntigravityOauth { token_json } => token_json,
            Credential::Token { .. } => return Ok(None),
        };
        match serde_json::from_str::<Value>(raw) {
            Ok(Value::Object(auth)) => Ok(Some(auth)),
            _ => Err(SlotError::BadCredential { what: "credential" }),
        }
    }

    pub fn secrets(&self) -> Result<Secrets, SlotError> {
        let string = |value: Option<&Value>| value.and_then(Value::as_str).map(str::to_owned);
        Ok(match self {
            Credential::Token { token, .. } => Secrets {
                access: Some(token.clone()),
                refresh: None,
            },
            Credential::ClaudeOauth { .. } => {
                let auth = self.auth()?.unwrap_or_default();
                let tokens = object(auth.get("claudeAiOauth"));
                Secrets {
                    access: string(tokens.and_then(|t| t.get("accessToken"))),
                    refresh: string(tokens.and_then(|t| t.get("refreshToken"))),
                }
            }
            Credential::CodexAuth { .. } => {
                let auth = self.auth()?.unwrap_or_default();
                let tokens = object(auth.get("tokens"));
                Secrets {
                    access: string(tokens.and_then(|t| t.get("access_token"))),
                    refresh: string(tokens.and_then(|t| t.get("refresh_token"))),
                }
            }
            Credential::AntigravityOauth { .. } => {
                let auth = self.auth()?.unwrap_or_default();
                let token = object(auth.get("token"));
                Secrets {
                    access: string(token.and_then(|t| t.get("access_token"))),
                    refresh: string(token.and_then(|t| t.get("refresh_token"))),
                }
            }
        })
    }

    pub fn resume_generation(&self) -> Result<Option<String>, SlotError> {
        let secrets = self.secrets()?;
        Ok(secrets
            .refresh
            .or(secrets.access)
            .filter(|token| !token.is_empty())
            .map(|token| token_digest(&token)))
    }

    pub fn google_claims(&self) -> Result<Option<Map<String, Value>>, SlotError> {
        if !matches!(self, Credential::AntigravityOauth { .. }) {
            return Ok(None);
        }
        let auth = self.auth()?.unwrap_or_default();
        Ok(text(auth.get("id_token")).and_then(|id_token| jwt_claims(&id_token)))
    }

    pub fn google_userinfo(&self) -> Result<Option<Map<String, Value>>, SlotError> {
        if !matches!(self, Credential::AntigravityOauth { .. }) {
            return Ok(None);
        }
        let auth = self.auth()?.unwrap_or_default();
        Ok(object(auth.get("userinfo")).cloned())
    }

    pub fn identity_key(&self) -> Result<Option<String>, SlotError> {
        match self {
            Credential::Token { .. } => Ok(None),
            Credential::AntigravityOauth { .. } => {
                let claims = self.google_claims()?;
                let userinfo = self.google_userinfo()?;
                let auth = self.auth()?.unwrap_or_default();
                let subject = claims
                    .as_ref()
                    .and_then(|c| text(c.get("sub")))
                    .or_else(|| {
                        userinfo
                            .as_ref()
                            .and_then(|u| text(u.get("id")).or_else(|| text(u.get("sub"))))
                    })
                    .or_else(|| text(auth.get("sub")).or_else(|| text(auth.get("user_id"))));
                if let Some(subject) = subject {
                    return Ok(Some(format!("{GOOGLE_SUBJECT}{subject}")));
                }
                let email = claims
                    .as_ref()
                    .and_then(|c| text(c.get("email")))
                    .or_else(|| userinfo.as_ref().and_then(|u| text(u.get("email"))))
                    .or_else(|| text(auth.get("email")));
                Ok(email.map(|email| format!("{GOOGLE_SUBJECT}{}", email.to_lowercase())))
            }
            Credential::ClaudeOauth { oauth_account, .. } => {
                let account: Value = serde_json::from_str(oauth_account)
                    .map_err(|_| SlotError::BadCredential { what: "credential" })?;
                let id = text(account.get("accountUuid"));
                let org = text(account.get("organizationUuid"));
                Ok(id.zip(org).map(|(id, org)| format!("{id}/{org}")))
            }
            Credential::CodexAuth { .. } => {
                let auth = self.auth()?.unwrap_or_default();
                let tokens = object(auth.get("tokens"));
                let id_token = text(tokens.and_then(|t| t.get("id_token")));
                let access = text(tokens.and_then(|t| t.get("access_token")));
                let claims: Vec<Map<String, Value>> = [id_token.as_deref(), access.as_deref()]
                    .into_iter()
                    .flatten()
                    .filter_map(jwt_claims)
                    .collect();
                let account = text(tokens.and_then(|t| t.get("account_id"))).or_else(|| {
                    let claims = jwt_claims(id_token.as_deref()?)?;
                    text(object(claims.get(OPENAI_AUTH))?.get("chatgpt_account_id"))
                });
                let Some(account) = account else {
                    return Ok(None);
                };
                let user = claims
                    .iter()
                    .find_map(|c| text(object(c.get(OPENAI_AUTH))?.get("chatgpt_user_id")))
                    .or_else(|| {
                        claims.iter().find_map(|c| {
                            text(c.get("email"))
                                .or_else(|| text(object(c.get(OPENAI_PROFILE))?.get("email")))
                        })
                    });
                Ok(Some(match user {
                    Some(user) => format!("{account}/{}", user.to_lowercase()),
                    None => account,
                }))
            }
        }
    }

    pub fn expires_at(&self) -> Result<Option<i64>, SlotError> {
        match self {
            Credential::Token { expires_at, .. } => Ok(*expires_at),
            Credential::CodexAuth { .. } => {
                let auth = self.auth()?.unwrap_or_default();
                let access = text(object(auth.get("tokens")).and_then(|t| t.get("access_token")));
                let claims = access.and_then(|access| jwt_claims(&access));
                let exp = claims.as_ref().and_then(|claims| whole(claims.get("exp")?));
                Ok(exp.and_then(|exp| exp.checked_mul(1000)))
            }
            Credential::AntigravityOauth { .. } => {
                let auth = self.auth()?.unwrap_or_default();
                let expiry = text(object(auth.get("token")).and_then(|t| t.get("expiry")));
                Ok(expiry.and_then(|expiry| rfc3339_ms(&expiry)))
            }
            Credential::ClaudeOauth { .. } => {
                let auth = self.auth()?.unwrap_or_default();
                let raw = object(auth.get("claudeAiOauth"))
                    .and_then(|tokens| tokens.get("expiresAt"))
                    .filter(|value| !value.is_null())
                    .or_else(|| auth.get("expiresAt"));
                Ok(raw.and_then(milliseconds))
            }
        }
    }
}

fn rfc3339_ms(text: &str) -> Option<i64> {
    Some(text.parse::<jiff::Timestamp>().ok()?.as_millisecond())
}

fn whole(raw: &Value) -> Option<i64> {
    raw.as_i64().or_else(|| {
        let value = raw.as_f64()?;
        let fits = value.fract() == 0.0 && value.abs() < i64::MAX as f64;
        fits.then_some(value as i64)
    })
}

fn milliseconds(raw: &Value) -> Option<i64> {
    let value = match raw {
        Value::Number(number) => number.as_f64()?,
        Value::String(text) if !text.trim().is_empty() => text.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    let fits = value.is_finite() && value.abs() < i64::MAX as f64;
    fits.then(|| value.trunc() as i64)
}

#[derive(Clone, PartialEq, Eq)]
pub enum BackupFile {
    Text(String),
    Keychain {
        bytes: String,
        service: String,
        account: String,
    },
}

impl fmt::Debug for BackupFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BackupFile::Text(_) => f.debug_struct("Text").finish_non_exhaustive(),
            BackupFile::Keychain {
                service, account, ..
            } => f
                .debug_struct("Keychain")
                .field("service", service)
                .field("account", account)
                .finish_non_exhaustive(),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct KnownLogin {
    pub access_sha: String,
    pub refresh_sha: String,
    pub oauth_account: String,
}

impl fmt::Debug for KnownLogin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KnownLogin").finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveGuard {
    pub home: PathBuf,
    pub isolated: bool,
}

impl LiveGuard {
    pub fn check(&self, path: &Path) -> Result<(), SlotError> {
        if !self.isolated {
            return Ok(());
        }
        let root = test_root(path)?;
        require_inside(&self.home, &root, "the test root")?;
        require_inside(path, &self.home, "the test HOME")
    }
}

pub fn test_root(path: &Path) -> Result<PathBuf, SlotError> {
    testing::test_root().map_err(|error| SlotError::Escapes {
        path: path.to_owned(),
        boundary: "the test root",
        detail: error.to_string(),
    })
}

pub fn require_inside(path: &Path, boundary: &Path, name: &'static str) -> Result<(), SlotError> {
    let refuse = |detail: String| SlotError::Escapes {
        path: path.to_owned(),
        boundary: name,
        detail,
    };
    let plain = path
        .components()
        .all(|component| matches!(component, Component::RootDir | Component::Normal(_)));
    if !path.is_absolute() || !plain {
        return Err(refuse("it isn't a plain absolute path".to_owned()));
    }
    let boundary = fs::canonicalize(boundary)
        .map_err(|error| refuse(format!("{} doesn't resolve: {error}", boundary.display())))?;
    let mut existing = path;
    loop {
        match fs::symlink_metadata(existing) {
            Ok(_) => break,
            Err(error) if error.kind() == io::ErrorKind::NotFound => match existing.parent() {
                Some(parent) => existing = parent,
                None => return Err(refuse("no part of it exists".to_owned())),
            },
            Err(error) => {
                return Err(refuse(format!(
                    "{} can't be inspected: {error}",
                    existing.display()
                )));
            }
        }
    }
    let real = fs::canonicalize(existing)
        .map_err(|error| refuse(format!("{} doesn't resolve: {error}", existing.display())))?;
    if real.starts_with(&boundary) {
        Ok(())
    } else {
        Err(refuse(format!("it resolves to {}", real.display())))
    }
}

#[derive(Clone)]
pub struct SlotContext {
    pub provider: String,
    pub place_id: String,
    pub native: bool,
    pub dir: PathBuf,
    pub env: EnvMap,
    pub guard: LiveGuard,
    pub clock: Clock,
    pub known: Vec<KnownLogin>,
}

impl fmt::Debug for SlotContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SlotContext")
            .field("provider", &self.provider)
            .field("place_id", &self.place_id)
            .field("dir", &self.dir)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SlotError {
    #[error("{} is unreadable", path.display())]
    Unreadable { path: PathBuf },
    #[error("{what} is unreadable")]
    BadCredential { what: &'static str },
    #[error("cannot {action} {}: {source}", path.display())]
    Io {
        action: &'static str,
        path: PathBuf,
        source: io::Error,
    },
    #[error("{} is outside {boundary}: {detail}", path.display())]
    Escapes {
        path: PathBuf,
        boundary: &'static str,
        detail: String,
    },
    #[error("the Keychain item {service} is unreadable: {detail}")]
    KeychainUnreadable { service: String, detail: String },
    #[error("cannot {action} the Keychain item {service}: {detail}")]
    Keychain {
        action: &'static str,
        service: String,
        detail: String,
    },
    #[error("the Keychain is unavailable: {detail}")]
    KeychainUnavailable { detail: String },
    #[error("{detail} ({})", path.display())]
    UnusableLogin { path: PathBuf, detail: &'static str },
    #[error("the harness changed its login in {} while it was being written", path.display())]
    SlotChanged { path: PathBuf },
    #[error("pi is holding {}; try again in a moment: {limit}", lock.display())]
    PiLockBusy { lock: PathBuf, limit: LimitExceeded },
    #[error("{} kept changing while it was being written; try again in a moment: {limit}", path.display())]
    FileBusy { path: PathBuf, limit: LimitExceeded },
    #[error("cannot read {}: {limit}", path.display())]
    ReadLimit { path: PathBuf, limit: LimitExceeded },
}

impl SlotError {
    pub fn io(action: &'static str, path: impl Into<PathBuf>, source: io::Error) -> SlotError {
        SlotError::Io {
            action,
            path: path.into(),
            source,
        }
    }

    pub fn code(&self) -> (ErrorCode, Option<&'static str>) {
        match self {
            SlotError::Unreadable { .. }
            | SlotError::BadCredential { .. }
            | SlotError::KeychainUnreadable { .. } => {
                (ErrorCode::Unavailable, Some("credential_unreadable"))
            }
            SlotError::Keychain { .. } | SlotError::KeychainUnavailable { .. } => {
                (ErrorCode::Unavailable, Some("keychain_unavailable"))
            }
            SlotError::UnusableLogin { .. } => (ErrorCode::Conflict, Some("unusable_login")),
            SlotError::SlotChanged { .. } => (ErrorCode::Conflict, Some("slot_changed")),
            SlotError::PiLockBusy { .. }
            | SlotError::FileBusy { .. }
            | SlotError::ReadLimit { .. } => (ErrorCode::LimitExceeded, None),
            SlotError::Io { .. } | SlotError::Escapes { .. } => (ErrorCode::Internal, None),
        }
    }
}

impl From<SlotError> for BackendError {
    fn from(error: SlotError) -> BackendError {
        if let SlotError::PiLockBusy { lock, limit } = &error {
            let sentence = format!("pi is holding {}; try again in a moment:", lock.display());
            return BackendError::limit(*limit, &sentence).retryable();
        }
        if let SlotError::FileBusy { path, limit } = &error {
            let sentence = format!(
                "{} kept changing while it was being written; try again in a moment:",
                path.display()
            );
            return BackendError::limit(*limit, &sentence).retryable();
        }
        if let SlotError::ReadLimit { path, limit } = &error {
            return BackendError::limit(*limit, &format!("cannot read {}:", path.display()));
        }
        let (code, reason) = error.code();
        let retry = matches!(error, SlotError::SlotChanged { .. });
        let mut wire = BackendError::new(code, error.to_string());
        if let Some(reason) = reason {
            wire = wire.with_reason(reason);
        }
        if retry {
            wire = wire.retryable();
        }
        wire
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct HeldLogin {
    pub access: String,
    pub expires: i64,
    pub account_id: Option<String>,
}

impl fmt::Debug for HeldLogin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HeldLogin")
            .field("expires", &self.expires)
            .field("account_id", &self.account_id.is_some())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct UnnamedLogin {
    pub access: String,
    pub refresh: String,
    pub expires_at: Option<i64>,
}

impl fmt::Debug for UnnamedLogin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnnamedLogin")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoHeldLogin {
    Unavailable(String),
    AccessExpired(String),
    Error(String),
}

pub struct ObservedLogin {
    pub credential: Option<Credential>,
    pub unnamed: Option<UnnamedLogin>,
    pub subscription: bool,
}

#[async_trait]
pub trait LoginSlot: Send + Sync {
    async fn read(&self) -> Result<Option<Credential>, SlotError>;
    async fn observe(&self, _now: Option<i64>) -> Result<ObservedLogin, SlotError> {
        Ok(ObservedLogin {
            credential: self.read().await?,
            unnamed: None,
            subscription: true,
        })
    }
    async fn occupied(&self) -> Result<bool, SlotError> {
        Ok(self.read().await?.is_some() || self.unnamed_login().await?.is_some())
    }
    async fn write(
        &self,
        c: &Credential,
        expected: Option<Option<&Credential>>,
    ) -> Result<(), SlotError>;
    async fn write_switched(&self, c: &Credential) -> Result<(), SlotError> {
        self.write(c, Some(None)).await
    }
    async fn clear(&self, expected: Option<&Credential>) -> Result<(), SlotError>;
    async fn snapshot(&self) -> Result<Vec<(String, BackupFile)>, SlotError>;
    fn accepts(&self, c: &Credential) -> bool;
    async fn held_secrets(&self) -> Result<Option<[Option<String>; 2]>, SlotError>;

    async fn require_rotation_provenance(&self) -> Result<(), SlotError> {
        Ok(())
    }

    async fn unnamed_login(&self) -> Result<Option<UnnamedLogin>, SlotError> {
        Ok(None)
    }

    async fn held_login(&self, _now_ms: i64) -> Result<HeldLogin, NoHeldLogin> {
        Err(NoHeldLogin::Unavailable(
            "Usage is unavailable for this place.".to_owned(),
        ))
    }
}

pub fn stamp(ms: i64) -> String {
    const DAY_MS: i64 = 86_400_000;
    let (year, month, day) = civil_from_days(ms.div_euclid(DAY_MS));
    let rest = ms.rem_euclid(DAY_MS);
    let mut text = format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        rest / 3_600_000,
        rest / 60_000 % 60,
        rest / 1000 % 60
    );
    let millis = rest % 1000;
    if millis != 0 {
        text.push('.');
        text.push_str(format!("{millis:03}").trim_end_matches('0'));
    }
    text.push('Z');
    text
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}
