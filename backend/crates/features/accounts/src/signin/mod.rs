mod device;
mod exchange;
mod harness;
mod loopback;
mod paste;
mod runs;

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::testing;
use minicode_protocol::ClientKind;
use minicode_protocol::accounts::{
    AccountsSignInCancel, AccountsSignInCode, AccountsSignInStart, AccountsSignInTopic, SignInFlow,
    SignInProgress, SignInState,
};
use minicode_runtime::{ClientInfo, Registrar, TopicItem};

use self::device::DeviceCode;
use self::exchange::{
    CLAUDE_CODE_REDIRECT, CLAUDE_SUCCESS_URL, CODEX_DEVICE_REDIRECT, Grant, Pkce,
};
use self::loopback::{Callback, Landing, Listener};
pub(crate) use self::runs::Failure;
use self::runs::{Custody, Ended, Run, Runs, SIGNIN_TIMEOUT, Submission, not_waiting, waiting};
use super::operations::AccountOperations;
use super::{AccountsModule, Provider};

pub(crate) const ACCOUNT_SIGNIN_V1: &str = "account-signin-v1";

pub const CODEX_CALLBACK_PORT: u16 = 1455;

const DEVICE_CODE_MS: u64 = 900_000;

const AFTER_EXCHANGE: &str = "accounts.signin.after_exchange";

const BROWSER_EXPIRED: &str = "Complete authorization in the browser, then try again.";

impl Failure {
    fn provider(provider: Provider, error: &str, description: Option<&str>) -> Failure {
        if provider == Provider::Claude
            && let Some(restriction) = super::provider_error::Restriction::from_code(error)
                .or_else(|| description.and_then(super::provider_error::Restriction::from_code))
        {
            return Self::new(restriction.code(), restriction.message());
        }
        Self::new(
            "provider_refused",
            match description {
                Some(description) => {
                    format!("The provider ended the sign-in: {error} ({description})")
                }
                None => format!("The provider ended the sign-in: {error}"),
            },
        )
    }
}

enum Waiter {
    Loopback(Listener, mpsc::Receiver<Callback>),
    Code(mpsc::Receiver<Callback>),
    Device(DeviceCode),
}

#[derive(Clone)]
pub struct SignInService {
    inner: Arc<Inner>,
}

struct Inner {
    ops: AccountOperations,
    codex_port: u16,
    runs: Runs,
}

impl SignInService {
    pub fn new(ops: AccountOperations, codex_port: u16) -> SignInService {
        SignInService {
            inner: Arc::new(Inner {
                ops,
                codex_port,
                runs: Runs::default(),
            }),
        }
    }

    async fn admit(
        &self,
        provider: Provider,
        account_id: Option<&str>,
    ) -> Result<(), BackendError> {
        {
            let guard = self.inner.ops.lock().lock().await;
            self.inner.ops.manager().require(&guard)?;
        }
        if let Some(id) = account_id {
            self.inner.ops.pool().record(provider, id).await?;
        }
        Ok(())
    }

    fn expires_after(&self, deadline: Duration) -> i64 {
        self.inner
            .ops
            .pool()
            .now()
            .saturating_add(i64::try_from(deadline.as_millis()).unwrap_or(i64::MAX))
    }

