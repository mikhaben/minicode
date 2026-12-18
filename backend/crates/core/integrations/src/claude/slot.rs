use std::path::PathBuf;

use async_trait::async_trait;

use super::keychain::{
    claude_keychain_account, claude_keychain_other_accounts, claude_keychain_services,
};
use minicode_harness::api::accounts::{
    BackupFile, Credential, LiveGuard, LoginSlot, SlotContext, SlotError,
};
use minicode_harness::api::json_text::{InvalidJson, JsonObjectText};
use minicode_harness::shared::keychain::Keychain;
use minicode_harness::shared::slot_files::{
    merge_object, read_object, read_text, remove_file, write_private,
};
use minicode_platform::fs::NewFileMode;
use minicode_platform::{HostOs, host_os, passwd_entry};

enum Location {
    Item { service: String, account: String },
    File,
}

struct Stored {
    at: Location,
    raw: String,
}

pub(crate) struct ClaudeSlot {
    guard: LiveGuard,
    dir: PathBuf,
    file: PathBuf,
    state_file: PathBuf,
    services: Vec<String>,
    keychain: Option<Result<Keychain, String>>,
    accounts: Vec<String>,
}

impl ClaudeSlot {
    pub(crate) fn new(ctx: SlotContext) -> ClaudeSlot {
        let keychain = (host_os() == HostOs::MacOs).then(|| {
            Keychain::new(&ctx.env, ctx.guard.isolated).map_err(|error| match error {
                SlotError::KeychainUnavailable { detail } => detail,
                other => other.to_string(),
            })
        });
        ClaudeSlot::with_keychain(ctx, keychain)
    }

    pub(crate) fn with_keychain(
        ctx: SlotContext,
        keychain: Option<Result<Keychain, String>>,
    ) -> ClaudeSlot {
        let SlotContext {
            native,
            dir,
            env,
            guard,
            ..
        } = ctx;
        let services = match keychain {
            Some(_) => claude_keychain_services((!native).then_some(dir.as_path())),
            None => Vec::new(),
        };
        let isolated = guard.isolated;
        let passwd = || {
            if isolated {
                None
            } else {
                passwd_entry().name.and_then(|name| name.into_string().ok())
            }
        };
        let mut accounts = vec![claude_keychain_account(&env, &passwd)];
        accounts.extend(claude_keychain_other_accounts(&env, &passwd));
        ClaudeSlot {
            file: dir.join(".credentials.json"),
            state_file: if native {
                guard.home.join(".claude.json")
            } else {
                dir.join(".claude.json")
            },
            services,
            keychain,
            accounts,
            guard,
            dir,
        }
    }

    fn own(&self) -> &str {
        &self.accounts[0]
    }

    fn keychain(&self) -> Result<&Keychain, SlotError> {
        match &self.keychain {
            Some(Ok(keychain)) => Ok(keychain),
            Some(Err(detail)) => Err(SlotError::KeychainUnavailable {
                detail: detail.clone(),
            }),
            None => Err(SlotError::KeychainUnavailable {
                detail: "this system keeps Claude logins in files".to_owned(),
            }),
        }
    }

    fn refuse(&self, detail: &'static str) -> SlotError {
        SlotError::UnusableLogin {
            path: self.dir.clone(),
            detail,
        }
    }

    fn is_own(&self, stored: &Stored) -> bool {
        matches!(&stored.at, Location::Item { account, .. } if account == self.own())
    }

    fn parse(&self, stored: &Stored) -> Result<JsonObjectText, SlotError> {
        JsonObjectText::parse(stored.raw.as_str()).map_err(|_| match &stored.at {
            Location::Item { service, .. } => SlotError::KeychainUnreadable {
                service: service.clone(),
                detail: "its text isn't a JSON object".to_owned(),
            },
            Location::File => SlotError::Unreadable {
                path: self.file.clone(),
            },
        })
    }

