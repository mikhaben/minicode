use minicode_kernel::LogCause;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, UNIX_EPOCH};

use async_trait::async_trait;
use serde_json::{Map, Value};

use minicode_harness::api::accounts::{
    BackupFile, Credential, HeldLogin, KnownLogin, LiveGuard, LoginSlot, NoHeldLogin,
    ObservedLogin, SlotContext, SlotError, UnnamedLogin, jwt_claims, object, token_digest,
};
use minicode_harness::api::json_text::JsonObjectText;
use minicode_harness::shared::files::{ReadError, read_bounded};
use minicode_harness::shared::slot_files::{finish_error, read_object, write_private_blocking};
use minicode_kernel::{Clock, LimitExceeded};

const MAX_CONFIG_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry {
    Anthropic,
    Codex,
}

const CLAUDE_SCOPES: &str = "org:create_api_key user:profile user:inference \
     user:sessions:claude_code user:mcp_servers user:file_upload";

const PI_LOCK_WAIT: Duration = Duration::from_secs(5);

const PI_LOCK_RETRY: Duration = Duration::from_millis(50);

const PI_LOCK_STALE_MS: i64 = 30_000;

const PI_EXPIRY_SKEW_MS: i64 = 300_000;

const OPENAI_AUTH: &str = "https://api.openai.com/auth";

pub(super) struct PiSlot {
    guard: LiveGuard,
    clock: Clock,
    entry: Entry,
    dir: PathBuf,
    path: PathBuf,
    known: Vec<KnownLogin>,
    written: Mutex<Option<Credential>>,
}

impl PiSlot {
    pub(super) fn new(ctx: SlotContext) -> Option<PiSlot> {
        let entry = match ctx.provider.as_str() {
            "claude" => Entry::Anthropic,
            "codex" => Entry::Codex,
            _ => return None,
        };
        Some(PiSlot {
            guard: ctx.guard,
            clock: ctx.clock,
            entry,
            path: ctx.dir.join("auth.json"),
            dir: ctx.dir,
            known: ctx.known,
            written: Mutex::new(None),
        })
    }

