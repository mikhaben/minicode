use hyper::http::Method;
use serde_json::{Map, Value, json};

use minicode_harness::admission::NATIVE_PLACE;
use minicode_harness::api::json_text::JsonObjectText;
use minicode_platform::http::{HttpClient, HttpOutcome, HttpRequest};

use super::reply::{Classified, classify};
use super::{IDENTIFY_EVERY_MS, PROFILE_TIMEOUT, REFRESH_TIMEOUT, Refresher, form_value};
use crate::Provider;
use crate::env::AccountsEnv;
use crate::error::AccountsError;
use crate::http::{RESPONSE_BYTES, google_userinfo, header, https};
use crate::identity::text;
use crate::records::{
    Credential, CredentialExt, HarnessMark, RecordKind, new_record, token_digest,
};
use crate::slots::{slot, stamp};

pub(crate) const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
pub(crate) const GOOGLE_CLIENT_ID: &str =
    "1071006060591-tmhssin2h21lcre235vtolojh4g403ep.apps.googleusercontent.com";
pub(crate) const GOOGLE_CLIENT_SECRET: &str = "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";
pub(crate) const GOOGLE_DEFAULT_EXPIRES_IN: f64 = 3600.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GoogleUserInfo {
    pub(crate) id: Option<String>,
    pub(crate) email: Option<String>,
    pub(crate) name: Option<String>,
    pub(crate) hd: Option<String>,
}

impl GoogleUserInfo {
    pub(crate) fn has_identity(&self) -> bool {
        self.id.is_some() || self.email.is_some()
    }
}

pub(crate) fn google_refresh_request(refresh: &str) -> HttpRequest {
    let body = format!(
        "grant_type=refresh_token&refresh_token={}&client_id={}&client_secret={}",
        form_value(refresh),
        form_value(GOOGLE_CLIENT_ID),
        form_value(GOOGLE_CLIENT_SECRET),
    );
    https(
        Method::POST,
        GOOGLE_TOKEN_URL,
        vec![
            header("Accept", "application/json"),
            header("Content-Type", "application/x-www-form-urlencoded"),
        ],
        Some(body),
        REFRESH_TIMEOUT,
        RESPONSE_BYTES,
    )
}

pub(crate) fn google_lifetime_ms(expires_in: f64) -> i64 {
    (expires_in.max(0.0) * 1000.0).trunc() as i64
}

pub(crate) fn with_google_tokens(
    token_json: &str,
    access: &str,
    refresh: Option<&str>,
    expires_in: f64,
    id_token: Option<&str>,
    now: i64,
) -> Result<Credential, AccountsError> {
    let bad = |_| AccountsError::BadCredential { what: "credential" };
    let mut root = JsonObjectText::parse(token_json).map_err(bad)?;
    let mut held = root
        .object("token")
        .ok_or(AccountsError::BadCredential { what: "credential" })?;
    held.set_value("access_token", &access.into())
        .map_err(bad)?;
    if let Some(refresh) = refresh {
        held.set_value("refresh_token", &refresh.into())
            .map_err(bad)?;
    }
    if held.string("token_type").is_none() {
        held.set_value("token_type", &"Bearer".into())
            .map_err(bad)?;
    }
    let expires_at = now.saturating_add(google_lifetime_ms(expires_in));
    held.set_value("expiry", &stamp(expires_at).into())
        .map_err(bad)?;
    root.set_raw("token", held.as_str()).map_err(bad)?;
    if let Some(id_token) = id_token {
        root.set_value("id_token", &id_token.into()).map_err(bad)?;
    }
    Ok(Credential::AntigravityOauth {
        token_json: root.into_string(),
    })
}

pub(crate) fn parse_google_userinfo(body: &[u8]) -> Option<GoogleUserInfo> {
    let Value::Object(root) = serde_json::from_slice::<Value>(body).ok()? else {
        return None;
    };
    let info = GoogleUserInfo {
        id: text(root.get("id")).or_else(|| text(root.get("sub"))),
        email: text(root.get("email")),
        name: text(root.get("name")),
        hd: text(root.get("hd")),
    };
    if info.id.is_none() && info.email.is_none() && info.name.is_none() && info.hd.is_none() {
        return None;
    }
    Some(info)
}

pub(crate) async fn fetch_google_userinfo(
    http: &dyn HttpClient,
    access: &str,
) -> Option<GoogleUserInfo> {
    match http.send(google_userinfo(access, PROFILE_TIMEOUT)).await {
        Ok(HttpOutcome::Response { status, body, .. }) if (200..300).contains(&status) => {
            parse_google_userinfo(&body)
        }
        _ => None,
    }
}