    async fn items(&self, service: &str) -> Result<Vec<Stored>, SlotError> {
        Ok(self
            .keychain()?
            .items(service, &self.accounts)
            .await?
            .into_iter()
            .map(|item| Stored {
                at: Location::Item {
                    service: service.to_owned(),
                    account: item.account,
                },
                raw: item.blob,
            })
            .collect())
    }

    async fn lookup(&self, service: &str) -> Result<Option<Stored>, SlotError> {
        let own = self.keychain()?.find(service, Some(self.own())).await?;
        if let Some(raw) = own.filter(|raw| holds_login(raw)) {
            return Ok(Some(Stored {
                at: Location::Item {
                    service: service.to_owned(),
                    account: self.own().to_owned(),
                },
                raw,
            }));
        }
        let mut found = self.items(service).await?;
        let index = found
            .iter()
            .position(|stored| holds_login(&stored.raw))
            .or_else(|| (!found.is_empty()).then_some(0));
        Ok(index.map(|index| found.swap_remove(index)))
    }

    async fn read_first(&self) -> Result<Option<Stored>, SlotError> {
        for service in &self.services {
            if let Some(stored) = self.lookup(service).await? {
                return Ok(Some(stored));
            }
        }
        Ok(read_text(&self.guard, &self.file).await?.map(|raw| Stored {
            at: Location::File,
            raw,
        }))
    }

    async fn write_at(&self, at: &Location, raw: String) -> Result<(), SlotError> {
        match at {
            Location::Item { service, account } => {
                self.keychain()?.write(service, account, &raw).await
            }
            Location::File => write_private(&self.guard, &self.file, raw).await,
        }
    }

    async fn strip_login(&self, stored: &Stored) -> Result<(), SlotError> {
        let mut blob = self.parse(stored)?;
        if !blob.remove("claudeAiOauth") {
            return Ok(());
        }
        if !blob.is_empty() {
            return self.write_at(&stored.at, blob.into_string()).await;
        }
        match &stored.at {
            Location::Item { service, account } => {
                self.keychain()?.delete(service, Some(account)).await
            }
            Location::File => remove_file(&self.guard, &self.file).await,
        }
    }
}

#[async_trait]
impl LoginSlot for ClaudeSlot {
    async fn read(&self) -> Result<Option<Credential>, SlotError> {
        let Some(stored) = self.read_first().await? else {
            return Ok(None);
        };
        let blob = self.parse(&stored)?;
        let has_access = blob
            .object("claudeAiOauth")
            .and_then(|oauth| oauth.string("accessToken"))
            .is_some_and(|access| !access.is_empty());
        if !has_access {
            return Ok(None);
        }
        let Some(oauth) = blob.get("claudeAiOauth") else {
            return Ok(None);
        };
        let oauth_account = read_object(&self.guard, &self.state_file)
            .await?
            .and_then(|state| state.get("oauthAccount").map(str::to_owned))
            .unwrap_or_else(|| "null".to_owned());
        Ok(Some(Credential::ClaudeOauth {
            blob: format!("{{\"claudeAiOauth\":{oauth}}}"),
            oauth_account,
        }))
    }