    fn entry_id(&self) -> &'static str {
        match self.entry {
            Entry::Anthropic => "anthropic",
            Entry::Codex => "openai-codex",
        }
    }

    fn refuse(&self, detail: &'static str) -> SlotError {
        SlotError::UnusableLogin {
            path: self.path.clone(),
            detail,
        }
    }

    fn written(&self) -> Option<Credential> {
        self.written
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    async fn root(&self) -> Result<JsonObjectText, SlotError> {
        Ok(read_object(&self.guard, &self.path)
            .await?
            .unwrap_or_else(JsonObjectText::empty_pretty))
    }

    fn login(&self, entry: Option<&str>) -> Result<Option<Credential>, SlotError> {
        let Some(entry) = entry.and_then(|raw| JsonObjectText::parse(raw).ok()) else {
            return Ok(None);
        };
        let Some((access, refresh)) = oauth_tokens(&entry) else {
            return Ok(None);
        };
        if self.entry == Entry::Codex {
            let id_token = nonempty(entry.string("idToken"));
            let account = nonempty(entry.string("accountId"));
            return codex_auth(&access, &refresh, id_token.as_deref(), account, None)
                .map(Some)
                .ok_or_else(|| self.refuse("the login names no ChatGPT account"));
        }
        let written = self.written().filter(|written| {
            matches!(written, Credential::ClaudeOauth { .. })
                && written.secrets().is_ok_and(|secrets| {
                    secrets.access.as_deref() == Some(access.as_str())
                        && secrets.refresh.as_deref() == Some(refresh.as_str())
                })
        });
        let account = match written {
            Some(Credential::ClaudeOauth { oauth_account, .. }) => Some(oauth_account),
            _ => known_account(&self.known, &access, &refresh),
        };
        let Some(oauth_account) = account else {
            return Ok(None);
        };
        let mut oauth = Map::new();
        oauth.insert("accessToken".to_owned(), access.into());
        if let Some(expires) = expires(&entry) {
            oauth.insert(
                "expiresAt".to_owned(),
                expires.saturating_add(PI_EXPIRY_SKEW_MS).into(),
            );
        }
        oauth.insert("refreshToken".to_owned(), refresh.into());
        oauth.insert(
            "scopes".to_owned(),
            CLAUDE_SCOPES.split(' ').map(Value::from).collect(),
        );
        let mut blob = Map::new();
        blob.insert("claudeAiOauth".to_owned(), Value::Object(oauth));
        Ok(Some(Credential::ClaudeOauth {
            blob: Value::Object(blob).to_string(),
            oauth_account,
        }))
    }

    async fn custom_auth(&self) -> Result<bool, NoHeldLogin> {
        let config = read_json(&self.guard, &self.dir.join("models.json")).await?;
        let providers = object(config.as_ref()).and_then(|config| object(config.get("providers")));
        Ok(has_auth_override(
            providers.and_then(|providers| providers.get(self.entry_id())),
        ))
    }

    fn unnamed(&self, raw: Option<&str>) -> Option<UnnamedLogin> {
        if self.entry == Entry::Codex {
            return None;
        }
        let entry = JsonObjectText::parse(raw?).ok()?;
        let (access, refresh) = oauth_tokens(&entry)?;
        known_account(&self.known, &access, &refresh)
            .is_none()
            .then(|| UnnamedLogin {
                access,
                refresh,
                expires_at: expires(&entry)
                    .map(|expires| expires.saturating_add(PI_EXPIRY_SKEW_MS)),
            })
    }

    async fn merge(
        &self,
        credential: Option<&Credential>,
        expected: Option<Option<&Credential>>,
    ) -> Result<(), SlotError> {
        let lock = PiLock::acquire(&self.guard, &self.clock, &self.path).await?;
        let mut root = self.root().await?;
        let id = self.entry_id();
        let entry = root.get(id).and_then(|raw| JsonObjectText::parse(raw).ok());
        if let Some(expected) = expected {
            let current = entry.as_ref().and_then(oauth_tokens);
            let wanted = expected
                .map(Credential::secrets)
                .transpose()
                .map_err(|_| self.refuse("the expected login is unreadable"))?;
            let same = match (&current, &wanted) {
                (None, None) => true,
                (Some((access, refresh)), Some(wanted)) => {
                    wanted.access.as_deref() == Some(access.as_str())
                        && wanted.refresh.as_deref() == Some(refresh.as_str())
                }
                _ => false,
            };
            if !same {
                return Err(SlotError::SlotChanged {
                    path: self.path.clone(),
                });
            }
        }
        let changed = match credential {
            None => root.remove(id),
            Some(credential) => {
                self.set_entry(&mut root, entry, credential)?;
                true
            }
        };
        if changed {
            let target = link_target(&self.path).await?;
            self.guard.check(&target)?;
            let text = root.into_string();
            tokio::task::spawn_blocking(move || {
                let written = write_private_blocking(&target, &text);
                drop(lock);
                written
            })
            .await
            .map_err(finish_error)??;
        }
        if let Some(credential) = credential {
            let mut written = self.written.lock().unwrap_or_else(PoisonError::into_inner);
            *written = Some(credential.clone());
        }
        Ok(())
    }

    fn set_entry(
        &self,
        root: &mut JsonObjectText,
        entry: Option<JsonObjectText>,
        credential: &Credential,
    ) -> Result<(), SlotError> {
        let invalid = |_| self.refuse("the login can't be written into pi's auth.json");
        let mut fields: Vec<(&str, Value)> = Vec::new();
        let mut drop_id_token = false;
        match (self.entry, credential) {
            (Entry::Codex, Credential::CodexAuth { auth_json }) => {
                let unreadable = || self.refuse("the parked Codex login is unreadable");
                let auth = JsonObjectText::parse(auth_json.as_str()).map_err(|_| unreadable())?;
                let tokens = auth.object("tokens");
                let token = |key| nonempty(tokens.as_ref().and_then(|t| t.string(key)));
                let (Some(access), Some(refresh)) = (token("access_token"), token("refresh_token"))
                else {
                    return Err(
                        self.refuse("the parked Codex login has no access and refresh token")
                    );
                };
                let hint = credential
                    .identity_key()
                    .map_err(|_| unreadable())?
                    .and_then(|key| key.split('/').next().map(str::to_owned));
                let expires = credential.expires_at().map_err(|_| unreadable())?;
                fields.push(("accountId", access_account(&access).or(hint).into()));
                fields.push(("access", access.into()));
                fields.push(("refresh", refresh.into()));
                fields.push(("expires", expires.unwrap_or(0).into()));
                match token("id_token") {
                    Some(id_token) => fields.push(("idToken", id_token.into())),
                    None => drop_id_token = true,
                }
            }
            (Entry::Anthropic, Credential::ClaudeOauth { .. }) => {
                let unreadable = || self.refuse("the parked Claude credential is unreadable");
                let secrets = credential.secrets().map_err(|_| unreadable())?;
                let (Some(access), Some(refresh)) = (
                    secrets.access.filter(|t| !t.is_empty()),
                    secrets.refresh.filter(|t| !t.is_empty()),
                ) else {
                    return Err(
                        self.refuse("the parked Claude login has no refresh token pi can use")
                    );
                };
                let expires = credential.expires_at().map_err(|_| unreadable())?;
                let expires = expires
                    .unwrap_or(PI_EXPIRY_SKEW_MS)
                    .saturating_sub(PI_EXPIRY_SKEW_MS)
                    .max(0);
                fields.push(("access", access.into()));
                fields.push(("refresh", refresh.into()));
                fields.push(("expires", expires.into()));
            }
            (Entry::Codex, _) => {
                return Err(
                    self.refuse("pi takes a Codex login here, not a token or a Claude login")
                );
            }
            (Entry::Anthropic, _) => {
                return Err(self.refuse("pi takes a Claude OAuth login here, not a token"));
            }
        }
        fields.push(("type", "oauth".into()));
        let existing = entry.filter(|entry| entry.string("type").as_deref() == Some("oauth"));
        match existing {
            Some(mut entry) => {
                for (key, value) in &fields {
                    entry.set_value(key, value).map_err(invalid)?;
                }
                if drop_id_token {
                    entry.remove("idToken");
                }
                root.set_raw(self.entry_id(), entry.as_str())
                    .map_err(invalid)
            }
            None => {
                let entry: Map<String, Value> = fields
                    .into_iter()
                    .map(|(key, value)| (key.to_owned(), value))
                    .collect();
                root.set_value(self.entry_id(), &Value::Object(entry))
                    .map_err(invalid)
            }
        }
    }
}

