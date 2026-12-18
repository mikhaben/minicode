use std::ffi::OsStr;
use std::path::PathBuf;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use minicode_harness::api::accounts::{
    BackupFile, Credential, LiveGuard, LoginSlot, SlotContext, SlotError,
};
use minicode_harness::api::json_text::JsonObjectText;
use minicode_harness::shared::keychain::Keychain;
use minicode_harness::shared::slot_files::{merge_object, read_text, remove_file, write_private};
use minicode_platform::fs::NewFileMode;
use minicode_platform::{HostOs, host_os};

pub(crate) const TOKEN_FILE: &str = "antigravity-oauth-token";
pub(crate) const KEY_FILE: &str = "minicode-gemini-api-key";
const FILE_TOKENS_ENV: &str = "AGY_CLI_FORCE_FILE_TOKEN_STORAGE";
const KEYCHAIN_SERVICE: &str = "gemini";
const KEYCHAIN_ACCOUNT: &str = "antigravity";
const KEYCHAIN_BACKUP: &str = "keychain-gemini-antigravity";
const GO_KEYRING_PREFIX: &str = "go-keyring-base64:";

enum KeychainStore {
    System(Keychain),
    #[cfg(test)]
    Memory(std::sync::Arc<std::sync::Mutex<std::collections::BTreeMap<(String, String), String>>>),
}

impl KeychainStore {
    async fn find(&self, service: &str, account: &str) -> Result<Option<String>, SlotError> {
        match self {
            KeychainStore::System(keychain) => keychain.find(service, Some(account)).await,
            #[cfg(test)]
            KeychainStore::Memory(map) => Ok(map
                .lock()
                .unwrap()
                .get(&(service.to_owned(), account.to_owned()))
                .cloned()),
        }
    }

    async fn write(&self, service: &str, account: &str, blob: &str) -> Result<(), SlotError> {
        match self {
            KeychainStore::System(keychain) => keychain.write(service, account, blob).await,
            #[cfg(test)]
            KeychainStore::Memory(map) => {
                map.lock()
                    .unwrap()
                    .insert((service.to_owned(), account.to_owned()), blob.to_owned());
                Ok(())
            }
        }
    }

    async fn delete(&self, service: &str, account: &str) -> Result<(), SlotError> {
        match self {
            KeychainStore::System(keychain) => keychain.delete(service, Some(account)).await,
            #[cfg(test)]
            KeychainStore::Memory(map) => {
                map.lock()
                    .unwrap()
                    .remove(&(service.to_owned(), account.to_owned()));
                Ok(())
            }
        }
    }
}

pub(super) struct AntigravitySlot {
    guard: LiveGuard,
    token: PathBuf,
    key: PathBuf,
    keychain: Option<KeychainStore>,
}

impl AntigravitySlot {
    pub(super) fn new(ctx: SlotContext) -> AntigravitySlot {
        let force_file = ctx
            .env
            .0
            .get(OsStr::new(FILE_TOKENS_ENV))
            .and_then(|value| value.to_str())
            .is_some_and(|value| value.eq_ignore_ascii_case("true"));
        let keychain = if host_os() == HostOs::MacOs && !force_file {
            Keychain::new(&ctx.env, ctx.guard.isolated)
                .ok()
                .map(KeychainStore::System)
        } else {
            None
        };
        AntigravitySlot {
            token: ctx.dir.join(TOKEN_FILE),
            key: ctx.dir.join(KEY_FILE),
            guard: ctx.guard,
            keychain,
        }
    }

    async fn key(&self) -> Result<Option<String>, SlotError> {
        Ok(read_text(&self.guard, &self.key)
            .await?
            .map(|raw| raw.trim().to_owned())
            .filter(|key| !key.is_empty()))
    }

    async fn keychain_raw(&self) -> Result<Option<String>, SlotError> {
        let Some(keychain) = &self.keychain else {
            return Ok(None);
        };
        keychain.find(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT).await
    }

