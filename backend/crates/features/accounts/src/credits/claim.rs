use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::testing;
use minicode_platform::http::{HttpOutcome, HttpRequest};

use super::{AFTER_INTENT, Answer, ResetCredits, store_error};

pub(super) const CLAIM_TIMEOUT: Duration = Duration::from_secs(25);

pub(super) const CLAIM_MAX_BYTES: usize = 64 * 1024;

pub(super) struct ClaimWords {
    pub(super) company: &'static str,
    pub(super) this_login: &'static str,
    pub(super) uncertain: &'static str,
}

impl ClaimWords {
    pub(super) fn unconfirmed(&self) -> BackendError {
        BackendError::new(ErrorCode::Unavailable, self.uncertain)
    }
}

pub(super) fn refused(code: ErrorCode, reason: &'static str, message: &str) -> BackendError {
    BackendError::new(code, message).with_reason(reason)
}

impl ResetCredits {
    pub(super) async fn send_claim(
        &self,
        (key, signature): (&str, &str),
        committed: &AtomicBool,
        words: &ClaimWords,
        request: HttpRequest,
        confirmed: impl FnOnce(&[u8]) -> Answer,
    ) -> Answer {
        self.intend(key, signature).await.map_err(store_error)?;
        committed.store(true, Ordering::SeqCst);
        let _ = tokio::task::spawn_blocking(|| testing::pause(AFTER_INTENT)).await;
        let company = words.company;
        let refusal = match self.inner.cli.pool().env.http.send(request).await {
            Ok(HttpOutcome::Response { status, body, .. }) => match status {
                200..=299 => return confirmed(&body),
                401 | 403 => refused(
                    ErrorCode::Forbidden,
                    "sign_in_rejected",
                    &format!(
                        "{company} refused {}, so nothing was used. Sign in again, then use the \
                         reset.",
                        words.this_login
                    ),
                ),
                429 => refused(
                    ErrorCode::Unavailable,
                    "rate_limited",
                    &format!(
                        "{company} is limiting requests right now, so nothing was used. Try again \
                         in a moment."
                    ),
                ),
                400..=499 if !matches!(status, 408 | 409) => refused(
                    ErrorCode::Unavailable,
                    "claim_refused",
                    &format!(
                        "{company} refused the reset request ({status}), so nothing was used."
                    ),
                ),
                _ => return Err(words.unconfirmed()),
            },
            Ok(HttpOutcome::Declined(_)) => refused(
                ErrorCode::Unavailable,
                "unreachable",
                &format!("Couldn't reach {company}, so nothing was used. Try again in a moment."),
            ),
            Ok(HttpOutcome::Ambiguous(_)) | Err(_) => return Err(words.unconfirmed()),
        };
        self.nothing_used(key, committed, refusal).await
    }

    pub(super) async fn nothing_used(
        &self,
        key: &str,
        committed: &AtomicBool,
        error: BackendError,
    ) -> Answer {
        if self.forget(key).await.is_ok() {
            committed.store(false, Ordering::SeqCst);
        }
        Err(error)
    }
}