#[async_trait]
impl LoginSlot for PiSlot {
    async fn read(&self) -> Result<Option<Credential>, SlotError> {
        let root = self.root().await?;
        self.login(root.get(self.entry_id()))
    }

    async fn observe(&self, now: Option<i64>) -> Result<ObservedLogin, SlotError> {
        let root = self.root().await?;
        let raw = root.get(self.entry_id());
        let credential = self.login(raw)?;
        let unnamed = if credential.is_none() {
            self.unnamed(raw)
        } else {
            None
        };
        let subscription = if let Some(now) = now
            && let Some(entry) =
                raw.and_then(|raw| serde_json::from_str::<Map<String, Value>>(raw).ok())
            && self.usage_login(&entry, now).is_ok()
        {
            matches!(self.custom_auth().await, Ok(false))
        } else {
            false
        };
        Ok(ObservedLogin {
            credential,
            unnamed,
            subscription,
        })
    }

    async fn write(
        &self,
        c: &Credential,
        expected: Option<Option<&Credential>>,
    ) -> Result<(), SlotError> {
        self.merge(Some(c), expected).await
    }

    async fn clear(&self, expected: Option<&Credential>) -> Result<(), SlotError> {
        self.merge(None, expected.map(Some)).await
    }

    async fn snapshot(&self) -> Result<Vec<(String, BackupFile)>, SlotError> {
        let root = self.root().await?;
        let name = match self.entry {
            Entry::Anthropic => "pi-anthropic.json",
            Entry::Codex => "pi-openai-codex.json",
        };
        Ok(root
            .get(self.entry_id())
            .map(|raw| (name.to_owned(), BackupFile::Text(raw.to_owned())))
            .into_iter()
            .collect())
    }

    fn accepts(&self, c: &Credential) -> bool {
        match self.entry {
            Entry::Anthropic => matches!(c, Credential::ClaudeOauth { .. }),
            Entry::Codex => matches!(c, Credential::CodexAuth { .. }),
        }
    }

    async fn held_secrets(&self) -> Result<Option<[Option<String>; 2]>, SlotError> {
        Err(SlotError::Unreadable {
            path: self.path.clone(),
        })
    }

    async fn require_rotation_provenance(&self) -> Result<(), SlotError> {
        match self.custom_auth().await {
            Ok(false) => Ok(()),
            Ok(true) => Err(self.refuse(
                "Pi custom authentication or endpoints prevent managed subscription rotation",
            )),
            Err(_) => Err(SlotError::Unreadable {
                path: self.dir.join("models.json"),
            }),
        }
    }

    async fn unnamed_login(&self) -> Result<Option<UnnamedLogin>, SlotError> {
        if self.entry == Entry::Codex {
            return Ok(None);
        }
        let root = self.root().await?;
        Ok(self.unnamed(root.get(self.entry_id())))
    }