    async fn write(
        &self,
        c: &Credential,
        expected: Option<Option<&Credential>>,
    ) -> Result<(), SlotError> {
        let (blob, oauth_account) = match c {
            Credential::Token { .. } => {
                return Err(
                    self.refuse("a Claude token is assigned to a folder, not written into it")
                );
            }
            Credential::CodexAuth { .. } => {
                return Err(self.refuse("a Codex login cannot be activated in a Claude folder"));
            }
            Credential::AntigravityOauth { .. } => {
                return Err(self.refuse("a Google login cannot be activated in a Claude folder"));
            }
            Credential::ClaudeOauth {
                blob,
                oauth_account,
            } => (blob, oauth_account),
        };
        let unreadable = |_| self.refuse("the parked Claude credential is unreadable");
        let parked = JsonObjectText::parse(blob.as_str()).map_err(unreadable)?;
        let oauth = parked
            .get("claudeAiOauth")
            .ok_or_else(|| self.refuse("the parked Claude credential has no claudeAiOauth"))?;
        let state = read_object(&self.guard, &self.state_file).await?;
        with_oauth_account(state.clone(), oauth_account).map_err(unreadable)?;
        let existing = self.read_first().await?;
        let empty_only = matches!(expected, Some(None));
        let changed = || SlotError::SlotChanged {
            path: self.file.clone(),
        };
        let expected = expected.map(|login| login.cloned());
        let observed_account = account_json(state.as_ref());
        if !expected_matches(
            &expected,
            existing.as_ref().map(|stored| stored.raw.as_str()),
            &observed_account,
        )? {
            return Err(changed());
        }
        if let Some(service) = self.services.first().cloned() {
            let found = self.items(&service).await?;
            if empty_only && found.iter().any(|stored| holds_login(&stored.raw)) {
                return Err(changed());
            }
            if matches!(expected, Some(Some(_))) {
                for stored in found.iter().filter(|stored| holds_login(&stored.raw)) {
                    if !expected_matches(&expected, Some(&stored.raw), &observed_account)? {
                        return Err(changed());
                    }
                }
                if existing.as_ref().is_some_and(|stored| matches!(&stored.at, Location::Item { service: original, .. } if original == &service))
                    && !found.iter().any(|stored| holds_login(&stored.raw))
                {
                    return Err(changed());
                }
            }
            let own = found.iter().find(|stored| self.is_own(stored));
            let mut blob = match own {
                Some(own) => self.parse(own)?,
                None => JsonObjectText::empty_compact(),
            };
            blob.set_raw("claudeAiOauth", oauth).map_err(unreadable)?;
            let at = Location::Item {
                service,
                account: self.own().to_owned(),
            };
            self.write_at(&at, blob.into_string()).await?;
            if !empty_only {
                for other in found.iter().filter(|stored| !self.is_own(stored)) {
                    self.strip_login(other).await?;
                }
            }
        } else if expected.is_some() {
            let oauth = oauth.to_owned();
            let path = self.file.clone();
            let expected_login = expected.clone();
            let observed_account = observed_account.clone();
            merge_object(
                &self.guard,
                &self.file,
                NewFileMode::Private,
                move |existing| {
                    if !expected_matches(
                        &expected_login,
                        existing.as_ref().map(JsonObjectText::as_str),
                        &observed_account,
                    )? {
                        return Err(SlotError::SlotChanged { path: path.clone() });
                    }
                    let mut blob = existing.unwrap_or_else(JsonObjectText::empty_compact);
                    blob.set_raw("claudeAiOauth", &oauth)
                        .map_err(|_| SlotError::Unreadable { path: path.clone() })?;
                    Ok(Some(blob.into_string()))
                },
            )
            .await?;
        } else {
            let mut blob = match &existing {
                Some(stored) => self.parse(stored)?,
                None => JsonObjectText::empty_compact(),
            };
            blob.set_raw("claudeAiOauth", oauth).map_err(unreadable)?;
            self.write_at(&Location::File, blob.into_string()).await?;
        }
        let oauth_account = oauth_account.clone();
        let path = self.state_file.clone();
        merge_object(
            &self.guard,
            &self.state_file,
            NewFileMode::UserUmask,
            move |state| {
                if let Some(Some(expected)) = &expected
                    && account_identity(&account_json(state.as_ref()))?
                        != expected.identity_key()?
                {
                    return Err(SlotError::SlotChanged { path: path.clone() });
                }
                with_oauth_account(state, &oauth_account)
                    .map_err(|_| SlotError::Unreadable { path: path.clone() })
            },
        )
        .await
    }

