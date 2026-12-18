use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hyper::http::Method;
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};

use minicode_harness::api::accounts::{jwt_claims, stamp};
use minicode_platform::http::{HttpClient, HttpOutcome, HttpRequest};

use super::super::Provider;
use super::super::http::{RESPONSE_BYTES, claude_profile, google_userinfo, header, https};
use super::super::identity::{object, text};
use super::super::oauth::google::{
    GOOGLE_DEFAULT_EXPIRES_IN, google_lifetime_ms, parse_google_userinfo,
};
use super::super::oauth::{
    CLAUDE_CLIENT_ID, CLAUDE_TOKEN_URL, CODEX_CLIENT_ID, CODEX_TOKEN_URL, GOOGLE_CLIENT_ID,
    GOOGLE_CLIENT_SECRET, GOOGLE_TOKEN_URL, PROFILE_TIMEOUT, REFRESH_TIMEOUT, claude_lifetime_ms,
    claude_oauth_account, form_value, parse_claude_profile,
};
use super::super::records::Credential;
use super::super::usage::{fetch_google_plan, response_limit};
use super::Failure;

const CLAUDE_AUTHORIZE_URL: &str = "https://claude.ai/oauth/authorize";

const CLAUDE_SCOPES: &str = "org:create_api_key user:profile user:inference \
                             user:sessions:claude_code user:mcp_servers user:file_upload";

pub(crate) const CLAUDE_CODE_REDIRECT: &str = "https://console.anthropic.com/oauth/code/callback";

const CLAUDE_TOKEN_FALLBACK_URL: &str = "https://console.anthropic.com/v1/oauth/token";

const CLAUDE_EXCHANGE_AGENT: &str = "axios/1.7.9";

const CLAUDE_DEFAULT_EXPIRES_IN: f64 = 3600.0;

const PROFILE_ATTEMPTS: u32 = 3;
const PROFILE_RETRY: Duration = Duration::from_secs(2);

pub(super) const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(
    REFRESH_TIMEOUT.as_secs() * 2
        + PROFILE_TIMEOUT.as_secs() * PROFILE_ATTEMPTS as u64
        + PROFILE_RETRY.as_secs() * (PROFILE_ATTEMPTS as u64 - 1),
);

pub(crate) const CLAUDE_SUCCESS_URL: &str =
    "https://platform.claude.com/oauth/code/success?app=claude-code";

const CODEX_AUTHORIZE_URL: &str = "https://auth.openai.com/oauth/authorize";
const CODEX_SCOPES: &str = "openid profile email offline_access";

pub(crate) const CODEX_DEVICE_REDIRECT: &str = "https://auth.openai.com/deviceauth/callback";

const GOOGLE_AUTHORIZE_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const GOOGLE_SCOPES: &str = "https://www.googleapis.com/auth/cloud-platform \
                             https://www.googleapis.com/auth/userinfo.email \
                             https://www.googleapis.com/auth/userinfo.profile";

const OPENAI_AUTH: &str = "https://api.openai.com/auth";

#[derive(Clone)]
pub(crate) struct Pkce {
    pub verifier: String,
    pub challenge: String,
    pub state: String,
}

impl Pkce {
    pub(crate) fn new() -> Pkce {
        let verifier = random_text();
        Pkce {
            challenge: challenge(&verifier),
            verifier,
            state: random_text(),
        }
    }
}

fn random_text() -> String {
    URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>())
}

pub(crate) fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