    async fn held_login(&self, now_ms: i64) -> Result<HeldLogin, NoHeldLogin> {
        let provider = self.entry_id();
        if self.custom_auth().await? {
            return Err(unavailable(
                "Usage is unavailable for custom Pi authentication or endpoints.",
            ));
        }
        let auth = read_json(&self.guard, &self.path).await?;
        let empty = Map::new();
        let entry = object(auth.as_ref())
            .and_then(|auth| object(auth.get(provider)))
            .unwrap_or(&empty);
        self.usage_login(entry, now_ms)
    }
}

impl PiSlot {
    fn usage_login(
        &self,
        entry: &Map<String, Value>,
        now_ms: i64,
    ) -> Result<HeldLogin, NoHeldLogin> {
        match entry.get("type").and_then(Value::as_str) {
            Some("api_key") => {
                return Err(unavailable(
                    "Subscription usage is unavailable for Pi API keys.",
                ));
            }
            Some("oauth") => {}
            _ => {
                return Err(unavailable(
                    "Sign in to this provider through Pi, then refresh usage.",
                ));
            }
        }
        let access = valid_header(entry.get("access"));
        let expires = entry
            .get("expires")
            .and_then(integer)
            .filter(|expires| *expires >= 0);
        let (Some(access), Some(expires)) = (access, expires) else {
            return Err(error(
                "Pi credentials are invalid. Sign in through Pi again.",
            ));
        };
        if expires <= now_ms {
            return Err(NoHeldLogin::AccessExpired(
                "Pi usage is unavailable until its access token is renewed".into(),
            ));
        }
        let account_id = valid_header(entry.get("accountId"));
        if self.entry == Entry::Codex && account_id.is_none() {
            return Err(unavailable(
                "Pi's Codex account could not be identified. Sign in through Pi again.",
            ));
        }
        Ok(HeldLogin {
            access,
            expires,
            account_id,
        })
    }
}

fn codex_auth(
    access: &str,
    refresh: &str,
    id_token: Option<&str>,
    account_hint: Option<String>,
    last_refresh: Option<&str>,
) -> Option<Credential> {
    let account = access_account(access).or(account_hint)?;
    let mut tokens = Map::new();
    tokens.insert("access_token".to_owned(), access.into());
    tokens.insert("account_id".to_owned(), account.into());
    if let Some(id_token) = id_token {
        tokens.insert("id_token".to_owned(), id_token.into());
    }
    tokens.insert("refresh_token".to_owned(), refresh.into());
    let mut auth = Map::new();
    auth.insert("auth_mode".to_owned(), "chatgpt".into());
    if let Some(last_refresh) = last_refresh {
        auth.insert("last_refresh".to_owned(), last_refresh.into());
    }
    auth.insert("tokens".to_owned(), Value::Object(tokens));
    let mut auth_json = serde_json::to_string_pretty(&Value::Object(auth)).ok()?;
    auth_json.push('\n');
    Some(Credential::CodexAuth { auth_json })
}

fn unavailable(message: &str) -> NoHeldLogin {
    NoHeldLogin::Unavailable(message.to_owned())
}

fn error(message: impl Into<String>) -> NoHeldLogin {
    NoHeldLogin::Error(message.into())
}

async fn read_json(guard: &LiveGuard, path: &Path) -> Result<Option<Value>, NoHeldLogin> {
    guard
        .check(path)
        .map_err(|refused| error(format!("Could not read Pi configuration: {refused}")))?;
    let path = path.to_owned();
    let read = tokio::task::spawn_blocking(move || {
        read_bounded(&path, "pi_config_bytes", MAX_CONFIG_BYTES as u64)
    })
    .await
    .map_err(|failure| error(format!("Could not read Pi configuration: {failure}")))?;
    let bytes = match read {
        Ok(bytes) => bytes,
        Err(ReadError::Io(failure)) if failure.kind() == io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(ReadError::LimitExceeded(limit)) => {
            return Err(error(format!("Pi configuration is too large: {limit}")));
        }
        Err(ReadError::Io(_)) => {
            return Err(error(
                "Could not read Pi configuration. Check its file permissions.",
            ));
        }
    };
    let value = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|text| serde_json::from_str(text).ok())
        .ok_or_else(|| error("Pi configuration contains invalid JSON."))?;
    Ok(Some(value))
}