    pub(crate) async fn start(
        &self,
        provider: Provider,
        flow: SignInFlow,
        account_id: Option<String>,
        client: &ClientInfo,
    ) -> Result<SignInProgress, BackendError> {
        let supported = matches!(
            (provider, flow),
            (Provider::Claude, SignInFlow::Loopback | SignInFlow::Code)
                | (Provider::Codex, SignInFlow::Loopback | SignInFlow::Device)
                | (Provider::Antigravity, SignInFlow::Loopback)
        );
        if !supported {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                format!("{} has no {flow:?} sign-in", provider.title()),
            )
            .with_reason("flow_unsupported"));
        }
        if flow == SignInFlow::Loopback
            && (client.device.is_some() || client.kind == ClientKind::Bridge)
        {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "A loopback sign-in opens a browser on the daemon's machine; use the code or \
                 device flow from another device",
            )
            .with_reason("loopback_not_local"));
        }
        self.admit(provider, account_id.as_deref()).await?;
        let signin_id = uuid::Uuid::new_v4().to_string();
        let runs = &self.inner.runs;
        let cancel = runs.claim(
            provider,
            waiting(&signin_id, provider, flow, account_id.clone()),
            Custody::Browser {
                committing: false,
                code: None,
            },
        )?;
        let prepared = self.prepare(provider, flow, &signin_id).await;
        let Ready {
            waiter,
            pkce,
            redirect,
            mut first,
            codes,
        } = match prepared {
            Ok(ready) => ready,
            Err(Prepared::Refused(error)) => {
                runs.release(provider);
                return Err(error);
            }
            Err(Prepared::Failed(failure)) => {
                let mut failed = waiting(&signin_id, provider, flow, account_id);
                failed.state = SignInState::Failed;
                failed.error = Some(failure.message);
                failed.reason = Some(failure.reason);
                runs.release(provider);
                runs.publish(provider, &failed);
                return Ok(failed);
            }
        };
        let deadline = match flow {
            SignInFlow::Device => Duration::from_millis(DEVICE_CODE_MS),
            _ => SIGNIN_TIMEOUT,
        };
        first.account_id = account_id.clone();
        first.expires_at = Some(self.expires_after(deadline));
        runs.update(provider, |run| {
            run.progress = first.clone();
            run.custody = Custody::Browser {
                committing: false,
                code: codes.map(|sender| Submission {
                    sender,
                    state: pkce.state.clone(),
                    redirect: redirect.clone(),
                }),
            };
        });
        runs.publish(provider, &first);
        let service = self.clone();
        runs.spawn(async move {
            service
                .run(
                    provider, waiter, pkce, redirect, deadline, cancel, account_id,
                )
                .await;
        });
        Ok(first)
    }

    async fn prepare(
        &self,
        provider: Provider,
        flow: SignInFlow,
        signin_id: &str,
    ) -> Result<Ready, Prepared> {
        let pkce = Pkce::new();
        let mut first = waiting(signin_id, provider, flow, None);
        let mut codes = None;
        let (waiter, redirect) = match flow {
            SignInFlow::Loopback => {
                let (port, path, landing) = match provider {
                    Provider::Claude => (0, "/callback", Landing::Redirect(CLAUDE_SUCCESS_URL)),
                    Provider::Codex => (self.inner.codex_port, "/auth/callback", Landing::Page),
                    Provider::Antigravity => (0, "/oauth-callback", Landing::Page),
                    Provider::Opencode => {
                        return Err(Prepared::Refused(BackendError::new(
                            ErrorCode::BadRequest,
                            "OpenCode keys are pasted, not signed in to",
                        )));
                    }
                };
                let listener = Listener::bind(port, path, pkce.state.clone(), landing)
                    .await
                    .map_err(|error| Prepared::Refused(port_error(port, error)))?;
                let port = listener
                    .port()
                    .map_err(|error| Prepared::Refused(port_error(port, error)))?;
                let (sender, receiver) = mpsc::channel(1);
                codes = Some(sender);
                (
                    Waiter::Loopback(listener, receiver),
                    format!("http://localhost:{port}{path}"),
                )
            }
            SignInFlow::Code => {
                let (sender, receiver) = mpsc::channel(1);
                codes = Some(sender);
                (Waiter::Code(receiver), CLAUDE_CODE_REDIRECT.to_owned())
            }
            SignInFlow::Device => {
                let code = device::request_code(&*self.inner.ops.pool().env.http)
                    .await
                    .map_err(Prepared::Failed)?;
                first.url = Some(device::VERIFY_URL.to_owned());
                first.user_code = Some(code.user_code.clone());
                (Waiter::Device(code), CODEX_DEVICE_REDIRECT.to_owned())
            }
            SignInFlow::Unknown => {
                return Err(Prepared::Refused(BackendError::new(
                    ErrorCode::BadRequest,
                    "unknown sign-in flow",
                )));
            }
        };
        if flow != SignInFlow::Device {
            first.url = exchange::authorize_url(provider, &pkce, &redirect);
        }
        Ok(Ready {
            waiter,
            pkce,
            redirect,
            first,
            codes,
        })
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "one sign-in's whole state, moved into its task"
    )]
    async fn run(
        self,
        provider: Provider,
        waiter: Waiter,
        pkce: Pkce,
        redirect: String,
        deadline: Duration,
        cancel: CancellationToken,
        account_id: Option<String>,
    ) {
        let runs = &self.inner.runs;
        let http = Arc::clone(&self.inner.ops.pool().env.http);
        let waited = granted(&*http, provider, waiter, &pkce, redirect, deadline, &cancel).await;
        let grant = match waited {
            Ok(grant) => grant,
            Err(ended) => return runs.finish(provider, ended),
        };
        let label = format!("{}.signin", provider.as_str());
        let _work = match self
            .inner
            .ops
            .work_fence()
            .admit(super::WORK_ACCOUNT_OPERATION, &label)
            .await
        {
            Ok(work) => work,
            Err(error) => {
                let failure = Failure::from_error(error, "update_reserved");
                return runs.finish(provider, Ended::Failed(failure));
            }
        };
        let committing = runs.update(provider, |run| {
            let Custody::Browser { committing, .. } = &mut run.custody else {
                return false;
            };
            *committing = !cancel.is_cancelled();
            *committing
        });
        match committing {
            None => return,
            Some(false) => return runs.finish(provider, Ended::Cancelled),
            Some(true) => {}
        }
        runs.step(provider, SignInState::Exchanging);
        let now = self.inner.ops.pool().now();
        let credential = match tokio::time::timeout(
            exchange::EXCHANGE_TIMEOUT,
            exchange::exchange(&*http, provider, &grant, now),
        ).await {
            Ok(Ok(credential)) => credential,
            Ok(Err(failure)) => return runs.finish(provider, Ended::Failed(failure)),
            Err(_) => return runs.finish(
                provider,
                Ended::Failed(Failure::new(
                    "exchange_timeout",
                    format!("The provider did not finish sign-in within {} seconds. The code may have been used; start a new sign-in.", exchange::EXCHANGE_TIMEOUT.as_secs()),
                )),
            ),
        };
        let _ = tokio::task::spawn_blocking(|| testing::pause(AFTER_EXCHANGE)).await;
        runs.step(provider, SignInState::Adopting);
        let ended = match self
            .inner
            .ops
            .adopt_signin(provider, credential, account_id)
            .await
        {
            Ok(adopted) => Ended::Succeeded {
                account_id: adopted.account_id,
                reason: adopted.reason,
                error: adopted.error,
            },
            Err(error) => Ended::Failed(Failure::from_error(error.into(), "adopt_failed")),
        };
        runs.finish(provider, ended);
    }

    pub(crate) fn code(&self, signin_id: &str, code: &str) -> Result<SignInProgress, BackendError> {
        let (provider, current, changed) = self.inner.runs.find(signin_id, |provider, run| {
            let Run {
                progress, custody, ..
            } = run;
            let changed = match custody {
                Custody::Browser {
                    code: submission, ..
                } => {
                    browser_code(progress, submission.as_ref(), code)?;
                    false
                }
                Custody::Agy {
                    code: sender,
                    check,
                } => {
                    harness::agy_code(progress, sender, check.as_ref(), code)?;
                    true
                }
            };
            Ok((provider, progress.clone(), changed))
        })?;
        if changed {
            self.inner.runs.publish(provider, &current);
        }
        Ok(current)
    }

    pub(crate) fn cancel(&self, signin_id: &str) -> Result<SignInProgress, BackendError> {
        self.inner.runs.find(signin_id, |_, run| {
            let refusal = match &run.custody {
                Custody::Browser {
                    committing: true, ..
                } => Some("The sign-in is already saving the login; it can't be cancelled now"),
                Custody::Agy { .. } if run.progress.state != SignInState::Waiting => {
                    Some("agy already has the code; the sign-in will finish or fail on its own")
                }
                _ => None,
            };
            if let Some(refusal) = refusal {
                return Err(BackendError::new(ErrorCode::Conflict, refusal)
                    .with_reason("signin_committing"));
            }
            run.cancel.cancel();
            let mut cancelled = run.progress.clone();
            cancelled.state = SignInState::Cancelled;
            Ok(cancelled)
        })
    }

    fn subscribe(&self, provider: Provider) -> watch::Receiver<TopicItem> {
        self.inner.runs.subscribe(provider)
    }

    pub(crate) async fn stop(&self) {
        self.inner.runs.stop().await;
    }
}