pub(crate) fn authorize_url(provider: Provider, pkce: &Pkce, redirect: &str) -> Option<String> {
    let (base, params): (&str, Vec<(&str, &str)>) = match provider {
        Provider::Claude => (
            CLAUDE_AUTHORIZE_URL,
            vec![
                ("code", "true"),
                ("client_id", CLAUDE_CLIENT_ID),
                ("response_type", "code"),
                ("redirect_uri", redirect),
                ("scope", CLAUDE_SCOPES),
                ("code_challenge", &pkce.challenge),
                ("code_challenge_method", "S256"),
                ("state", &pkce.state),
            ],
        ),
        Provider::Codex => (
            CODEX_AUTHORIZE_URL,
            vec![
                ("response_type", "code"),
                ("client_id", CODEX_CLIENT_ID),
                ("redirect_uri", redirect),
                ("scope", CODEX_SCOPES),
                ("code_challenge", &pkce.challenge),
                ("code_challenge_method", "S256"),
                ("state", &pkce.state),
                ("id_token_add_organizations", "true"),
                ("codex_cli_simplified_flow", "true"),
            ],
        ),
        Provider::Antigravity => (
            GOOGLE_AUTHORIZE_URL,
            vec![
                ("client_id", GOOGLE_CLIENT_ID),
                ("redirect_uri", redirect),
                ("response_type", "code"),
                ("scope", GOOGLE_SCOPES),
                ("access_type", "offline"),
                ("prompt", "consent"),
                ("code_challenge", &pkce.challenge),
                ("code_challenge_method", "S256"),
                ("state", &pkce.state),
            ],
        ),
        Provider::Opencode => return None,
    };
    let query: Vec<String> = params
        .into_iter()
        .map(|(key, value)| format!("{key}={}", form_value(value)))
        .collect();
    Some(format!("{base}?{}", query.join("&")))
}

pub(crate) struct Grant {
    pub code: String,
    pub verifier: String,
    pub redirect: String,
    pub state: String,
}

struct Tokens {
    access: String,
    refresh: String,
    expires_in: Option<f64>,
    id_token: Option<String>,
    scope: Option<String>,
}

pub(crate) async fn exchange(
    http: &dyn HttpClient,
    provider: Provider,
    grant: &Grant,
    now: i64,
) -> Result<Credential, Failure> {
    match provider {
        Provider::Claude => {
            let tokens = claude_tokens(http, grant).await?;
            claude_credential(http, tokens, now).await
        }
        Provider::Codex => {
            let body = format!(
                "grant_type=authorization_code&code={}&client_id={}&code_verifier={}&redirect_uri={}",
                form_value(&grant.code),
                form_value(CODEX_CLIENT_ID),
                form_value(&grant.verifier),
                form_value(&grant.redirect)
            );
            let answer = http
                .send(post(
                    CODEX_TOKEN_URL,
                    "application/x-www-form-urlencoded",
                    body,
                    None,
                ))
                .await;
            codex_credential(token_answer(answer, Provider::Codex)?, now)
        }
        Provider::Opencode => Err(Failure::new(
            "flow_unsupported",
            "OpenCode keys are pasted, not signed in to",
        )),
        Provider::Antigravity => {
            let body = format!(
                "grant_type=authorization_code&code={}&client_id={}&client_secret={}&code_verifier={}&redirect_uri={}",
                form_value(&grant.code),
                form_value(GOOGLE_CLIENT_ID),
                form_value(GOOGLE_CLIENT_SECRET),
                form_value(&grant.verifier),
                form_value(&grant.redirect)
            );
            let answer = http
                .send(post(
                    GOOGLE_TOKEN_URL,
                    "application/x-www-form-urlencoded",
                    body,
                    None,
                ))
                .await;
            let tokens = token_answer(answer, Provider::Antigravity)?;
            google_credential(http, tokens, now).await
        }
    }
}

async fn claude_tokens(http: &dyn HttpClient, grant: &Grant) -> Result<Tokens, Failure> {
    let body = json!({
        "grant_type": "authorization_code",
        "client_id": CLAUDE_CLIENT_ID,
        "code": grant.code,
        "state": grant.state,
        "redirect_uri": grant.redirect,
        "code_verifier": grant.verifier,
    })
    .to_string();
    let request = |url: &str| {
        post(
            url,
            "application/json",
            body.clone(),
            Some(CLAUDE_EXCHANGE_AGENT),
        )
    };
    let answer = http.send(request(CLAUDE_TOKEN_URL)).await;
    let answer = match answer {
        Ok(HttpOutcome::Response {
            status: 404,
            ref body,
            ..
        }) if crate::provider_error::Restriction::parse(body).is_none() => {
            http.send(request(CLAUDE_TOKEN_FALLBACK_URL)).await
        }
        other => other,
    };
    token_answer(answer, Provider::Claude)
}

