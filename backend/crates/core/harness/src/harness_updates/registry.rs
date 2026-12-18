use std::sync::Arc;

use async_trait::async_trait;
use hyper::http::Method;
use serde_json::Value;

use super::service::{REGISTRY_TIMEOUT, RegistryClient};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::http::{HttpClient, HttpOutcome, HttpRequest, SchemePolicy};

const REGISTRY: &str = "https://registry.npmjs.org";
const RESPONSE_BYTES: usize = 1024 * 1024;

pub struct NpmRegistry {
    http: Arc<dyn HttpClient>,
}

impl NpmRegistry {
    pub fn new(http: Arc<dyn HttpClient>) -> NpmRegistry {
        NpmRegistry { http }
    }
}

#[async_trait]
impl RegistryClient for NpmRegistry {
    async fn latest(&self, package: &str) -> Result<String, BackendError> {
        let request = HttpRequest {
            method: Method::GET,
            url: format!("{REGISTRY}/{package}/latest"),
            headers: vec![
                ("User-Agent".to_owned(), "Minicode".to_owned()),
                ("Accept".to_owned(), "application/json".to_owned()),
            ],
            body: None,
            timeout: REGISTRY_TIMEOUT,
            max_bytes: Some(RESPONSE_BYTES),
            truncate: false,
            connect_to: None,
            scheme: SchemePolicy::HttpsOnly,
            accept_head: None,
        };
        let (status, body) = match self.http.send(request).await {
            Ok(HttpOutcome::Response { status, body, .. }) => (status, body),
            Ok(HttpOutcome::Declined(reason) | HttpOutcome::Ambiguous(reason)) => {
                return Err(unavailable(&format!(
                    "the npm registry couldn't be reached: {reason}"
                )));
            }
            Err(limit) => {
                return Err(unavailable(&format!(
                    "the npm registry answer is too long: response_bytes={}, asked for {}",
                    limit.max, limit.actual
                )));
            }
        };
        if !(200..300).contains(&status) {
            return Err(unavailable(&format!(
                "npm registry request failed: {status}"
            )));
        }
        let Ok(answer) = serde_json::from_slice::<Value>(&body) else {
            return Err(unavailable("npm registry returned invalid JSON"));
        };
        match answer.get("version").and_then(Value::as_str).map(str::trim) {
            Some(version) if !version.is_empty() => Ok(version.to_owned()),
            _ => Err(unavailable("npm registry returned no version")),
        }
    }
}

fn unavailable(message: &str) -> BackendError {
    BackendError::new(ErrorCode::Unavailable, message)
        .with_reason("registry_unavailable")
        .retryable()
}