pub(crate) struct RefreshedGoogle {
    pub(crate) access: String,
    pub(crate) refresh: Option<String>,
    pub(crate) expires_in: f64,
    pub(crate) id_token: Option<String>,
}

pub(crate) async fn refresh_google_token(
    http: &dyn HttpClient,
    refresh: &str,
    now: i64,
) -> Option<RefreshedGoogle> {
    let outcome = http.send(google_refresh_request(refresh)).await.ok()?;
    match classify(outcome, now) {
        Classified::Tokens(tokens) => Some(RefreshedGoogle {
            access: tokens.access,
            refresh: tokens.refresh,
            expires_in: tokens.expires_in,
            id_token: tokens.id_token,
        }),
        _ => None,
    }
}

pub(crate) fn merge_google_profile(
    token_json: &str,
    userinfo: Option<&GoogleUserInfo>,
    plan: Option<&str>,
) -> Option<String> {
    let mut root = match serde_json::from_str::<Value>(token_json).ok()? {
        Value::Object(map) => map,
        _ => return None,
    };
    let mut changed = false;
    if let Some(info) = userinfo {
        let mut entry = root
            .get("userinfo")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_else(Map::new);
        if let Some(id) = &info.id {
            entry.insert("id".to_owned(), json!(id));
        }
        if let Some(email) = &info.email {
            entry.insert("email".to_owned(), json!(email));
        }
        if let Some(name) = &info.name {
            entry.insert("name".to_owned(), json!(name));
        }
        if let Some(hd) = &info.hd {
            entry.insert("hd".to_owned(), json!(hd));
        }
        if !entry.is_empty() {
            root.insert("userinfo".to_owned(), Value::Object(entry));
            changed = true;
        }
    }
    if let Some(plan) = plan.map(str::trim).filter(|plan| !plan.is_empty()) {
        root.insert("plan".to_owned(), json!(plan));
        changed = true;
    }
    changed.then(|| Value::Object(root).to_string())
}

pub(crate) async fn ensure_google_identity(
    env: &AccountsEnv,
    credential: Credential,
    fetch_plan: bool,
) -> Credential {
    let Credential::AntigravityOauth { token_json } = &credential else {
        return credential;
    };
    let has_key = credential.identity_key().ok().flatten().is_some();
    let existing = credential.identity().ok().flatten();
    let needs_userinfo = !has_key
        || existing
            .as_ref()
            .is_none_or(|identity| identity.email.is_none() || identity.name.is_none());
    let needs_plan = fetch_plan
        && existing
            .as_ref()
            .is_none_or(|identity| identity.plan.is_none());
    if !needs_userinfo && !needs_plan {
        return credential;
    }
    let Ok(secrets) = credential.secrets() else {
        return credential;
    };
    let now = env.clock.now_ms();
    let expired = credential
        .expires_at()
        .ok()
        .flatten()
        .is_some_and(|expiry| expiry <= now);
    let mut updated_json = token_json.clone();
    let mut access = secrets.access.clone();
    if (expired || access.is_none())
        && let Some(refresh) = secrets.refresh.as_deref()
        && let Some(refreshed) = refresh_google_token(&*env.http, refresh, now).await
    {
        if let Ok(Credential::AntigravityOauth { token_json: next }) = with_google_tokens(
            &updated_json,
            &refreshed.access,
            refreshed.refresh.as_deref(),
            refreshed.expires_in,
            refreshed.id_token.as_deref(),
            now,
        ) {
            updated_json = next;
        }
        access = Some(refreshed.access);
    }
    let Some(access) = access.filter(|token| !token.is_empty()) else {
        return credential;
    };
    let userinfo = if needs_userinfo {
        fetch_google_userinfo(&*env.http, &access).await
    } else {
        None
    };
    let plan = if needs_plan {
        crate::usage::fetch_google_plan(&*env.http, &access).await
    } else {
        None
    };
    match merge_google_profile(&updated_json, userinfo.as_ref(), plan.as_deref()) {
        Some(merged) => Credential::AntigravityOauth { token_json: merged },
        None => Credential::AntigravityOauth {
            token_json: updated_json,
        },
    }
}