fn token_answer(
    answer: Result<HttpOutcome, minicode_platform::http::HttpReadLimit>,
    provider: Provider,
) -> Result<Tokens, Failure> {
    let (status, body) = match answer {
        Ok(HttpOutcome::Response { status, body, .. }) => (status, body),
        Ok(HttpOutcome::Declined(why) | HttpOutcome::Ambiguous(why)) => {
            return Err(Failure::new(
                "exchange_failed",
                format!("The sign-in couldn't reach the provider: {why}"),
            ));
        }
        Err(limit) => {
            return Err(Failure::new(
                "exchange_failed",
                format!("The provider's {}", response_limit(limit)),
            ));
        }
    };
    if !(200..300).contains(&status)
        && provider == Provider::Claude
        && let Some(restriction) = super::super::provider_error::Restriction::parse(&body)
    {
        return Err(Failure::provider(provider, restriction.code(), None));
    }
    if (400..500).contains(&status) {
        return Err(Failure::new(
            "code_rejected",
            format!(
                "The provider refused the sign-in code (HTTP {status}); open the sign-in page again"
            ),
        ));
    }
    let parsed = serde_json::from_slice::<Value>(&body).ok();
    let field = |key: &str| parsed.as_ref().and_then(|value| text(value.get(key)));
    match (status, field("access_token"), field("refresh_token")) {
        (200..=299, Some(access), Some(refresh)) => Ok(Tokens {
            access,
            refresh,
            expires_in: parsed
                .as_ref()
                .and_then(|value| value.get("expires_in"))
                .and_then(Value::as_f64)
                .filter(|value| value.is_finite()),
            id_token: field("id_token"),
            scope: field("scope"),
        }),
        (200..=299, _, _) => Err(Failure::new(
            "exchange_failed",
            "The provider's answer holds no access and refresh token",
        )),
        _ => Err(Failure::new(
            "exchange_failed",
            format!("The provider failed the sign-in (HTTP {status})"),
        )),
    }
}

async fn claude_credential(
    http: &dyn HttpClient,
    tokens: Tokens,
    now: i64,
) -> Result<Credential, Failure> {
    let mut identified = None;
    let mut refused_with = None;
    for attempt in 1..=PROFILE_ATTEMPTS {
        let answer = http
            .send(claude_profile(&tokens.access, PROFILE_TIMEOUT))
            .await;
        match answer {
            Ok(HttpOutcome::Response { status, body, .. }) if (200..300).contains(&status) => {
                identified = parse_claude_profile(&body);
                break;
            }
            Ok(HttpOutcome::Response { status, body, .. }) => {
                refused_with = Some(status);
                if let Some(restriction) = super::super::provider_error::Restriction::parse(&body) {
                    return Err(Failure::provider(
                        Provider::Claude,
                        restriction.code(),
                        None,
                    ));
                }
                if status != 429 && status < 500 {
                    break;
                }
            }
            Err(_) => break,
            Ok(_) => {}
        }
        if attempt < PROFILE_ATTEMPTS {
            tokio::time::sleep(PROFILE_RETRY).await;
        }
    }
    let Some((key, identity)) = identified else {
        return Err(Failure::new(
            "profile_failed",
            match refused_with {
                Some(status) => {
                    format!("Claude didn't say which account signed in (HTTP {status}); try again")
                }
                None => "Claude didn't say which account signed in: no answer; try again".into(),
            },
        ));
    };
    let expires_in = tokens.expires_in.unwrap_or(CLAUDE_DEFAULT_EXPIRES_IN);
    let scopes: Vec<Value> = tokens
        .scope
        .as_deref()
        .unwrap_or(CLAUDE_SCOPES)
        .split_whitespace()
        .map(Value::from)
        .collect();
    let mut held = Map::new();
    held.insert("accessToken".to_owned(), tokens.access.into());
    held.insert("refreshToken".to_owned(), tokens.refresh.into());
    held.insert(
        "expiresAt".to_owned(),
        now.saturating_add(claude_lifetime_ms(expires_in)).into(),
    );
    held.insert("scopes".to_owned(), Value::Array(scopes));
    let mut blob = Map::new();
    blob.insert("claudeAiOauth".to_owned(), Value::Object(held));
    Ok(Credential::ClaudeOauth {
        blob: Value::Object(blob).to_string(),
        oauth_account: claude_oauth_account(&key, &identity),
    })
}

