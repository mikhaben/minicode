use std::sync::atomic::AtomicBool;

use hyper::http::Method;
use serde::Deserialize;
use serde_json::{Value, json};

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::accounts::{ResetOutcome, UsageConsumeResetCreditParams};

use super::super::Provider;
use super::super::cli::token_for_place;
use super::super::error::AccountsError;
use super::super::http::{OAUTH_BETA, bearer, header, https};
use super::super::records::Credential;
use super::super::slots::slot;
use super::super::usage::{CLAUDE_USER_AGENT, usage_identity};
use super::claim::{CLAIM_MAX_BYTES, CLAIM_TIMEOUT, ClaimWords, refused};
use super::{Answer, CLAUDE_UNCERTAIN, ResetCredits};

const ORGANIZATIONS_URL: &str = "https://api.anthropic.com/api/organizations";
const RESET_PROGRAM: &str = "cedar_ember";
const GRANT_ID_MAX: usize = 40;
const ORGANIZATION_ID_MAX: usize = 64;

#[derive(Deserialize)]
struct Claim {
    result: String,
    #[serde(default)]
    reason: Option<String>,
}

struct ClaudeLogin {
    access: String,
    organization: String,
}

fn grant_id_claude_code_accepts(id: &str) -> bool {
    (1..=GRANT_ID_MAX).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

fn organization_id_fits_a_path(id: &str) -> bool {
    (1..=ORGANIZATION_ID_MAX).contains(&id.len())
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn claim_outcome(claim: &Claim) -> Option<ResetOutcome> {
    Some(match (claim.result.as_str(), claim.reason.as_deref()) {
        ("reset", _) => ResetOutcome::Reset,
        ("already_used", _) => ResetOutcome::AlreadyRedeemed,
        ("not_limited", _) => ResetOutcome::NothingToReset,
        ("cooldown", _) => ResetOutcome::Cooldown,
        ("ineligible", Some("paused")) => ResetOutcome::Paused,
        ("ineligible", Some("expired")) => ResetOutcome::Expired,
        ("ineligible", _) => ResetOutcome::Ineligible,
        _ => return None,
    })
}

const WORDS: ClaimWords = ClaimWords {
    company: "Anthropic",
    this_login: "this Claude login",
    uncertain: CLAUDE_UNCERTAIN,
};

impl ResetCredits {
    pub(super) async fn redeem_claude(
        &self,
        params: &UsageConsumeResetCreditParams,
        key: &str,
        signature: &str,
        committed: &AtomicBool,
    ) -> Answer {
        let grant = params
            .credit_id
            .as_deref()
            .filter(|id| grant_id_claude_code_accepts(id))
            .ok_or_else(|| {
                BackendError::new(
                    ErrorCode::BadRequest,
                    "A Claude reset needs the creditId its usage offered",
                )
            })?;
        let login = self.claude_login(params).await?;
        let request = https(
            Method::POST,
            format!(
                "{ORGANIZATIONS_URL}/{}/reset_rate_limits",
                login.organization
            ),
            vec![
                bearer(&login.access),
                header("anthropic-beta", OAUTH_BETA),
                header("Content-Type", "application/json"),
                header("User-Agent", CLAUDE_USER_AGENT),
            ],
            Some(
                json!({"program": RESET_PROGRAM, "grant_id": grant, "request_id": key}).to_string(),
            ),
            CLAIM_TIMEOUT,
            CLAIM_MAX_BYTES,
        );
        self.send_claim((key, signature), committed, &WORDS, request, |body| {
            match serde_json::from_slice::<Claim>(body) {
                Ok(claim) if claim.result == "unavailable" => Err(WORDS.unconfirmed()),
                Ok(claim) => Ok(claim_outcome(&claim)),
                Err(_) => Ok(None),
            }
        })
        .await
    }

    async fn claude_login(
        &self,
        params: &UsageConsumeResetCreditParams,
    ) -> Result<ClaudeLogin, BackendError> {
        let pool = self.inner.cli.pool();
        let place = params.account_id.as_str();
        if token_for_place(pool, place).await?.is_some() {
            return Err(refused(
                ErrorCode::Unsupported,
                "claude_token_place",
                "This Claude folder runs an assigned token, which has no limit resets.",
            ));
        }
        let records = pool.records(Provider::Claude).await?;
        let login = slot(&pool.env, Provider::Claude, place, &records)?
            .read()
            .await?;
        let identity = match &login {
            Some(login) => usage_identity(login)?,
            None => None,
        };
        if identity != params.expected_identity_key {
            return Err(refused(
                ErrorCode::Conflict,
                "claude_login_changed",
                "The Claude login in this folder changed since its usage was read. Refresh usage \
                 before using a reset.",
            ));
        }
        let Some(login @ Credential::ClaudeOauth { oauth_account, .. }) = &login else {
            return Err(refused(
                ErrorCode::Unsupported,
                "not_claude_oauth",
                "Only a Claude subscription login has limit resets.",
            ));
        };
        let expiry = login.expires_at().map_err(AccountsError::from)?;
        if expiry.is_some_and(|at| at <= pool.env.clock.now_ms()) {
            return Err(refused(
                ErrorCode::Unavailable,
                "sign_in_expired",
                "This Claude login's access token has expired, so nothing was used. Use the \
                 reset after Claude renews it.",
            ));
        }
        let access = login
            .secrets()
            .map_err(AccountsError::from)?
            .access
            .ok_or_else(|| {
                refused(
                    ErrorCode::Unsupported,
                    "not_claude_oauth",
                    "This Claude login has no access token.",
                )
            })?;
        let organization = serde_json::from_str::<Value>(oauth_account)
            .ok()
            .and_then(|account| {
                account
                    .get("organizationUuid")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .filter(|id| organization_id_fits_a_path(id))
            .ok_or_else(|| {
                refused(
                    ErrorCode::Unsupported,
                    "no_organization",
                    "This Claude login names no organization to reset limits for.",
                )
            })?;
        Ok(ClaudeLogin {
            access,
            organization,
        })
    }
}