fn browser_code(
    progress: &SignInProgress,
    submission: Option<&Submission>,
    code: &str,
) -> Result<(), BackendError> {
    let Some(submission) = submission else {
        return Err(
            BackendError::new(ErrorCode::BadRequest, "This sign-in takes no pasted code")
                .with_reason("not_a_code_flow"),
        );
    };
    let pasted = paste::parse(
        code,
        &submission.state,
        &submission.redirect,
        progress.flow == SignInFlow::Loopback,
    )?;
    if progress.state != SignInState::Waiting || submission.sender.try_send(pasted).is_err() {
        return Err(not_waiting());
    }
    Ok(())
}

struct Ready {
    waiter: Waiter,
    pkce: Pkce,
    redirect: String,
    first: SignInProgress,
    codes: Option<mpsc::Sender<Callback>>,
}

enum Prepared {
    Refused(BackendError),
    Failed(Failure),
}

async fn granted(
    http: &dyn minicode_platform::http::HttpClient,
    provider: Provider,
    waiter: Waiter,
    pkce: &Pkce,
    redirect: String,
    deadline: Duration,
    cancel: &CancellationToken,
) -> Result<Grant, Ended> {
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(Ended::Cancelled),
        () = tokio::time::sleep(deadline) => Err(Ended::Expired { after: deadline, then: BROWSER_EXPIRED }),
        granted = wait(http, provider, waiter, pkce, redirect) => granted.map_err(Ended::Failed),
    }
}

