use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use minicode_harness::api::{CodeCheck, CodeRefusal, CodeSignIn};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::accounts::{SignInFlow, SignInProgress, SignInState};

use super::SignInService;
use super::runs::{Custody, Ended, Failure, SIGNIN_TIMEOUT, not_waiting, waiting};
use crate::records::Credential;
use crate::usage::{PrivateHome, UsageService};
use crate::{AccountEvents, AccountsChanged, Provider};

const AGY_EXPIRED: &str = "Start sign-in again.";

const AGY: Provider = Provider::Antigravity;

impl SignInService {
    pub(crate) async fn start_agy(
        &self,
        usage: &UsageService,
        events: &AccountEvents,
        flow: SignInFlow,
        account_id: Option<String>,
    ) -> Result<SignInProgress, BackendError> {
        if flow != SignInFlow::Code {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "Antigravity signs in with a code from its sign-in page",
            )
            .with_reason("flow_unsupported"));
        }
        self.admit(AGY, account_id.as_deref()).await?;
        let signin_id = uuid::Uuid::new_v4().to_string();
        let mut first = waiting(&signin_id, AGY, flow, account_id.clone());
        first.expires_at = Some(self.expires_after(SIGNIN_TIMEOUT));
        let runs = &self.inner.runs;
        let cancel = runs.claim(
            AGY,
            first.clone(),
            Custody::Agy {
                code: None,
                check: None,
            },
        )?;
        runs.publish(AGY, &first);
        let (service, usage, events) = (self.clone(), usage.clone(), events.clone());
        runs.spawn(async move {
            let driven = service.drive_agy(&usage, &events, &signin_id, account_id, cancel.clone());
            let mut drive = std::pin::pin!(driven);
            let ended = tokio::select! {
                ended = &mut drive => ended,
                () = tokio::time::sleep(SIGNIN_TIMEOUT) => {
                    cancel.cancel();
                    let _ = drive.await;
                    Ended::Expired { after: SIGNIN_TIMEOUT, then: AGY_EXPIRED }
                }
            };
            service.inner.runs.finish(AGY, ended);
        });
        Ok(first)
    }

    async fn drive_agy(
        &self,
        usage: &UsageService,
        events: &AccountEvents,
        signin_id: &str,
        account_id: Option<String>,
        cancel: CancellationToken,
    ) -> Ended {
        let runs = &self.inner.runs;
        let home = match PrivateHome::create(&self.inner.ops.pool().env) {
            Ok(home) => home,
            Err(error) => return ended_by(BackendError::from(error)),
        };
        let (harness, started, login) =
            match usage.native_code_sign_in(home.path(), cancel.clone()).await {
                Ok(started) => started,
                Err(error) => return ended_by(error),
            };
        let CodeSignIn {
            url,
            check,
            code,
            finished,
        } = started;
        let waiting = runs
            .update(AGY, |run| {
                if run.progress.signin_id != signin_id || run.cancel.is_cancelled() {
                    return None;
                }
                run.progress.url = Some(url);
                run.custody = Custody::Agy {
                    code: Some(code),
                    check: Some(check),
                };
                Some(run.progress.clone())
            })
            .flatten();
        let Some(waiting) = waiting else {
            cancel.cancel();
            let _ = finished.await;
            return Ended::Cancelled;
        };
        runs.publish(AGY, &waiting);
        if let Err(error) = finished.await {
            return ended_by(crate::cli::harness_error(error));
        }
        runs.step(AGY, SignInState::Adopting);
        let token_json = match tokio::fs::read_to_string(&login).await {
            Ok(token_json) => token_json,
            Err(error) => {
                return Ended::Failed(Failure::new(
                    "signin_failed",
                    format!(
                        "agy finished its sign-in but left no login at {}: {error}",
                        login.display()
                    ),
                ));
            }
        };
        if let Err(error) = home.close() {
            return ended_by(error.into());
        }
        let credential = crate::oauth::google::ensure_google_identity(
            &self.inner.ops.pool().env,
            Credential::AntigravityOauth { token_json },
            true,
        )
        .await;
        let landed = self
            .inner
            .ops
            .adopt_signin(AGY, credential, account_id)
            .await;
        if !landed
            .as_ref()
            .is_ok_and(|adopted| adopted.reason.is_none() && adopted.error.is_none())
        {
            events.publish(AccountsChanged { provider: harness });
        }
        match landed {
            Ok(adopted) => Ended::Succeeded {
                account_id: adopted.account_id,
                reason: adopted.reason,
                error: adopted.error,
            },
            Err(error) => Ended::Failed(Failure::from_error(error.into(), "adopt_failed")),
        }
    }
}

pub(super) fn agy_code(
    progress: &mut SignInProgress,
    sender: &mut Option<oneshot::Sender<String>>,
    check: Option<&CodeCheck>,
    pasted: &str,
) -> Result<(), BackendError> {
    let Some(check) = check else {
        return Err(BackendError::new(
            ErrorCode::Conflict,
            "This sign-in has no sign-in page yet; wait for its link, then paste the code",
        )
        .with_reason("signin_not_waiting"));
    };
    let line = match check(pasted) {
        Ok(line) => line,
        Err(CodeRefusal::Malformed) => {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "Paste the code the Antigravity page shows, or that page's whole address",
            )
            .with_reason("code_malformed"));
        }
        Err(CodeRefusal::StateMismatch) => {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "That page belongs to another sign-in; paste the code from this sign-in's page",
            )
            .with_reason("state_mismatch"));
        }
    };
    let sender = match sender.take() {
        Some(sender) if progress.state == SignInState::Waiting => sender,
        _ => return Err(not_waiting()),
    };
    if sender.send(line).is_err() {
        return Err(not_waiting());
    }
    progress.state = SignInState::Exchanging;
    Ok(())
}

fn ended_by(error: BackendError) -> Ended {
    if error.code == ErrorCode::Cancelled {
        return Ended::Cancelled;
    }
    Ended::Failed(Failure::from_error(error, "signin_failed"))
}
