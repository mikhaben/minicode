use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use bytes::Bytes;
use hyper::http::Method;
use serde_json::Value;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::http::{HttpClient, HttpOutcome, HttpReadLimit, HttpRequest};
use minicode_protocol::accounts::{AccountProvider, ResetOutcome, UsageConsumeResetCreditParams};

use super::ResetCredits;
use crate::manager::CredentialManager;
use crate::usage::UsageService;

#[derive(Clone, Copy)]
pub(super) enum ClaimReply {
    Answer(u16, &'static str),
    Declined,
    Ambiguous,
}

#[derive(Debug, Clone)]
pub(super) struct Sent {
    pub(super) method: Method,
    pub(super) url: String,
    pub(super) headers: Vec<(String, String)>,
    pub(super) body: Value,
}

impl Sent {
    pub(super) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

pub(super) type Reads = fn(&ClaimServer, &HttpRequest) -> Option<HttpOutcome>;

pub(super) struct ClaimServer {
    claims: Mutex<Vec<Sent>>,
    reply: Mutex<ClaimReply>,
    redeemed: Mutex<bool>,
    redeems: &'static str,
    reads: Reads,
}

impl ClaimServer {
    pub(super) fn answering(reply: ClaimReply, redeems: &'static str, reads: Reads) -> Arc<Self> {
        Arc::new(ClaimServer {
            claims: Mutex::default(),
            reply: Mutex::new(reply),
            redeemed: Mutex::new(false),
            redeems,
            reads,
        })
    }

    pub(super) fn answer(&self, reply: ClaimReply) {
        *self.reply.lock().unwrap() = reply;
    }

    pub(super) fn claims(&self) -> Vec<Sent> {
        self.claims.lock().unwrap().clone()
    }

    pub(super) fn redeemed(&self) -> bool {
        *self.redeemed.lock().unwrap()
    }
}

pub(super) fn authorized(request: &HttpRequest, access: &str) -> bool {
    let bearer = format!("Bearer {access}");
    request
        .headers
        .iter()
        .any(|(name, value)| name == "Authorization" && *value == bearer)
}

pub(super) fn answered(body: String) -> HttpOutcome {
    HttpOutcome::Response {
        status: 200,
        body: Bytes::from(body),
        headers: Vec::new(),
    }
}

#[async_trait]
impl HttpClient for ClaimServer {
    async fn send(&self, request: HttpRequest) -> Result<HttpOutcome, HttpReadLimit> {
        if let Some(read) = (self.reads)(self, &request) {
            return Ok(read);
        }
        let body = request
            .body
            .as_ref()
            .and_then(|body| serde_json::from_slice(body).ok())
            .unwrap_or(Value::Null);
        self.claims.lock().unwrap().push(Sent {
            method: request.method.clone(),
            url: request.url.clone(),
            headers: request.headers.clone(),
            body,
        });
        let reply = *self.reply.lock().unwrap();
        Ok(match reply {
            ClaimReply::Answer(status, answer) => {
                if status == 200 && answer.contains(self.redeems) {
                    *self.redeemed.lock().unwrap() = true;
                }
                HttpOutcome::Response {
                    status,
                    body: Bytes::from_static(answer.as_bytes()),
                    headers: Vec::new(),
                }
            }
            ClaimReply::Declined => HttpOutcome::Declined("connection refused".to_owned()),
            ClaimReply::Ambiguous => HttpOutcome::Ambiguous("connection reset".to_owned()),
        })
    }
}

pub(super) fn claim_of(
    provider: AccountProvider,
    key: &str,
    credit: &str,
    identity: &str,
) -> UsageConsumeResetCreditParams {
    UsageConsumeResetCreditParams {
        idempotency_key: key.to_owned(),
        credit_id: Some(credit.to_owned()),
        provider,
        account_id: "default".to_owned(),
        expected_identity_key: Some(identity.to_owned()),
    }
}

pub(super) fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

pub(super) async fn stop(credits: ResetCredits, usage: UsageService, manager: CredentialManager) {
    credits.stop().await;
    usage.stop().await;
    manager.stop().await;
}

pub(super) fn refusal(
    result: Result<ResetOutcome, BackendError>,
) -> (ErrorCode, Option<String>, bool) {
    let error = result.unwrap_err();
    (error.code, error.reason, error.uncertain)
}