    async fn clear(&self, expected: Option<&Credential>) -> Result<(), SlotError> {
        let state = read_object(&self.guard, &self.state_file).await?;
        if let Some(expected) = expected {
            let existing = self.read_first().await?;
            if !expected_matches(
                &Some(Some(expected.clone())),
                existing.as_ref().map(|stored| stored.raw.as_str()),
                &account_json(state.as_ref()),
            )? {
                return Err(SlotError::SlotChanged {
                    path: self.file.clone(),
                });
            }
        }
        for service in &self.services {
            for stored in self.items(service).await? {
                self.strip_login(&stored).await?;
            }
        }
        if let Some(raw) = read_text(&self.guard, &self.file).await? {
            self.strip_login(&Stored {
                at: Location::File,
                raw,
            })
            .await?;
        }
        merge_object(
            &self.guard,
            &self.state_file,
            NewFileMode::UserUmask,
            |state| {
                Ok(state.and_then(|mut state| {
                    state.remove("oauthAccount").then(|| state.into_string())
                }))
            },
        )
        .await
    }

    async fn snapshot(&self) -> Result<Vec<(String, BackupFile)>, SlotError> {
        let mut files = Vec::new();
        for (index, service) in self.services.iter().enumerate() {
            for stored in self.items(service).await? {
                let Location::Item { service, account } = stored.at else {
                    continue;
                };
                let slash = if index > 0 { "-slash" } else { "" };
                files.push((
                    format!("claude-keychain{slash}-{}.json", uri_component(&account)),
                    BackupFile::Keychain {
                        bytes: stored.raw,
                        service,
                        account,
                    },
                ));
            }
        }
        if let Some(raw) = read_text(&self.guard, &self.file).await? {
            files.push(("claude-credentials.json".to_owned(), BackupFile::Text(raw)));
        }
        if let Some(account) = read_object(&self.guard, &self.state_file)
            .await?
            .and_then(|state| state.get("oauthAccount").map(str::to_owned))
        {
            files.push((
                "claude-oauth-account.json".to_owned(),
                BackupFile::Text(account),
            ));
        }
        Ok(files)
    }

    fn accepts(&self, c: &Credential) -> bool {
        !matches!(
            c,
            Credential::CodexAuth { .. } | Credential::AntigravityOauth { .. }
        )
    }

    async fn held_secrets(&self) -> Result<Option<[Option<String>; 2]>, SlotError> {
        let Some(stored) = self.read_first().await? else {
            return Ok(None);
        };
        let oauth = self.parse(&stored)?.object("claudeAiOauth");
        let secret = |key: &str| oauth.as_ref().and_then(|oauth| oauth.string(key));
        Ok(Some([secret("accessToken"), secret("refreshToken")]))
    }
}

fn with_oauth_account(
    state: Option<JsonObjectText>,
    oauth_account: &str,
) -> Result<Option<String>, InvalidJson> {
    if oauth_account.trim() == "null" {
        return Ok(
            state.and_then(|mut state| state.remove("oauthAccount").then(|| state.into_string()))
        );
    }
    let mut state = state.unwrap_or_else(JsonObjectText::empty_pretty);
    state.set_raw("oauthAccount", oauth_account)?;
    Ok(Some(state.into_string()))
}

fn holds_login(raw: &str) -> bool {
    match JsonObjectText::parse(raw) {
        Ok(blob) => blob.has("claudeAiOauth"),
        Err(_) => true,
    }
}

fn account_json(state: Option<&JsonObjectText>) -> String {
    state
        .and_then(|state| state.get("oauthAccount"))
        .unwrap_or("null")
        .to_owned()
}

fn account_identity(oauth_account: &str) -> Result<Option<String>, SlotError> {
    Credential::ClaudeOauth {
        blob: "{}".into(),
        oauth_account: oauth_account.to_owned(),
    }
    .identity_key()
}

