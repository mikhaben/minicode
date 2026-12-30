use std::sync::Arc;

use async_trait::async_trait;
use hyper::http::Method;
use serde_json::Value;

use super::service::{REGISTRY_TIMEOUT, RegistryClient};
use crate::api::UpdateSource;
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
    async fn latest(&self, source: &UpdateSource) -> Result<String, BackendError> {
        let (url, label) = match source {
            UpdateSource::Npm { package } => {
                (format!("{REGISTRY}/{package}/latest"), "npm registry")
            }
            UpdateSource::ReleaseFeed { url, .. } => (url.clone(), "release feed"),
        };
        let request = HttpRequest {
            method: Method::GET,
            url,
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
                    "the {label} couldn't be reached: {reason}"
                )));
            }
            Err(limit) => {
                return Err(unavailable(&format!(
                    "the {label} answer is too long: response_bytes={}, asked for {}",
                    limit.max, limit.actual
                )));
            }
        };
        if !(200..300).contains(&status) {
            return Err(unavailable(&format!("{label} request failed: {status}")));
        }
        let Ok(answer) = serde_json::from_slice::<Value>(&body) else {
            return Err(unavailable(&format!("{label} returned invalid JSON")));
        };
        let version = match source {
            UpdateSource::Npm { .. } => answer.get("version"),
            UpdateSource::ReleaseFeed { product, .. } => answer
                .get("latest")
                .and_then(|latest| latest.get(product))
                .and_then(|entry| entry.get("version")),
        };
        match version.and_then(Value::as_str).map(str::trim) {
            Some(version) if !version.is_empty() => Ok(version.to_owned()),
            _ => Err(unavailable(&format!("{label} returned no version"))),
        }
    }
}

fn unavailable(message: &str) -> BackendError {
    BackendError::new(ErrorCode::Unavailable, message)
        .with_reason("registry_unavailable")
        .retryable()
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use bytes::Bytes;
    use minicode_kernel::lock;
    use minicode_platform::http::HttpReadLimit;

    use super::*;

    type Reply = Result<HttpOutcome, HttpReadLimit>;

    struct StubHttp {
        replies: Mutex<VecDeque<Reply>>,
        requests: Mutex<Vec<HttpRequest>>,
    }

    impl StubHttp {
        fn new(replies: Vec<Reply>) -> Arc<StubHttp> {
            Arc::new(StubHttp {
                replies: Mutex::new(replies.into()),
                requests: Mutex::new(Vec::new()),
            })
        }

        fn requests(&self) -> Vec<HttpRequest> {
            lock(&self.requests).clone()
        }
    }

    #[async_trait]
    impl HttpClient for StubHttp {
        async fn send(&self, req: HttpRequest) -> Result<HttpOutcome, HttpReadLimit> {
            lock(&self.requests).push(req);
            lock(&self.replies)
                .pop_front()
                .expect("scripted HTTP reply")
        }
    }

    fn json_reply(status: u16, body: &str) -> Reply {
        Ok(HttpOutcome::Response {
            status,
            body: Bytes::from(body.to_owned()),
            headers: Vec::new(),
        })
    }

    #[tokio::test]
    async fn release_feed_reads_latest_product_version_with_same_limits_and_errors_as_npm() {
        let feed_url = "https://antigravity.google/api/releases.json";
        let source = UpdateSource::ReleaseFeed {
            url: feed_url.to_owned(),
            product: "cli".to_owned(),
        };
        let npm = UpdateSource::Npm {
            package: "@openai/codex".to_owned(),
        };
        let http = StubHttp::new(vec![
            json_reply(
                200,
                r#"{"latest":{"cli":{"version":" 1.6.4 "},"hub":{"version":"2.43.1"}}}"#,
            ),
            json_reply(200, r#"{"latest":{"hub":{"version":"2.43.1"}}}"#),
            json_reply(200, r#"{"latest":{"cli":{"version":"   "}}}"#),
            json_reply(200, "not json"),
            json_reply(503, "{}"),
            Err(HttpReadLimit {
                max: RESPONSE_BYTES,
                actual: RESPONSE_BYTES + 1,
            }),
            Ok(HttpOutcome::Declined("offline".to_owned())),
            json_reply(200, r#"{"version":"0.160.0"}"#),
        ]);
        let registry = NpmRegistry::new(Arc::clone(&http) as Arc<dyn HttpClient>);

        assert_eq!(registry.latest(&source).await.unwrap(), "1.6.4");
        for expected in [
            "release feed returned no version",
            "release feed returned no version",
            "release feed returned invalid JSON",
            "release feed request failed: 503",
            "response_bytes=1048576, asked for 1048577",
            "the release feed couldn't be reached: offline",
        ] {
            let error = registry.latest(&source).await.unwrap_err();
            assert_eq!(
                (error.code, error.reason.as_deref(), error.retryable),
                (ErrorCode::Unavailable, Some("registry_unavailable"), true)
            );
            assert!(error.message.contains(expected), "{error:?}");
        }
        assert_eq!(registry.latest(&npm).await.unwrap(), "0.160.0");

        let sent = http.requests();
        assert_eq!(sent[0].url, feed_url);
        assert_eq!(sent[0].timeout, REGISTRY_TIMEOUT);
        assert_eq!(sent[0].max_bytes, Some(RESPONSE_BYTES));
        assert_eq!(sent[0].scheme, SchemePolicy::HttpsOnly);
        assert_eq!(
            sent[7].url,
            "https://registry.npmjs.org/@openai/codex/latest"
        );
    }
}