async fn google_credential(
    http: &dyn HttpClient,
    tokens: Tokens,
    now: i64,
) -> Result<Credential, Failure> {
    let mut userinfo = None;
    let mut refused_with = None;
    for attempt in 1..=PROFILE_ATTEMPTS {
        let answer = http
            .send(google_userinfo(&tokens.access, PROFILE_TIMEOUT))
            .await;
        match answer {
            Ok(HttpOutcome::Response { status, body, .. }) if (200..300).contains(&status) => {
                userinfo = parse_google_userinfo(&body);
                break;
            }
            Ok(HttpOutcome::Response { status, .. }) => {
                refused_with = Some(status);
                if status != 429 && status < 500 {
                    break;
                }
            }
            Err(_) => break,
            Ok(_) => {}
        }
        if attempt < PROFILE_ATTEMPTS {
            tokio::time::sleep(PROFILE_RETRY).await;
        }
    }
    let has_userinfo = userinfo.as_ref().is_some_and(|info| info.has_identity());
    let has_id_token = tokens
        .id_token
        .as_deref()
        .and_then(jwt_claims)
        .is_some_and(|claims| {
            text(claims.get("sub")).is_some() || text(claims.get("email")).is_some()
        });
    if !has_userinfo && !has_id_token {
        return Err(Failure::new(
            "profile_failed",
            match refused_with {
                Some(status) => {
                    format!("Google didn't say which account signed in (HTTP {status}); try again")
                }
                None => "Google didn't say which account signed in: no answer; try again".into(),
            },
        ));
    }
    let plan = fetch_google_plan(http, &tokens.access).await;
    let expires_in = tokens.expires_in.unwrap_or(GOOGLE_DEFAULT_EXPIRES_IN);
    let expiry = stamp(now.saturating_add(google_lifetime_ms(expires_in)));
    let mut root = Map::new();
    root.insert(
        "token".to_owned(),
        json!({
            "access_token": tokens.access,
            "refresh_token": tokens.refresh,
            "token_type": "Bearer",
            "expiry": expiry,
        }),
    );
    root.insert("auth_method".to_owned(), json!("consumer"));
    if let Some(id_token) = tokens.id_token {
        root.insert("id_token".to_owned(), json!(id_token));
    }
    if let Some(info) = userinfo {
        let mut entry = Map::new();
        if let Some(id) = info.id {
            entry.insert("id".to_owned(), json!(id));
        }
        if let Some(email) = info.email {
            entry.insert("email".to_owned(), json!(email));
        }
        if let Some(name) = info.name {
            entry.insert("name".to_owned(), json!(name));
        }
        if let Some(hd) = info.hd {
            entry.insert("hd".to_owned(), json!(hd));
        }
        if !entry.is_empty() {
            root.insert("userinfo".to_owned(), Value::Object(entry));
        }
    }
    if let Some(plan) = plan {
        root.insert("plan".to_owned(), json!(plan));
    }
    Ok(Credential::AntigravityOauth {
        token_json: Value::Object(root).to_string(),
    })
}

fn codex_credential(tokens: Tokens, now: i64) -> Result<Credential, Failure> {
    let Some(id_token) = tokens.id_token else {
        return Err(Failure::new(
            "exchange_failed",
            "Codex's answer holds no id_token",
        ));
    };
    let account = [id_token.as_str(), tokens.access.as_str()]
        .into_iter()
        .filter_map(jwt_claims)
        .find_map(|claims| text(object(claims.get(OPENAI_AUTH))?.get("chatgpt_account_id")));
    let Some(account) = account else {
        return Err(Failure::new(
            "exchange_failed",
            "Codex's tokens name no ChatGPT account",
        ));
    };
    let auth = json!({
        "OPENAI_API_KEY": null,
        "auth_mode": "chatgpt",
        "tokens": {
            "access_token": tokens.access,
            "refresh_token": tokens.refresh,
            "id_token": id_token,
            "account_id": account,
        },
        "last_refresh": stamp(now),
    });
    Ok(Credential::CodexAuth {
        auth_json: auth.to_string(),
    })
}

