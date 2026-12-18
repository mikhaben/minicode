use std::path::PathBuf;

use async_trait::async_trait;

use minicode_harness::api::accounts::{
    BackupFile, Credential, LiveGuard, LoginSlot, SlotContext, SlotError, stamp,
};
use minicode_harness::api::json_text::JsonObjectText;
use minicode_harness::shared::slot_files::{merge_object, read_text, remove_file};
use minicode_kernel::Clock;
use minicode_platform::fs::NewFileMode;

pub(super) struct CodexSlot {
    guard: LiveGuard,
    clock: Clock,
    path: PathBuf,
}

impl CodexSlot {
    pub(super) fn new(ctx: SlotContext) -> CodexSlot {
        CodexSlot {
            path: ctx.dir.join("auth.json"),
            guard: ctx.guard,
            clock: ctx.clock,
        }
    }

    fn refuse(&self, detail: &'static str) -> SlotError {
        SlotError::UnusableLogin {
            path: self.path.clone(),
            detail,
        }
    }
    async fn auth_file(&self) -> Result<Option<JsonObjectText>, SlotError> {
        read_text(&self.guard, &self.path)
            .await?
            .map(|raw| {
                JsonObjectText::parse(raw).map_err(|_| SlotError::Unreadable {
                    path: self.path.clone(),
                })
            })
            .transpose()
    }

    async fn write_auth(
        &self,
        c: &Credential,
        expected: Option<Option<&Credential>>,
        explicit_switch: bool,
    ) -> Result<(), SlotError> {
        if matches!(c, Credential::ClaudeOauth { .. }) {
            return Err(self.refuse("a Claude login cannot be activated in a Codex folder"));
        }
        let c = c.clone();
        let expected = expected.map(|expected| expected.cloned());
        let now = stamp(self.clock.now_ms());
        let path = self.path.clone();
        merge_object(
            &self.guard,
            &self.path,
            NewFileMode::Private,
            move |existing| {
                let current = existing.as_ref().and_then(imported);
                let api_key = existing.as_ref().is_some_and(has_api_key);
                let matches = match &expected {
                    None => true,
                    Some(None) => current.is_none() && (explicit_switch || !api_key),
                    Some(Some(expected)) => holds(existing.as_ref(), expected)?,
                };
                if !matches {
                    return Err(SlotError::SlotChanged { path: path.clone() });
                }
                auth_text(existing, &c, &now)
                    .map(Some)
                    .map_err(|detail| SlotError::UnusableLogin {
                        path: path.clone(),
                        detail,
                    })
            },
        )
        .await
    }
}

#[async_trait]
impl LoginSlot for CodexSlot {
    async fn read(&self) -> Result<Option<Credential>, SlotError> {
        Ok(self.auth_file().await?.as_ref().and_then(imported))
    }

    async fn occupied(&self) -> Result<bool, SlotError> {
        Ok(self
            .auth_file()
            .await?
            .as_ref()
            .is_some_and(|auth| has_api_key(auth) || imported(auth).is_some()))
    }

    async fn write(
        &self,
        c: &Credential,
        expected: Option<Option<&Credential>>,
    ) -> Result<(), SlotError> {
        self.write_auth(c, expected, false).await
    }

    async fn write_switched(&self, c: &Credential) -> Result<(), SlotError> {
        self.write_auth(c, Some(None), true).await
    }

    async fn clear(&self, expected: Option<&Credential>) -> Result<(), SlotError> {
        if let Some(expected) = expected
            && !holds(self.auth_file().await?.as_ref(), expected)?
        {
            return Err(SlotError::SlotChanged {
                path: self.path.clone(),
            });
        }
        remove_file(&self.guard, &self.path).await
    }

    async fn snapshot(&self) -> Result<Vec<(String, BackupFile)>, SlotError> {
        Ok(read_text(&self.guard, &self.path)
            .await?
            .map(|raw| ("auth.json".to_owned(), BackupFile::Text(raw)))
            .into_iter()
            .collect())
    }

    fn accepts(&self, c: &Credential) -> bool {
        !matches!(
            c,
            Credential::ClaudeOauth { .. } | Credential::AntigravityOauth { .. }
        )
    }

    async fn held_secrets(&self) -> Result<Option<[Option<String>; 2]>, SlotError> {
        Err(SlotError::Unreadable {
            path: self.path.clone(),
        })
    }
}

fn has_api_key(auth: &JsonObjectText) -> bool {
    auth.string("OPENAI_API_KEY")
        .is_some_and(|value| !value.is_empty())
}

fn imported(auth: &JsonObjectText) -> Option<Credential> {
    if let Some(token) = auth
        .string("personal_access_token")
        .filter(|token| !token.is_empty())
    {
        return Some(Credential::Token {
            token,
            identity: None,
            expires_at: None,
        });
    }
    auth.object("tokens")
        .and_then(|tokens| tokens.string("access_token"))
        .filter(|access| !access.is_empty())
        .map(|_| Credential::CodexAuth {
            auth_json: auth.as_str().to_owned(),
        })
}