    async fn keychain_login(&self) -> Result<Option<Credential>, SlotError> {
        let Some(raw) = self.keychain_raw().await? else {
            return Ok(None);
        };
        let decoded = decode_keyring(&raw).ok_or_else(|| SlotError::KeychainUnreadable {
            service: KEYCHAIN_SERVICE.to_owned(),
            detail: "stored Antigravity credential is not valid UTF-8".to_owned(),
        })?;
        signed_in(&decoded)
            .ok_or_else(|| SlotError::KeychainUnreadable {
                service: KEYCHAIN_SERVICE.to_owned(),
                detail: "stored Antigravity credential holds no token".to_owned(),
            })
            .map(Some)
    }

    async fn file_login(&self) -> Result<Option<Credential>, SlotError> {
        read_text(&self.guard, &self.token)
            .await?
            .map(|raw| {
                signed_in(&raw).ok_or_else(|| SlotError::Unreadable {
                    path: self.token.clone(),
                })
            })
            .transpose()
    }

    async fn login(&self) -> Result<Option<Credential>, SlotError> {
        if let Some(login) = self.keychain_login().await? {
            return Ok(Some(login));
        }
        self.file_login().await
    }

    async fn current(&self) -> Result<Option<Credential>, SlotError> {
        if let Some(key) = self.key().await? {
            return Ok(Some(gemini_key(key)));
        }
        self.login().await
    }

    async fn require(&self, expected: Option<Option<&Credential>>) -> Result<(), SlotError> {
        let Some(expected) = expected else {
            return Ok(());
        };
        let current = self.current().await?;
        if same(current.as_ref(), expected)? {
            Ok(())
        } else {
            Err(SlotError::SlotChanged {
                path: self.token.clone(),
            })
        }
    }

    async fn write_login(
        &self,
        token_json: &str,
        expected: Option<Option<&Credential>>,
    ) -> Result<(), SlotError> {
        if let Some(keychain) = &self.keychain {
            self.require(expected).await?;
            if self.key().await?.is_some() {
                remove_file(&self.guard, &self.key).await?;
            }
            let encoded = encode_keyring(token_json);
            keychain
                .write(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT, &encoded)
                .await?;
            remove_file(&self.guard, &self.token).await?;
            return Ok(());
        }
        if self.key().await?.is_some() {
            if !matches!(expected, None | Some(Some(Credential::Token { .. }))) {
                return Err(SlotError::SlotChanged {
                    path: self.key.clone(),
                });
            }
            self.require(expected).await?;
            remove_file(&self.guard, &self.key).await?;
        }
        let expected_login = match expected {
            Some(Some(Credential::Token { .. })) => Some(None),
            other => other.map(|expected| expected.cloned()),
        };
        let path = self.token.clone();
        let written = token_json.to_owned();
        merge_object(
            &self.guard,
            &self.token,
            NewFileMode::Private,
            move |existing| {
                let current = existing
                    .as_ref()
                    .map(|existing| {
                        signed_in(existing.as_str())
                            .ok_or_else(|| SlotError::Unreadable { path: path.clone() })
                    })
                    .transpose()?;
                if let Some(expected) = &expected_login
                    && !same(current.as_ref(), expected.as_ref())?
                {
                    return Err(SlotError::SlotChanged { path: path.clone() });
                }
                Ok(Some(written.clone()))
            },
        )
        .await
    }

    async fn write_key(
        &self,
        key: &str,
        expected: Option<Option<&Credential>>,
    ) -> Result<(), SlotError> {
        self.require(expected).await?;
        if let Some(keychain) = &self.keychain {
            keychain.delete(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT).await?;
        }
        remove_file(&self.guard, &self.token).await?;
        write_private(&self.guard, &self.key, format!("{key}\n")).await
    }
}

#[async_trait]
impl LoginSlot for AntigravitySlot {
    async fn read(&self) -> Result<Option<Credential>, SlotError> {
        self.current().await
    }