pub(super) fn post(
    url: &str,
    content_type: &str,
    body: String,
    agent: Option<&str>,
) -> HttpRequest {
    let mut headers = vec![
        header("Accept", "application/json"),
        header("Content-Type", content_type),
    ];
    if let Some(agent) = agent {
        headers.push(header("User-Agent", agent));
    }
    https(
        Method::POST,
        url,
        headers,
        Some(body),
        REFRESH_TIMEOUT,
        RESPONSE_BYTES,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::CLAUDE_PROFILE_URL;
    use bytes::Bytes;
    use minicode_testkit::http::FakeHttp;

    fn answer(
        status: u16,
        body: Value,
    ) -> Result<HttpOutcome, minicode_platform::http::HttpReadLimit> {
        Ok(HttpOutcome::Response {
            status,
            body: Bytes::from(body.to_string()),
            headers: Vec::new(),
        })
    }

    fn grant() -> Grant {
        Grant {
            code: "c".into(),
            verifier: "v".into(),
            redirect: CLAUDE_CODE_REDIRECT.into(),
            state: "s".into(),
        }
    }

    #[tokio::test]
    async fn a_restricted_primary_endpoint_never_resubmits_the_code_to_fallback() {
        let http = FakeHttp::default();
        http.script(
            Method::POST,
            CLAUDE_TOKEN_URL,
            answer(404, json!({"error":"billing_error"})),
        );
        let failure = claude_tokens(&http, &grant()).await.err().unwrap();
        assert_eq!(failure.reason, "billing_error");
        assert_eq!(http.requests().len(), 1);
    }

    #[tokio::test]
    async fn signin_claude_exchange_falls_back_and_names_the_account() {
        let http = FakeHttp::default();
        http.script(Method::POST, CLAUDE_TOKEN_URL, answer(404, json!({})));
        http.script(
            Method::POST,
            CLAUDE_TOKEN_FALLBACK_URL,
            answer(
                200,
                json!({ "access_token": "a", "refresh_token": "r", "expires_in": 3600 }),
            ),
        );
        http.script(
            Method::GET,
            CLAUDE_PROFILE_URL,
            answer(
                200,
                json!({ "account": { "uuid": "acc" }, "organization": { "uuid": "org" } }),
            ),
        );
        let login = exchange(&http, Provider::Claude, &grant(), 1_000)
            .await
            .unwrap();
        assert_eq!(login.identity_key().unwrap().as_deref(), Some("acc/org"));
        assert_eq!(login.expires_at().unwrap(), Some(1_000 + 3_300_000));
        let requests = http.requests();
        assert_eq!(requests.len(), 3);
        for exchange in &requests[..2] {
            assert!(
                exchange
                    .headers
                    .contains(&("User-Agent".to_owned(), CLAUDE_EXCHANGE_AGENT.to_owned()))
            );
        }
    }

    fn tokens_then(
        profile: Vec<Result<HttpOutcome, minicode_platform::http::HttpReadLimit>>,
    ) -> FakeHttp {
        let http = FakeHttp::default();
        http.script(
            Method::POST,
            CLAUDE_TOKEN_URL,
            answer(200, json!({ "access_token": "a", "refresh_token": "r" })),
        );
        for answer in profile {
            http.script(Method::GET, CLAUDE_PROFILE_URL, answer);
        }
        http
    }

    #[tokio::test(start_paused = true)]
    async fn a_profile_blip_after_the_exchange_keeps_the_tokens() {
        let named = answer(
            200,
            json!({ "account": { "uuid": "acc" }, "organization": { "uuid": "org" } }),
        );
        let http = tokens_then(vec![
            Ok(HttpOutcome::Declined("connection reset".into())),
            answer(503, json!({})),
            named,
        ]);
        let login = exchange(&http, Provider::Claude, &grant(), 0)
            .await
            .unwrap();
        assert_eq!(login.identity_key().unwrap().as_deref(), Some("acc/org"));
        assert_eq!(http.requests().len(), 4);
    }

    #[tokio::test(start_paused = true)]
    async fn a_profile_refusal_or_lasting_outage_fails_the_sign_in() {
        let refused = tokens_then(vec![answer(401, json!({}))]);
        let failure = exchange(&refused, Provider::Claude, &grant(), 0)
            .await
            .unwrap_err();
        assert_eq!(
            (failure.reason.as_str(), refused.requests().len()),
            ("profile_failed", 2)
        );
        let down = tokens_then(vec![
            answer(503, json!({})),
            answer(503, json!({})),
            answer(503, json!({})),
        ]);
        let failure = exchange(&down, Provider::Claude, &grant(), 0)
            .await
            .unwrap_err();
        assert_eq!(
            (failure.reason.as_str(), down.requests().len()),
            ("profile_failed", 4)
        );
        assert!(
            failure.message.contains("(HTTP 503)"),
            "{}",
            failure.message
        );
    }

    #[tokio::test]
    async fn signin_rejected_code_is_code_rejected() {
        let http = FakeHttp::default();
        http.script(
            Method::POST,
            CLAUDE_TOKEN_URL,
            answer(400, json!({ "error": "invalid_grant" })),
        );
        let failure = exchange(&http, Provider::Claude, &grant(), 0)
            .await
            .unwrap_err();
        assert_eq!(failure.reason, "code_rejected");
    }

    #[tokio::test]
    async fn an_account_hold_is_not_a_rejected_authorization_code() {
        for status in [400, 403] {
            let http = FakeHttp::default();
            http.script(
                Method::POST,
                CLAUDE_TOKEN_URL,
                answer(status, json!({ "error": "account_on_hold" })),
            );
            let failure = exchange(&http, Provider::Claude, &grant(), 0)
                .await
                .unwrap_err();
            assert_eq!(failure.reason, "account_on_hold");
            assert_eq!(http.requests().len(), 1);
        }
        let http = tokens_then(vec![answer(
            403,
            json!({ "error": { "code": "account_on_hold" } }),
        )]);
        let failure = exchange(&http, Provider::Claude, &grant(), 0)
            .await
            .unwrap_err();
        assert_eq!(failure.reason, "account_on_hold");
        assert_eq!(http.requests().len(), 2);
    }

    #[test]
    fn signin_pkce_matches_rfc_7636_appendix_b() {
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        let pkce = Pkce::new();
        assert_eq!((pkce.verifier.len(), pkce.state.len()), (43, 43));
        assert_ne!(pkce.verifier, pkce.state);
        assert_eq!(pkce.challenge, challenge(&pkce.verifier));
    }

    #[test]
    fn antigravity_authorize_url_uses_google_oauth_with_pkce_and_offline_consent() {
        let pkce = Pkce::new();
        let url = authorize_url(
            Provider::Antigravity,
            &pkce,
            "http://localhost:4321/oauth-callback",
        )
        .expect("google authorize url");
        assert!(url.starts_with(GOOGLE_AUTHORIZE_URL), "{url}");
        assert!(url.contains("access_type=offline"), "{url}");
        assert!(url.contains("prompt=consent"), "{url}");
        assert!(url.contains("code_challenge_method=S256"), "{url}");
        assert!(url.contains(&format!("state={}", pkce.state)), "{url}");
    }

    #[tokio::test]
    async fn antigravity_exchange_fetches_userinfo_and_plan_without_requiring_id_token() {
        use crate::records::CredentialExt;

        let http = FakeHttp::default();
        http.script(
            Method::POST,
            GOOGLE_TOKEN_URL,
            answer(
                200,
                json!({
                    "access_token": "ya29.loopback",
                    "refresh_token": "1//loopback",
                    "expires_in": 3600
                }),
            ),
        );
        http.script(
            Method::GET,
            crate::http::GOOGLE_USERINFO_URL,
            answer(
                200,
                json!({
                    "id": "g-loopback",
                    "email": "grace@example.com",
                    "name": "Grace Hopper"
                }),
            ),
        );
        http.script(
            Method::POST,
            "https://cloudcode-pa.googleapis.com/v1internal:loadCodeAssist",
            answer(200, json!({"paidTier": {"id": "g1-pro-tier"}})),
        );
        let credential = exchange(&http, Provider::Antigravity, &grant(), 1_000_000)
            .await
            .expect("google credential");
        assert_eq!(
            credential.identity_key().unwrap().as_deref(),
            Some("google:g-loopback")
        );
        let identity = credential.identity().unwrap().unwrap();
        assert_eq!(identity.email.as_deref(), Some("grace@example.com"));
        assert_eq!(identity.name.as_deref(), Some("Grace Hopper"));
        assert_eq!(identity.plan.as_deref(), Some("Google AI Pro"));
        assert_eq!(
            credential.expires_at().unwrap(),
            Some(1_000_000 + 3_600_000)
        );
    }
}
