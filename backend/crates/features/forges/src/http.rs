use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::forge::{ForgeError, HttpErrorRules, stopped};
use super::helpers::{redact, redact_value};
use super::rate_limit::{parse_retry_after, reset_within};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{Clock, LimitExceeded, LogCause};
pub(crate) use minicode_platform::http::header;
use minicode_platform::http::{HttpClient, HttpOutcome, HttpRequest, SchemePolicy};

const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const USER_AGENT: &str = "Minicode";

#[derive(Debug, Clone)]
pub(crate) struct Answer {
    pub headers: Vec<(String, String)>,
    pub value: Value,
}

impl Answer {
    pub(crate) fn has_header(&self, name: &str) -> bool {
        self.headers
            .iter()
            .any(|(key, value)| key.eq_ignore_ascii_case(name) && !value.trim().is_empty())
    }
}

pub(crate) struct Call<'a> {
    pub rules: &'a dyn HttpErrorRules,
    pub url: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub body: Option<&'a Value>,
    pub mutation: bool,
    pub scheme: SchemePolicy,
}

#[derive(Clone)]
pub struct ProviderHttp {
    http: Arc<dyn HttpClient>,
    clock: Clock,
    stop: CancellationToken,
}

impl ProviderHttp {
    pub fn new(http: Arc<dyn HttpClient>, clock: Clock, stop: CancellationToken) -> ProviderHttp {
        ProviderHttp { http, clock, stop }
    }

    async fn send(
        &self,
        request: HttpRequest,
    ) -> Option<Result<HttpOutcome, minicode_platform::http::HttpReadLimit>> {
        if self.stop.is_cancelled() {
            return None;
        }
        tokio::select! {
            biased;
            () = self.stop.cancelled() => None,
            outcome = self.http.send(request) => Some(outcome),
        }
    }

    pub(crate) async fn request(&self, call: Call<'_>) -> Result<Answer, ForgeError> {
        let started = tokio::time::Instant::now();
        let (status, result) = self.request_inner(&call).await;
        let duration_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let op = if call.body.is_some() { "post" } else { "get" };
        let forge = call.rules.label();
        match &result {
            Ok(_) if !call.mutation => tracing::debug!(
                event = "forge.call.completed",
                outcome = "ok",
                forge,
                op,
                mutation = false,
                status,
                duration_ms
            ),
            Ok(_) => tracing::info!(
                event = "forge.call.completed",
                outcome = "ok",
                forge,
                op,
                mutation = true,
                status,
                duration_ms
            ),
            Err(error) => {
                tracing::info!(event = "forge.call.completed", outcome = "error", error_kind = %error.cause(), forge, op, mutation = call.mutation, status, duration_ms)
            }
        }
        result
    }

    async fn request_inner(&self, call: &Call<'_>) -> (Option<u16>, Result<Answer, ForgeError>) {
        let secrets = credential_secrets(call.headers);
        let body = match call.body {
            None => None,
            Some(Value::String(raw)) => Some(Bytes::from(raw.clone())),
            Some(value) => Some(Bytes::from(value.to_string())),
        };
        let request = http_request(call.url, call.headers, body, call.scheme);
        let started = !self.stop.is_cancelled();
        let Some(outcome) = self.send(request).await else {
            return (
                None,
                Err(if call.mutation && started {
                    unconfirmed("The inbox stopped while the change was being sent")
                } else {
                    stopped().into()
                }),
            );
        };
        let status = match &outcome {
            Ok(HttpOutcome::Response { status, .. }) => Some(*status),
            _ => None,
        };
        let result = match answer(outcome, call.rules, &secrets, &self.clock) {
            Ok(answer) => Ok(answer),
            Err(Failure::Declined(error)) => Err(error),
            Err(Failure::After(error)) if call.mutation => Err(changed_maybe(error)),
            Err(Failure::After(error)) => Err(error),
        };
        (status, result)
    }
}

fn http_request(
    url: &str,
    headers: &[(&str, &str)],
    body: Option<Bytes>,
    scheme: SchemePolicy,
) -> HttpRequest {
    let mut sent = vec![
        ("Accept".to_owned(), "application/json".to_owned()),
        ("User-Agent".to_owned(), USER_AGENT.to_owned()),
    ];
    for (key, value) in headers {
        sent.retain(|(name, _)| !name.eq_ignore_ascii_case(key));
        sent.push(((*key).to_owned(), (*value).to_owned()));
    }
    HttpRequest {
        method: if body.is_some() {
            hyper::http::Method::POST
        } else {
            hyper::http::Method::GET
        },
        url: url.to_owned(),
        headers: sent,
        body,
        timeout: TIMEOUT,
        max_bytes: Some(MAX_RESPONSE_BYTES),
        truncate: false,
        connect_to: None,
        scheme,
        accept_head: None,
    }
}

enum Failure {
    Declined(ForgeError),
    After(ForgeError),
}

pub(crate) fn unconfirmed(message: &str) -> ForgeError {
    ForgeError::Uncertain(BackendError::new(ErrorCode::Unavailable, message).uncertain())
}

fn changed_maybe(failure: ForgeError) -> ForgeError {
    let error = failure.into_error();
    let reason = error.reason.filter(|reason| reason != "rate_limited");
    ForgeError::Uncertain(BackendError {
        reason,
        retryable: false,
        uncertain: true,
        ..error
    })
}