    async fn write(
        &self,
        c: &Credential,
        expected: Option<Option<&Credential>>,
    ) -> Result<(), SlotError> {
        match c {
            Credential::AntigravityOauth { token_json } => {
                if signed_in(token_json).is_none() {
                    return Err(SlotError::UnusableLogin {
                        path: self.token.clone(),
                        detail: "the parked Google login holds no token",
                    });
                }
                self.write_login(token_json, expected).await
            }
            Credential::Token { token, .. } => self.write_key(token, expected).await,
            Credential::ClaudeOauth { .. } | Credential::CodexAuth { .. } => {
                Err(SlotError::UnusableLogin {
                    path: self.token.clone(),
                    detail: "only a Google login or a Gemini API key can be active for Antigravity",
                })
            }
        }
    }

    async fn clear(&self, expected: Option<&Credential>) -> Result<(), SlotError> {
        if let Some(expected) = expected {
            self.require(Some(Some(expected))).await?;
        }
        remove_file(&self.guard, &self.key).await?;
        if let Some(keychain) = &self.keychain {
            keychain.delete(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT).await?;
        }
        remove_file(&self.guard, &self.token).await
    }

    async fn snapshot(&self) -> Result<Vec<(String, BackupFile)>, SlotError> {
        let mut files = Vec::new();
        if let Some(raw) = self.keychain_raw().await? {
            files.push((
                KEYCHAIN_BACKUP.to_owned(),
                BackupFile::Keychain {
                    bytes: raw,
                    service: KEYCHAIN_SERVICE.to_owned(),
                    account: KEYCHAIN_ACCOUNT.to_owned(),
                },
            ));
        }
        if let Some(raw) = read_text(&self.guard, &self.token).await? {
            files.push((TOKEN_FILE.to_owned(), BackupFile::Text(raw)));
        }
        if let Some(raw) = read_text(&self.guard, &self.key).await? {
            files.push((KEY_FILE.to_owned(), BackupFile::Text(raw)));
        }
        Ok(files)
    }

    fn accepts(&self, c: &Credential) -> bool {
        matches!(
            c,
            Credential::AntigravityOauth { .. } | Credential::Token { .. }
        )
    }

    async fn held_secrets(&self) -> Result<Option<[Option<String>; 2]>, SlotError> {
        let Some(current) = self.current().await? else {
            return Ok(None);
        };
        let secrets = current.secrets()?;
        Ok(Some([secrets.access, secrets.refresh]))
    }
}

pub(crate) fn gemini_key(key: String) -> Credential {
    Credential::Token {
        token: key,
        identity: None,
        expires_at: None,
    }
}

pub(crate) fn signed_in(raw: &str) -> Option<Credential> {
    let file = JsonObjectText::parse(raw.to_owned()).ok()?;
    let token = file.object("token")?;
    let held = |name: &str| token.string(name).is_some_and(|value| !value.is_empty());
    (held("access_token") || held("refresh_token")).then(|| Credential::AntigravityOauth {
        token_json: raw.to_owned(),
    })
}

fn encode_keyring(raw: &str) -> String {
    format!("{GO_KEYRING_PREFIX}{}", STANDARD.encode(raw.as_bytes()))
}

fn decode_keyring(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let candidate = if !trimmed.starts_with(GO_KEYRING_PREFIX)
        && !trimmed.starts_with('{')
        && !trimmed.is_empty()
    {
        hex::decode(trimmed)
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .unwrap_or_else(|| trimmed.to_owned())
    } else {
        trimmed.to_owned()
    };
    if let Some(encoded) = candidate.strip_prefix(GO_KEYRING_PREFIX) {
        let bytes = STANDARD.decode(encoded.trim()).ok()?;
        return String::from_utf8(bytes).ok();
    }
    Some(candidate)
}

fn same(current: Option<&Credential>, expected: Option<&Credential>) -> Result<bool, SlotError> {
    Ok(match (current, expected) {
        (None, None) => true,
        (Some(current), Some(expected)) => {
            current.secrets()? == expected.secrets()?
                && current.identity_key()? == expected.identity_key()?
        }
        _ => false,
    })
}

#[cfg(test)]
#[path = "slot_tests.rs"]
mod tests;
