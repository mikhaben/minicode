use super::*;

pub(super) fn signed_in(
    record: &mut Record,
    credential: &Credential,
    now: i64,
) -> Result<(), AccountsError> {
    record.identity = credential.identity()?.or(record.identity.take());
    record.expires_at = credential.expires_at()?;
    record.refresh_uncertain = false;
    record.refresh_retried = false;
    record.refreshed_at = Some(now);
    Ok(())
}

pub(super) struct Written {
    pub(super) place_id: String,
    pub(super) account_id: String,
    pub(super) fingerprint: Fingerprint,
}

impl Written {
    pub(super) fn entry(&self) -> JournalEntry {
        JournalEntry::Written {
            place_id: self.place_id.clone(),
            account_id: self.account_id.clone(),
            fingerprint: self.fingerprint.clone(),
            replaces: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Running {
    Refuse,
    Stop,
    Keep,
}

impl Running {
    pub(crate) fn stop_if(force: bool) -> Running {
        if force {
            Running::Stop
        } else {
            Running::Refuse
        }
    }

    pub(super) fn force(self, place: &str) -> Result<bool, AccountsError> {
        match self {
            Running::Refuse => Ok(false),
            Running::Stop => Ok(true),
            Running::Keep => Err(conflict(
                "keep_running_unsupported",
                format!(
                    "This change rewrites the login in {place}, so the sessions there must stop; only a setup token change can keep them running"
                ),
            )),
        }
    }
}

pub(super) fn keeps_no_token(place: &str) -> AccountsError {
    conflict(
        "keep_running_unsupported",
        format!(
            "No setup token is assigned to {place}, so parking rewrites its login and the sessions there must stop"
        ),
    )
}

pub(crate) fn conflict(reason: &'static str, message: impl Into<String>) -> AccountsError {
    AccountsError::Refused {
        code: Refusal::Conflict,
        reason,
        message: message.into(),
    }
}

pub(super) fn already_active(place: &str) -> AccountsError {
    conflict(
        "already_active",
        format!("This account is already active in {place}"),
    )
}

pub(crate) fn annotated(source: AccountsError, note: String) -> AccountsError {
    AccountsError::Annotated {
        source: Box::new(source),
        note,
    }
}

pub(crate) fn in_place(place: &str) -> impl Fn(AccountsError) -> AccountsError + '_ {
    move |error| match error {
        AccountsError::BadCredential { .. } => AccountsError::PlaceUnreadable {
            message: format!("The login in {place} is unreadable"),
        },
        other => other,
    }
}

pub(super) fn parked_unreadable(id: String) -> impl Fn(AccountsError) -> AccountsError {
    move |error| match error {
        AccountsError::BadCredential { .. } => AccountsError::PlaceUnreadable {
            message: format!("The parked credential of account {id} is unreadable"),
        },
        other => other,
    }
}

pub(crate) fn guard_login(
    pool: &Pool,
    provider: Provider,
    credential: &Credential,
    id: &str,
) -> Result<(), AccountsError> {
    if matches!(credential, Credential::Token { .. }) {
        return Ok(());
    }
    let Some(expires) = credential.expires_at()? else {
        return Ok(());
    };
    let remaining = expires.saturating_sub(pool.now()).div_euclid(1000);
    if remaining > 0 && remaining <= REFRESH_GUARD_S {
        return Err(conflict(
            "login_refreshing",
            format!(
                "This login refreshes within {} min; try again after it has",
                (remaining + 59) / 60
            ),
        ));
    }
    if remaining <= 0 && !id.starts_with('@') {
        return Err(conflict(
            "login_expired",
            format!(
                "The login in {} has expired; open the CLI there once so it refreshes, then try \
                 again",
                pool.label(provider, id)
            ),
        ));
    }
    Ok(())
}

pub(crate) fn require_identity(
    credential: &Credential,
    place: &str,
    strict: bool,
) -> Result<(), AccountsError> {
    let missing = match credential {
        Credential::ClaudeOauth { .. } => credential.identity_key()?.is_none().then_some(
            "oauthAccount.accountUuid and oauthAccount.organizationUuid in .claude.json",
        ),
        Credential::CodexAuth { .. } => {
            if strict && !has_id_token(credential)? {
                Some("tokens.id_token in auth.json")
            } else if credential.identity_key()?.is_none() {
                Some("a ChatGPT account id in auth.json")
            } else {
                None
            }
        }
        Credential::AntigravityOauth { .. } => {
            let secrets = credential.secrets()?;
            let has_token = secrets.access.is_some() || secrets.refresh.is_some();
            (!has_token && credential.identity_key()?.is_none())
                .then_some("a Google token in antigravity-oauth-token")
        }
        Credential::Token { .. } => None,
    };
    match missing {
        Some(missing) => Err(conflict(
            "identity_missing",
            format!("The login in {place} has no {missing}; log in to it again first"),
        )),
        None => Ok(()),
    }
}

pub(crate) fn has_id_token(credential: &Credential) -> Result<bool, AccountsError> {
    let Credential::CodexAuth { auth_json } = credential else {
        return Ok(true);
    };
    let auth = JsonObjectText::parse(auth_json.as_str())
        .map_err(|_| AccountsError::BadCredential { what: "credential" })?;
    let raw = auth
        .object("tokens")
        .and_then(|tokens| tokens.get("id_token").map(str::to_owned));
    Ok(
        match raw.and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok()) {
            None | Some(serde_json::Value::Null) => false,
            Some(serde_json::Value::Bool(value)) => value,
            Some(serde_json::Value::String(text)) => !text.is_empty(),
            Some(serde_json::Value::Number(number)) => number.as_f64().is_some_and(|n| n != 0.0),
            Some(_) => true,
        },
    )
}

pub(super) fn token_fields(credential: &Credential) -> (&'static str, &'static [&'static str]) {
    match credential {
        Credential::ClaudeOauth { .. } => (
            "claudeAiOauth",
            &["accessToken", "refreshToken", "expiresAt"],
        ),
        _ => ("tokens", &["access_token", "refresh_token", "id_token"]),
    }
}

pub(crate) fn shell_of(credential: &Credential) -> Result<Option<Credential>, AccountsError> {
    let bad = || AccountsError::BadCredential { what: "credential" };
    let (text, oauth_account) = match credential {
        Credential::Token { .. } | Credential::AntigravityOauth { .. } => return Ok(None),
        Credential::ClaudeOauth {
            blob,
            oauth_account,
        } => (blob, Some(oauth_account)),
        Credential::CodexAuth { auth_json } => (auth_json, None),
    };
    let (key, fields) = token_fields(credential);
    let mut value = JsonObjectText::parse(text.as_str()).map_err(|_| bad())?;
    let Some(mut tokens) = value.object(key) else {
        return Ok(None);
    };
    for field in fields {
        tokens.remove(field);
    }
    value.set_raw(key, tokens.as_str()).map_err(|_| bad())?;
    Ok(Some(match oauth_account {
        Some(oauth_account) => Credential::ClaudeOauth {
            blob: value.into_string(),
            oauth_account: oauth_account.clone(),
        },
        None => {
            value.remove("last_refresh");
            Credential::CodexAuth {
                auth_json: value.into_string(),
            }
        }
    }))
}

pub(crate) fn merge_shell(
    shell: &Credential,
    credential: &Credential,
) -> Result<Credential, AccountsError> {
    let bad = || AccountsError::BadCredential { what: "credential" };
    let (shell_text, text) = match (shell, credential) {
        (Credential::ClaudeOauth { blob: shell, .. }, Credential::ClaudeOauth { blob, .. }) => {
            (shell, blob)
        }
        (Credential::CodexAuth { auth_json: shell }, Credential::CodexAuth { auth_json }) => {
            (shell, auth_json)
        }
        _ => return Ok(credential.clone()),
    };
    let (key, fields) = token_fields(credential);
    let mut value = JsonObjectText::parse(shell_text.as_str()).map_err(|_| bad())?;
    let from = JsonObjectText::parse(text.as_str()).map_err(|_| bad())?;
    let (Some(mut tokens), Some(source)) = (value.object(key), from.object(key)) else {
        return Ok(credential.clone());
    };
    for field in fields {
        match source.get(field) {
            Some(raw) => tokens.set_raw(field, raw).map_err(|_| bad())?,
            None => {
                tokens.remove(field);
            }
        }
    }
    value.set_raw(key, tokens.as_str()).map_err(|_| bad())?;
    Ok(match (shell, credential) {
        (
            Credential::ClaudeOauth {
                oauth_account: kept,
                ..
            },
            Credential::ClaudeOauth { oauth_account, .. },
        ) => Credential::ClaudeOauth {
            blob: value.into_string(),
            oauth_account: if kept.trim() == "null" {
                oauth_account.clone()
            } else {
                kept.clone()
            },
        },
        _ => Credential::CodexAuth {
            auth_json: value.into_string(),
        },
    })
}

pub(crate) fn normalize_token(provider: Provider, raw: &str) -> Result<String, AccountsError> {
    let token: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    let (prefix, name) = match provider {
        Provider::Claude => ("sk-ant-oat", "Claude"),
        Provider::Codex => ("at-", "Codex"),
        Provider::Opencode if token.is_empty() => {
            return Err(AccountsError::BadInput {
                message: "Paste an OpenCode Go API key".to_owned(),
            });
        }
        Provider::Opencode => return Ok(token),
        Provider::Antigravity if token.is_empty() => {
            return Err(AccountsError::BadInput {
                message: "Paste a Gemini API key".to_owned(),
            });
        }
        Provider::Antigravity => return Ok(token),
    };
    if !token.starts_with(prefix) || token.len() <= prefix.len() {
        return Err(AccountsError::BadInput {
            message: format!("That does not look like a {name} token (expected {prefix}…)"),
        });
    }
    Ok(token)
}