fn answer(
    outcome: Result<HttpOutcome, minicode_platform::http::HttpReadLimit>,
    rules: &dyn HttpErrorRules,
    secrets: &[String],
    clock: &Clock,
) -> Result<Answer, Failure> {
    let name = rules.label();
    let unreachable = || format!("Could not reach {name}");
    let (status, raw, response_headers) = match outcome {
        Ok(HttpOutcome::Response {
            status,
            body,
            headers,
        }) => (status, body, headers),
        Ok(HttpOutcome::Declined(_)) => {
            return Err(Failure::Declined(ForgeError::Unreachable(
                BackendError::new(ErrorCode::Unavailable, unreachable())
                    .with_reason("provider_unreachable"),
            )));
        }
        Ok(HttpOutcome::Ambiguous(_)) => {
            return Err(Failure::After(
                BackendError::new(ErrorCode::Unavailable, unreachable())
                    .with_reason("provider_unreachable")
                    .uncertain()
                    .into(),
            ));
        }
        Err(read) => {
            return Err(Failure::After(
                BackendError::limit(
                    LimitExceeded {
                        name: "max_inbox_response_bytes",
                        limit: read.max as u64,
                        actual: read.actual as u64,
                    },
                    &format!("{name}'s answer was too long:"),
                )
                .uncertain()
                .into(),
            ));
        }
    };
    if (300..400).contains(&status) {
        return Err(Failure::After(
            BackendError::new(
                ErrorCode::Unavailable,
                format!("{name} answered with a redirect, which the inbox doesn't follow"),
            )
            .with_reason("redirect_refused")
            .uncertain()
            .into(),
        ));
    }
    let ok = (200..300).contains(&status);
    let value = match serde_json::from_slice::<Value>(&raw) {
        Ok(value) => redact_value(value, secrets),
        Err(_) if ok => {
            return Err(Failure::After(
                BackendError::new(
                    ErrorCode::Unavailable,
                    format!("{name} returned invalid JSON"),
                )
                .into(),
            ));
        }
        Err(_) => Value::Null,
    };
    if let Some(message) = rules.limited_in_body(&value) {
        let retry_at = retry_at(rules, &response_headers, clock.now_ms());
        return Err(Failure::After(rate_limited(message, retry_at)));
    }
    if !ok || rules.failed_status(status) {
        return Err(Failure::After(failure(
            rules,
            status,
            &value,
            &response_headers,
            secrets,
            clock,
        )));
    }
    Ok(Answer {
        headers: response_headers,
        value,
    })
}

pub(crate) fn credential_secrets(headers: &[(&str, &str)]) -> Vec<String> {
    let header = |name: &str| {
        headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| (*value).to_owned())
            .filter(|value| !value.is_empty())
    };
    let authorization = header("Authorization");
    let mut secrets: Vec<String> = [authorization.clone(), header("PRIVATE-TOKEN")]
        .into_iter()
        .flatten()
        .collect();
    if let Some(authorization) = authorization {
        if let Some(encoded) = authorization.strip_prefix("Basic ") {
            let decoded = STANDARD
                .decode(encoded)
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
                .unwrap_or_default();
            let password = decoded
                .find(':')
                .map_or(decoded.as_str(), |colon| &decoded[colon + 1..])
                .to_owned();
            secrets.extend([encoded.to_owned(), decoded, password]);
        } else if let Some(token) = authorization.strip_prefix("Bearer ") {
            secrets.push(token.to_owned());
        }
    }
    secrets.retain(|secret| !secret.is_empty());
    secrets
}

pub(crate) fn rate_limited(message: String, retry_at: Option<i64>) -> ForgeError {
    ForgeError::RateLimited {
        retry_at,
        error: BackendError::new(ErrorCode::Unavailable, message)
            .with_reason("rate_limited")
            .retryable(),
    }
}

fn failure(
    rules: &dyn HttpErrorRules,
    status: u16,
    value: &Value,
    headers: &[(String, String)],
    secrets: &[String],
    clock: &Clock,
) -> ForgeError {
    let name = rules.label();
    if rules.credentials_refused(status) {
        return ForgeError::CredentialsInvalid(
            BackendError::new(ErrorCode::Unavailable, rules.credentials_message())
                .with_reason("provider_credentials_invalid"),
        );
    }
    if let Some(message) = rules.not_found(status) {
        return BackendError::new(ErrorCode::NotFound, message).into();
    }
    let mut message = redact(&rules.message(value), secrets);
    if rules.resource_refused(status) {
        if message.is_empty() {
            message = format!("{name} access to the requested resource was denied");
        }
        return ForgeError::Refused(
            BackendError::new(ErrorCode::Forbidden, message)
                .with_reason("provider_resource_refused"),
        );
    }
    if status == 429 {
        return rate_limited(
            if message.is_empty() {
                format!("{name} rate limit reached")
            } else {
                message
            },
            retry_at(rules, headers, clock.now_ms()),
        );
    }
    if message.is_empty()
        && let Some(fallback) = rules.fallback_message(status)
    {
        message = fallback.to_owned();
    }
    if message.is_empty() {
        message = format!("{name} request failed ({status})");
    }
    BackendError::new(ErrorCode::Unavailable, message).into()
}

fn retry_at(rules: &dyn HttpErrorRules, headers: &[(String, String)], now: i64) -> Option<i64> {
    let retry_after = header(headers, "retry-after");
    parse_retry_after(retry_after, now)
        .map(|delay| now.saturating_add(delay))
        .or_else(|| rules.reset_at(headers).and_then(|at| reset_within(at, now)))
}
