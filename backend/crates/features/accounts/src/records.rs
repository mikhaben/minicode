use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use minicode_harness::api::accounts::object;
pub(crate) use minicode_harness::api::accounts::{Credential, token_digest};
use minicode_protocol::accounts::{AccountIdentity, AccountKind, AccountStatus, AccountView};

use super::Provider;
use super::error::AccountsError;
use super::identity::{parse_claude_identity, parse_codex_identity, parse_google_token_identity};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Fingerprint {
    pub access_sha: Option<String>,
    pub refresh_sha: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RecordKind {
    Oauth,
    Token,
    Key,
}

impl RecordKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            RecordKind::Oauth => "oauth",
            RecordKind::Token => "token",
            RecordKind::Key => "key",
        }
    }

    pub(crate) fn parse(raw: &str) -> Option<RecordKind> {
        match raw {
            "oauth" => Some(RecordKind::Oauth),
            "token" => Some(RecordKind::Token),
            "key" => Some(RecordKind::Key),
            _ => None,
        }
    }
}

impl From<RecordKind> for AccountKind {
    fn from(kind: RecordKind) -> AccountKind {
        match kind {
            RecordKind::Oauth => AccountKind::Oauth,
            RecordKind::Token => AccountKind::Token,
            RecordKind::Key => AccountKind::Key,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HarnessMark {
    pub place_id: String,
    pub access_sha: String,
    pub refresh_sha: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Record {
    pub id: String,
    pub provider: Provider,
    pub kind: RecordKind,
    pub identity_key: String,
    pub identity: Option<AccountIdentity>,
    pub created_at: i64,
    pub parked_at: Option<i64>,
    pub expires_at: Option<i64>,
    pub token_place_ids: Vec<String>,
    pub refresh_uncertain: bool,
    pub refresh_retried: bool,
    pub refreshed_at: Option<i64>,
    pub op_id: Option<String>,
    pub token_owner: Option<String>,
    pub token_fingerprint: Option<String>,
    pub harness_marks: Vec<HarnessMark>,
}

pub(crate) trait CredentialExt {
    fn kind(&self) -> RecordKind;
    fn fingerprint(&self) -> Result<Fingerprint, AccountsError>;
    fn identity(&self) -> Result<Option<AccountIdentity>, AccountsError>;
}

impl CredentialExt for Credential {
    fn kind(&self) -> RecordKind {
        match self {
            Credential::Token { .. } => RecordKind::Token,
            Credential::ClaudeOauth { .. }
            | Credential::CodexAuth { .. }
            | Credential::AntigravityOauth { .. } => RecordKind::Oauth,
        }
    }

    fn fingerprint(&self) -> Result<Fingerprint, AccountsError> {
        let secrets = self.secrets()?;
        let digest = |token: Option<String>| token.map(|token| token_digest(&token));
        Ok(Fingerprint {
            access_sha: digest(secrets.access),
            refresh_sha: digest(secrets.refresh),
        })
    }

    fn identity(&self) -> Result<Option<AccountIdentity>, AccountsError> {
        let unreadable = || AccountsError::BadCredential { what: "credential" };
        match self {
            Credential::Token { identity, .. } => Ok(identity.clone()),
            Credential::ClaudeOauth { oauth_account, .. } => {
                let account: Value =
                    serde_json::from_str(oauth_account).map_err(|_| unreadable())?;
                if account.is_null() {
                    return Ok(None);
                }
                let mut config = Map::new();
                config.insert("oauthAccount".to_owned(), account);
                Ok(parse_claude_identity(&Value::Object(config)))
            }
            Credential::CodexAuth { auth_json } => {
                let auth: Value = serde_json::from_str(auth_json).map_err(|_| unreadable())?;
                if !auth.is_object() {
                    return Err(unreadable());
                }
                if let Some(identity) = parse_codex_identity(&auth) {
                    return Ok(Some(identity));
                }
                let access = object(auth.get("tokens")).and_then(|t| t.get("access_token"));
                let fallback = serde_json::json!({ "tokens": { "id_token": access } });
                Ok(parse_codex_identity(&fallback))
            }
            Credential::AntigravityOauth { token_json } => {
                let auth: Value = serde_json::from_str(token_json).map_err(|_| unreadable())?;
                let auth = auth.as_object().ok_or_else(unreadable)?;
                Ok(parse_google_token_identity(auth))
            }
        }
    }
}

pub(crate) fn new_record(
    id: String,
    provider: Provider,
    credential: &Credential,
    now: i64,
) -> Result<Record, AccountsError> {
    let identity_key = credential
        .identity_key()?
        .unwrap_or_else(|| format!("token:{id}"));
    Ok(Record {
        identity_key,
        identity: credential.identity()?,
        kind: match provider {
            Provider::Opencode => RecordKind::Key,
            Provider::Antigravity if matches!(credential, Credential::Token { .. }) => {
                RecordKind::Key
            }
            Provider::Claude | Provider::Codex | Provider::Antigravity => credential.kind(),
        },
        provider,
        created_at: now,
        parked_at: None,
        expires_at: credential.expires_at()?,
        token_place_ids: Vec::new(),
        refresh_uncertain: false,
        refresh_retried: false,
        refreshed_at: None,
        op_id: None,
        token_owner: None,
        token_fingerprint: match credential {
            Credential::Token { token, .. } => Some(token_digest(token)),
            _ => None,
        },
        harness_marks: Vec::new(),
        id,
    })
}

pub(crate) fn matches(record: &Record, credential: &Credential) -> Result<bool, AccountsError> {
    if let Credential::Token { token, .. } = credential {
        return Ok(matches!(record.kind, RecordKind::Token | RecordKind::Key)
            && record
                .token_fingerprint
                .as_ref()
                .is_some_and(|digest| *digest == token_digest(token)));
    }
    let Some(key) = credential.identity_key()? else {
        if matches!(credential, Credential::AntigravityOauth { .. })
            && record.kind == RecordKind::Oauth
        {
            let fingerprint = credential.fingerprint()?;
            let matched = record.harness_marks.iter().any(|mark| {
                fingerprint
                    .access_sha
                    .as_deref()
                    .is_some_and(|sha| !sha.is_empty() && mark.access_sha == sha)
                    || fingerprint
                        .refresh_sha
                        .as_deref()
                        .is_some_and(|sha| !sha.is_empty() && mark.refresh_sha == sha)
            });
            return Ok(matched);
        }
        return Ok(false);
    };
    if record.kind != RecordKind::Oauth {
        return Ok(false);
    }
    if key == record.identity_key {
        return Ok(true);
    }
    let account_only = key.split('/').next() == Some(record.identity_key.as_str());
    if !matches!(credential, Credential::CodexAuth { .. }) || !account_only {
        return Ok(false);
    }
    let old = record
        .identity
        .as_ref()
        .and_then(|identity| identity.email.as_deref())
        .map(str::to_lowercase);
    let next = credential
        .identity()?
        .and_then(|identity| identity.email)
        .map(|email| email.to_lowercase());
    Ok(old.is_none() || old == next)
}

pub(crate) fn bare_token(token: impl Into<String>) -> Credential {
    Credential::Token {
        token: token.into(),
        identity: None,
        expires_at: None,
    }
}

pub(crate) fn key_hint(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    chars[chars.len().saturating_sub(4)..].iter().collect()
}

pub(crate) fn status(record: &Record) -> AccountStatus {
    match (record.refresh_uncertain, record.refresh_retried) {
        (false, _) => AccountStatus::Ok,
        (true, false) => AccountStatus::Uncertain,
        (true, true) => AccountStatus::Reconnect,
    }
}

pub(crate) fn account_view(
    record: &Record,
    place_ids: Vec<String>,
    pooled: bool,
    identity: Option<AccountIdentity>,
    expires_at: Option<i64>,
) -> AccountView {
    let parked_at = if place_ids.is_empty() {
        record.parked_at
    } else {
        None
    };
    AccountView {
        id: record.id.clone(),
        provider: record.provider.into(),
        kind: record.kind.into(),
        identity_key: record.identity_key.clone(),
        identity,
        place_ids,
        parked_at,
        expires_at,
        created_at: record.created_at,
        pooled,
        status: status(record),
        refreshed_at: record.refreshed_at,
        key_hint: None,
    }
}