fn expected_matches(
    expected: &Option<Option<Credential>>,
    raw: Option<&str>,
    oauth_account: &str,
) -> Result<bool, SlotError> {
    Ok(match expected {
        None => true,
        Some(None) => !raw.is_some_and(holds_login),
        Some(Some(expected)) => match raw.filter(|raw| holds_login(raw)) {
            Some(raw) => {
                Credential::ClaudeOauth {
                    blob: raw.to_owned(),
                    oauth_account: oauth_account.to_owned(),
                }
                .secrets()?
                    == expected.secrets()?
                    && account_identity(oauth_account)? == expected.identity_key()?
            }
            None => false,
        },
    })
}

#[cfg(test)]
fn file_slot(home: &std::path::Path) -> ClaudeSlot {
    ClaudeSlot {
        guard: LiveGuard {
            home: home.to_owned(),
            isolated: false,
        },
        dir: home.to_owned(),
        file: home.join(".credentials.json"),
        state_file: home.join(".claude.json"),
        services: Vec::new(),
        keychain: None,
        accounts: Vec::new(),
    }
}

#[tokio::test]
async fn a_claude_clear_leaves_a_login_replaced_since_the_expected_read() {
    let temp = tempfile::tempdir().unwrap();
    let slot = file_slot(temp.path());
    std::fs::write(
        &slot.file,
        r#"{"claudeAiOauth":{"accessToken":"original"}}"#,
    )
    .unwrap();
    let expected = slot.read().await.unwrap().unwrap();
    let external = r#"{"claudeAiOauth":{"accessToken":"external"}}"#;
    std::fs::write(&slot.file, external).unwrap();
    assert!(matches!(
        slot.clear(Some(&expected)).await,
        Err(SlotError::SlotChanged { .. })
    ));
    assert_eq!(std::fs::read_to_string(&slot.file).unwrap(), external);
    let current = slot.read().await.unwrap().unwrap();
    slot.clear(Some(&current)).await.unwrap();
    assert!(slot.read().await.unwrap().is_none());
}

#[tokio::test]
async fn a_claude_file_login_arriving_after_the_empty_read_is_not_replaced() {
    let temp = tempfile::tempdir().unwrap();
    let slot = file_slot(temp.path());
    assert!(slot.read().await.unwrap().is_none());
    let external = r#"{"claudeAiOauth":{"accessToken":"external"}}"#;
    std::fs::write(&slot.file, external).unwrap();
    let attempted = Credential::ClaudeOauth {
        blob: r#"{"claudeAiOauth":{"accessToken":"attempted"}}"#.into(),
        oauth_account: "null".into(),
    };
    assert!(matches!(
        slot.write(&attempted, Some(None)).await,
        Err(SlotError::SlotChanged { .. })
    ));
    assert_eq!(std::fs::read_to_string(&slot.file).unwrap(), external);
    assert!(!slot.state_file.exists());
}

#[tokio::test]
async fn a_claude_repair_cannot_replace_a_different_login_seen_by_the_writer() {
    let temp = tempfile::tempdir().unwrap();
    let slot = file_slot(temp.path());
    let original = r#"{"claudeAiOauth":{"accessToken":"original"}}"#;
    let external = r#"{"claudeAiOauth":{"accessToken":"external"}}"#;
    std::fs::write(&slot.file, original).unwrap();
    let expected = slot.read().await.unwrap().unwrap();
    std::fs::write(&slot.file, external).unwrap();
    let repaired = Credential::ClaudeOauth {
        blob: r#"{"claudeAiOauth":{"accessToken":"repaired"}}"#.into(),
        oauth_account: "null".into(),
    };
    assert!(matches!(
        slot.write(&repaired, Some(Some(&expected))).await,
        Err(SlotError::SlotChanged { .. })
    ));
    assert_eq!(std::fs::read_to_string(&slot.file).unwrap(), external);
    assert!(!slot.state_file.exists());
}

use minicode_harness::shared::encode_uri_component as uri_component;