fn auth_text(
    existing: Option<JsonObjectText>,
    c: &Credential,
    now: &str,
) -> Result<String, &'static str> {
    let invalid = |_| "the parked Codex login is unreadable";
    match c {
        Credential::ClaudeOauth { .. } => {
            Err("a Claude login cannot be activated in a Codex folder")
        }
        Credential::AntigravityOauth { .. } => {
            Err("a Google login cannot be activated in a Codex folder")
        }
        Credential::Token { token, .. } => {
            let mut auth = existing.unwrap_or_else(JsonObjectText::empty_pretty);
            auth.remove("tokens");
            auth.remove("last_refresh");
            auth.set_value("auth_mode", &"personalAccessToken".into())
                .map_err(invalid)?;
            auth.set_value("personal_access_token", &token.as_str().into())
                .map_err(invalid)?;
            auth.set_raw("OPENAI_API_KEY", "null").map_err(invalid)?;
            Ok(auth.into_string())
        }
        Credential::CodexAuth { auth_json } => {
            let mut parked = JsonObjectText::parse(auth_json.as_str()).map_err(invalid)?;
            let stamped = !parked.has("last_refresh");
            if stamped {
                parked
                    .set_value("last_refresh", &now.into())
                    .map_err(invalid)?;
            }
            match existing {
                None if !stamped && parked.is_null_or_missing("OPENAI_API_KEY") => {
                    Ok(auth_json.clone())
                }
                None => {
                    parked.set_raw("OPENAI_API_KEY", "null").map_err(invalid)?;
                    Ok(parked.into_string())
                }
                Some(mut auth) => {
                    for key in ["auth_mode", "tokens", "last_refresh"] {
                        match parked.get(key) {
                            Some(raw) => auth.set_raw(key, raw).map_err(invalid)?,
                            None => {
                                auth.remove(key);
                            }
                        }
                    }
                    auth.remove("personal_access_token");
                    auth.set_raw("OPENAI_API_KEY", "null").map_err(invalid)?;
                    Ok(auth.into_string())
                }
            }
        }
    }
}

fn holds(existing: Option<&JsonObjectText>, expected: &Credential) -> Result<bool, SlotError> {
    let Some(existing) = existing.filter(|existing| !has_api_key(existing)) else {
        return Ok(false);
    };
    Ok(match imported(existing) {
        Some(current) => {
            current.secrets()? == expected.secrets()?
                && current.identity_key()? == expected.identity_key()?
        }
        None => false,
    })
}

#[cfg(test)]
fn auth_slot(home: &std::path::Path) -> CodexSlot {
    CodexSlot {
        guard: LiveGuard {
            home: home.to_owned(),
            isolated: false,
        },
        clock: Clock::system(),
        path: home.join("auth.json"),
    }
}

#[tokio::test]
async fn a_codex_clear_leaves_a_login_replaced_since_the_expected_read() {
    let temp = tempfile::tempdir().unwrap();
    let slot = auth_slot(temp.path());
    let original = r#"{"tokens":{"access_token":"original","account_id":"first"}}"#;
    std::fs::write(&slot.path, original).unwrap();
    let expected = slot.read().await.unwrap().unwrap();
    let external = r#"{"tokens":{"access_token":"external","account_id":"second"}}"#;
    std::fs::write(&slot.path, external).unwrap();
    assert!(matches!(
        slot.clear(Some(&expected)).await,
        Err(SlotError::SlotChanged { .. })
    ));
    assert_eq!(std::fs::read_to_string(&slot.path).unwrap(), external);
    let current = slot.read().await.unwrap().unwrap();
    slot.clear(Some(&current)).await.unwrap();
    assert!(!slot.path.exists());
}

#[tokio::test]
async fn a_codex_login_arriving_after_the_empty_read_is_not_replaced() {
    let temp = tempfile::tempdir().unwrap();
    let slot = auth_slot(temp.path());
    assert!(slot.read().await.unwrap().is_none());
    let external = r#"{"tokens":{"access_token":"external"}}"#;
    std::fs::write(&slot.path, external).unwrap();
    let attempted = Credential::CodexAuth {
        auth_json: r#"{"tokens":{"access_token":"attempted"}}"#.into(),
    };
    assert!(matches!(
        slot.write(&attempted, Some(None)).await,
        Err(SlotError::SlotChanged { .. })
    ));
    assert_eq!(std::fs::read_to_string(&slot.path).unwrap(), external);
}

#[tokio::test]
async fn a_codex_api_key_is_not_an_empty_slot() {
    let temp = tempfile::tempdir().unwrap();
    let slot = auth_slot(temp.path());
    let external = r#"{"auth_mode":"apikey","OPENAI_API_KEY":"fixture-api-key"}"#;
    std::fs::write(&slot.path, external).unwrap();
    assert!(
        slot.read().await.unwrap().is_none(),
        "the key is not a pool login"
    );
    assert!(slot.occupied().await.unwrap());
    let attempted = Credential::CodexAuth {
        auth_json: r#"{"tokens":{"access_token":"attempted"}}"#.into(),
    };
    assert!(matches!(
        slot.write(&attempted, Some(None)).await,
        Err(SlotError::SlotChanged { .. })
    ));
    assert_eq!(std::fs::read_to_string(&slot.path).unwrap(), external);
}

#[tokio::test]
async fn a_codex_repair_cannot_replace_a_different_login_seen_by_the_writer() {
    let temp = tempfile::tempdir().unwrap();
    let slot = auth_slot(temp.path());
    let original = r#"{"tokens":{"access_token":"original","account_id":"first"}}"#;
    let external = r#"{"tokens":{"access_token":"external","account_id":"second"}}"#;
    std::fs::write(&slot.path, original).unwrap();
    let expected = slot.read().await.unwrap().unwrap();
    std::fs::write(&slot.path, external).unwrap();
    let repaired = Credential::CodexAuth {
        auth_json: r#"{"tokens":{"access_token":"repaired","account_id":"first"}}"#.into(),
    };
    assert!(matches!(
        slot.write(&repaired, Some(Some(&expected))).await,
        Err(SlotError::SlotChanged { .. })
    ));
    assert_eq!(std::fs::read_to_string(&slot.path).unwrap(), external);
}