fn has_auth_override(value: Option<&Value>) -> bool {
    let Some(root) = object(value) else {
        return false;
    };
    ["apiKey", "baseUrl", "headers", "authHeader"]
        .iter()
        .any(|key| root.contains_key(*key))
        || root
            .get("models")
            .and_then(Value::as_array)
            .is_some_and(|models| models.iter().any(|model| has_auth_override(Some(model))))
        || object(root.get("modelOverrides"))
            .is_some_and(|models| models.values().any(|model| has_auth_override(Some(model))))
}

fn valid_header(value: Option<&Value>) -> Option<String> {
    let text = value?.as_str()?;
    let visible = !text.is_empty() && text.bytes().all(|byte| (0x21..=0x7e).contains(&byte));
    visible.then(|| text.to_owned())
}

fn integer(value: &Value) -> Option<i64> {
    if let Some(n) = value.as_i64() {
        return Some(n);
    }
    if value.as_u64().is_some() {
        return Some(i64::MAX);
    }
    let n = value.as_f64()?;
    (n.is_finite() && n.fract() == 0.0).then(|| n.clamp(i64::MIN as f64, i64::MAX as f64) as i64)
}

fn known_account(known: &[KnownLogin], access: &str, refresh: &str) -> Option<String> {
    let (access_sha, refresh_sha) = (token_digest(access), token_digest(refresh));
    known
        .iter()
        .find(|known| known.access_sha == access_sha && known.refresh_sha == refresh_sha)
        .map(|known| known.oauth_account.clone())
}

fn access_account(access: &str) -> Option<String> {
    let claims = jwt_claims(access)?;
    let id = object(claims.get(OPENAI_AUTH))?
        .get("chatgpt_account_id")?
        .as_str()?;
    (!id.is_empty()).then(|| id.to_owned())
}

fn oauth_tokens(entry: &JsonObjectText) -> Option<(String, String)> {
    if entry.string("type").as_deref() != Some("oauth") {
        return None;
    }
    Some((
        nonempty(entry.string("access"))?,
        nonempty(entry.string("refresh"))?,
    ))
}

fn expires(entry: &JsonObjectText) -> Option<i64> {
    serde_json::from_str::<Value>(entry.get("expires")?)
        .ok()?
        .as_i64()
        .filter(|expires| *expires > 0)
}

fn nonempty(text: Option<String>) -> Option<String> {
    text.filter(|text| !text.is_empty())
}

async fn link_target(path: &Path) -> Result<PathBuf, SlotError> {
    match tokio::fs::canonicalize(path).await {
        Ok(target) => Ok(target),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(path.to_owned()),
        Err(error) => Err(SlotError::io("resolve", path, error)),
    }
}

struct PiLock(PathBuf);

impl PiLock {
    async fn acquire(guard: &LiveGuard, clock: &Clock, file: &Path) -> Result<PiLock, SlotError> {
        let mut name = file.as_os_str().to_owned();
        name.push(".lock");
        let lock = PathBuf::from(name);
        guard.check(&lock)?;
        let start = tokio::time::Instant::now();
        let mut broke_stale = false;
        loop {
            match tokio::fs::create_dir(&lock).await {
                Ok(()) => return Ok(PiLock(lock)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(SlotError::io("lock", &lock, error)),
            }
            let modified = match tokio::fs::metadata(&lock).await {
                Ok(meta) => meta.modified().ok(),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(SlotError::io("inspect", &lock, error)),
            };
            let age = modified
                .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
                .and_then(|since| i64::try_from(since.as_millis()).ok())
                .map(|modified| clock.now_ms().saturating_sub(modified));
            if age.is_some_and(|age| age > PI_LOCK_STALE_MS) && !broke_stale {
                broke_stale = true;
                let _ = tokio::fs::remove_dir(&lock).await;
                continue;
            }
            let waited = start.elapsed();
            if waited >= PI_LOCK_WAIT {
                return Err(SlotError::PiLockBusy {
                    lock,
                    limit: LimitExceeded {
                        name: "pi_lock_wait_ms",
                        limit: millis(PI_LOCK_WAIT),
                        actual: millis(waited),
                    },
                });
            }
            tokio::time::sleep(PI_LOCK_RETRY.min(PI_LOCK_WAIT - waited)).await;
        }
    }
}

impl Drop for PiLock {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_dir(&self.0) {
            tracing::warn!(
                event = "harness.pi.lock_release",
                error_kind = %error.cause(),
                "cannot release pi's auth.json lock at {}",
                self.0.display()
            );
        }
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}