async fn wait(
    http: &dyn minicode_platform::http::HttpClient,
    provider: Provider,
    waiter: Waiter,
    pkce: &Pkce,
    redirect: String,
) -> Result<Grant, Failure> {
    let callback = match waiter {
        Waiter::Loopback(listener, mut codes) => {
            tokio::select! {
                callback = listener.wait() => callback,
                code = codes.recv() => match code {
                    Some(code) => code,
                    None => std::future::pending().await,
                },
            }
        }
        Waiter::Code(mut codes) => match codes.recv().await {
            Some(code) => code,
            None => std::future::pending().await,
        },
        Waiter::Device(code) => {
            let granted = device::wait(http, &code).await?;
            return Ok(Grant {
                code: granted.authorization_code,
                verifier: granted.code_verifier,
                redirect,
                state: String::new(),
            });
        }
    };
    match callback {
        Callback::Code(code) => Ok(Grant {
            code,
            verifier: pkce.verifier.clone(),
            redirect,
            state: pkce.state.clone(),
        }),
        Callback::Error { code, description } => {
            Err(Failure::provider(provider, &code, description.as_deref()))
        }
    }
}

fn port_error(port: u16, error: std::io::Error) -> BackendError {
    if error.kind() == std::io::ErrorKind::AddrInUse {
        BackendError::new(
            ErrorCode::Unavailable,
            format!(
                "Port {port} is in use, so the sign-in can't wait for the browser; sign in with a \
                 device code instead"
            ),
        )
        .with_reason("port_in_use")
    } else {
        BackendError::new(
            ErrorCode::Unavailable,
            format!("cannot listen for the sign-in on port {port}: {error}"),
        )
    }
}

pub(crate) fn signin_api(api: &mut Registrar<AccountsModule>) {
    api.capability(ACCOUNT_SIGNIN_V1);
    api.method::<AccountsSignInStart, _, _>(|m, ctx, params| async move {
        let provider = super::wire_provider(params.provider)?;
        if provider == Provider::Antigravity && params.flow != SignInFlow::Loopback {
            return m
                .signin
                .start_agy(&m.usage, &m.events, params.flow, params.account_id)
                .await;
        }
        m.signin
            .start(provider, params.flow, params.account_id, &ctx.client)
            .await
    });
    api.method::<AccountsSignInCode, _, _>(|m, _ctx, params| async move {
        m.signin.code(&params.signin_id, &params.code)
    });
    api.method::<AccountsSignInCancel, _, _>(|m, _ctx, params| async move {
        m.signin.cancel(&params.signin_id)
    });
    api.watch_topic::<AccountsSignInTopic, _, _>(|m, _ctx, params| async move {
        let provider = Provider::from_wire(params.provider)
            .ok_or_else(|| BackendError::new(ErrorCode::NotFound, "unknown account provider"))?;
        Ok(m.signin.subscribe(provider))
    });
}

#[cfg(test)]
mod tests;
