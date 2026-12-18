use std::sync::atomic::AtomicBool;

use hyper::http::Method;
use serde_json::{Value, json};

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::accounts::{ResetOutcome, UsageConsumeResetCreditParams};

use super::super::Provider;
use super::super::error::AccountsError;
use super::super::http::{bearer, header, https};
use super::super::records::Credential;
use super::super::usage::{APP_USER_AGENT, google_offered_resets, usage_identity};
use super::claim::{CLAIM_MAX_BYTES, CLAIM_TIMEOUT, ClaimWords, refused};
use super::{Answer, GOOGLE_UNCERTAIN, ResetCredits};

const CLAIM_URL: &str = "https://aicode.googleapis.com/v1alpha:claimBankedQuotaReset";
const RESET_ID_MAX: usize = 256;

fn reset_id_fits_a_body(id: &str) -> bool {
    (1..=RESET_ID_MAX).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_graphic())
}

fn claimed(body: &[u8]) -> Option<ResetOutcome> {
    let answer = serde_json::from_slice::<Value>(body).ok()?;
    ["quotaSummary", "quota_summary"]
        .iter()
        .any(|name| answer.get(*name).is_some_and(Value::is_object))
        .then_some(ResetOutcome::Reset)
}

const WORDS: ClaimWords = ClaimWords {
    company: "Google",
    this_login: "this login",
    uncertain: GOOGLE_UNCERTAIN,
};

impl ResetCredits {
    pub(super) async fn redeem_google(
        &self,
        params: &UsageConsumeResetCreditParams,
        key: &str,
        signature: &str,
        committed: &AtomicBool,
    ) -> Answer {
        let reset = params
            .credit_id
            .as_deref()
            .filter(|id| reset_id_fits_a_body(id))
            .ok_or_else(|| {
                BackendError::new(
                    ErrorCode::BadRequest,
                    "A Google reset needs the creditId its usage offered",
                )
            })?;
        let access = self.google_login(params).await?;
        let env = &self.inner.cli.pool().env;
        let offered = google_offered_resets(env, &access).await.ok_or_else(|| {
            refused(
                ErrorCode::Unavailable,
                "reset_unchecked",
                "Couldn't read this Google account's resets again, so nothing was used. Try \
                 again in a moment.",
            )
        })?;
        if !offered
            .iter()
            .any(|offer| offer.id == reset && offer.unavailable.is_none())
        {
            return Err(refused(
                ErrorCode::Conflict,
                "reset_unavailable",
                "Google no longer offers this reset to the active account, so nothing was used. \
                 Refresh usage to see its resets.",
            ));
        }
        let request = https(
            Method::POST,
            CLAIM_URL,
            vec![
                bearer(&access),
                header("Accept", "application/json"),
                header("Content-Type", "application/json"),
                header("User-Agent", APP_USER_AGENT),
            ],
            Some(json!({"resetId": reset, "requestId": key}).to_string()),
            CLAIM_TIMEOUT,
            CLAIM_MAX_BYTES,
        );
        self.send_claim((key, signature), committed, &WORDS, request, |body| {
            Ok(claimed(body))
        })
        .await
    }

    async fn google_login(
        &self,
        params: &UsageConsumeResetCreditParams,
    ) -> Result<String, BackendError> {
        let pool = self.inner.cli.pool();
        let login = pool
            .slot(Provider::Antigravity, &params.account_id)
            .await?
            .read()
            .await?;
        let identity = match &login {
            Some(login) => usage_identity(login)?,
            None => None,
        };
        if identity != params.expected_identity_key {
            return Err(refused(
                ErrorCode::Conflict,
                "google_login_changed",
                "The Google account active for Antigravity changed since its usage was read. \
                 Refresh usage before using a reset.",
            ));
        }
        let Some(login @ Credential::AntigravityOauth { .. }) = &login else {
            return Err(refused(
                ErrorCode::Unsupported,
                "not_google_login",
                "Only a Google subscription login has banked resets; a Gemini API key has none.",
            ));
        };
        let expiry = login.expires_at().map_err(AccountsError::from)?;
        if expiry.is_some_and(|at| at <= pool.env.clock.now_ms()) {
            return Err(refused(
                ErrorCode::Unavailable,
                "sign_in_expired",
                "This Google login's access token has expired, so nothing was used. Use the reset \
                 after an Antigravity session renews it.",
            ));
        }
        login
            .secrets()
            .map_err(AccountsError::from)?
            .access
            .ok_or_else(|| {
                refused(
                    ErrorCode::Unsupported,
                    "not_google_login",
                    "This Google login has no access token.",
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_answer_with_the_new_quota_counts_as_a_used_reset() {
        assert_eq!(
            claimed(br#"{"quotaSummary": {"groups": []}}"#),
            Some(ResetOutcome::Reset)
        );
        assert_eq!(claimed(br"{}"), None);
        assert_eq!(claimed(b"not json"), None);
        assert_eq!(claimed(br#"{"quotaSummary": null}"#), None);
    }

    #[test]
    fn a_reset_id_must_fit_a_json_body_without_odd_characters() {
        assert!(reset_id_fits_a_body("rst_1-2.A"));
        assert!(!reset_id_fits_a_body(""));
        assert!(!reset_id_fits_a_body("two words"));
        assert!(!reset_id_fits_a_body(&"a".repeat(RESET_ID_MAX + 1)));
    }
}