pub(super) async fn resolve_antigravity_identity(
    refresher: &Refresher,
    provider: Provider,
) -> Result<bool, AccountsError> {
    if provider != Provider::Antigravity {
        return Ok(false);
    }
    let pool = refresher.pool();
    let pooled = pool.records(provider).await?;
    let held = match slot(&pool.env, provider, NATIVE_PLACE, &pooled) {
        Ok(held) => held,
        Err(AccountsError::UnknownPlace { .. }) => return Ok(false),
        Err(error) => return Err(error),
    };
    let Some(credential @ Credential::AntigravityOauth { .. }) = held.read().await? else {
        return Ok(false);
    };
    let secrets = credential.secrets()?;
    let Some(tag_secret) = secrets.access.as_deref().or(secrets.refresh.as_deref()) else {
        return Ok(false);
    };
    let sha = token_digest(tag_secret);
    let existing = pooled
        .iter()
        .find(|record| crate::records::matches(record, &credential).unwrap_or(false))
        .cloned();
    let complete = existing.as_ref().is_some_and(|record| {
        !record.identity_key.starts_with("token:")
            && record.identity.as_ref().is_some_and(|identity| {
                identity.email.is_some() && identity.name.is_some() && identity.plan.is_some()
            })
    });
    if complete {
        return Ok(false);
    }
    let now = pool.now();
    {
        let mut identified = refresher.identified();
        if identified
            .get(&sha)
            .is_some_and(|at| now.saturating_sub(*at) < IDENTIFY_EVERY_MS)
        {
            return Ok(false);
        }
        identified.insert(sha, now);
    }
    let enriched = ensure_google_identity(&pool.env, credential.clone(), true).await;
    let Some(key) = enriched.identity_key()? else {
        return Ok(false);
    };
    let identity = enriched.identity()?;
    let mark = HarnessMark {
        place_id: NATIVE_PLACE.to_owned(),
        access_sha: secrets
            .access
            .as_deref()
            .map(token_digest)
            .unwrap_or_default(),
        refresh_sha: secrets
            .refresh
            .as_deref()
            .map(token_digest)
            .unwrap_or_default(),
    };
    let mut record = match pooled
        .into_iter()
        .find(|record| record.kind == RecordKind::Oauth && record.identity_key == key)
        .or(existing)
    {
        Some(mut record) => {
            record.identity_key = key;
            if identity.is_some() {
                record.identity = identity;
            }
            record
        }
        None => new_record(uuid::Uuid::new_v4().to_string(), provider, &enriched, now)?,
    };
    record.expires_at = enriched.expires_at()?;
    record.harness_marks.retain(|m| m.place_id != NATIVE_PLACE);
    if !mark.access_sha.is_empty() || !mark.refresh_sha.is_empty() {
        record.harness_marks.push(mark);
    }
    pool.store.save(&record).await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn google_token_refresh_preserves_refresh_token_when_omitted_and_updates_expiry() {
        let initial = json!({
            "token": {
                "access_token": "old-access",
                "refresh_token": "keep-refresh",
                "token_type": "Bearer",
                "expiry": "2026-01-01T00:00:00Z"
            },
            "auth_method": "consumer"
        })
        .to_string();
        let refreshed =
            with_google_tokens(&initial, "new-access", None, 3600.0, None, 1_000_000).unwrap();
        let secrets = refreshed.secrets().unwrap();
        assert_eq!(secrets.access.as_deref(), Some("new-access"));
        assert_eq!(secrets.refresh.as_deref(), Some("keep-refresh"));
        assert_eq!(refreshed.expires_at().unwrap(), Some(1_000_000 + 3_600_000));

        let rotated = with_google_tokens(
            &initial,
            "newer-access",
            Some("new-refresh"),
            1800.0,
            None,
            2_000_000,
        )
        .unwrap();
        let secrets = rotated.secrets().unwrap();
        assert_eq!(secrets.access.as_deref(), Some("newer-access"));
        assert_eq!(secrets.refresh.as_deref(), Some("new-refresh"));
        assert_eq!(rotated.expires_at().unwrap(), Some(2_000_000 + 1_800_000));
    }

    #[test]
    fn google_userinfo_populates_identity_and_key_without_an_id_token() {
        let raw = json!({
            "token": {
                "access_token": "access-1",
                "refresh_token": "refresh-1",
                "token_type": "Bearer",
                "expiry": "2099-01-01T00:00:00Z"
            },
            "auth_method": "consumer"
        })
        .to_string();
        let info = parse_google_userinfo(
            br#"{"id":"g-42","email":"ada@example.com","name":"Ada Lovelace","hd":"example.com"}"#,
        )
        .unwrap();
        let merged = merge_google_profile(&raw, Some(&info), Some("Google AI Ultra")).unwrap();
        let cred = Credential::AntigravityOauth { token_json: merged };
        assert_eq!(cred.identity_key().unwrap().as_deref(), Some("google:g-42"));
        let identity = cred.identity().unwrap().unwrap();
        assert_eq!(identity.email.as_deref(), Some("ada@example.com"));
        assert_eq!(identity.name.as_deref(), Some("Ada Lovelace"));
        assert_eq!(identity.organization.as_deref(), Some("example.com"));
        assert_eq!(identity.plan.as_deref(), Some("Google AI Ultra"));
    }
}
