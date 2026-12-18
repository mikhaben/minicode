use std::collections::VecDeque;
use std::fmt;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use base64::Engine as _;
use bytes::Bytes;
use futures::Stream;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::header::{ACCEPT, AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, HeaderValue};
use hyper::{Method, Request, Response, Uri};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use serde_json::Value;

use super::sse::{SseDecoder, SseEvent};
use minicode_kernel::LimitExceeded;

pub const MAX_HTTP_BYTES: usize = 64 * 1024 * 1024;

const STATUS_BODY_CHARS: usize = 500;

#[derive(Clone)]
pub struct BasicAuth {
    pub user: String,
    pub password: String,
}

impl fmt::Debug for BasicAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BasicAuth({}, …)", self.user)
    }
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum HttpError {
    #[error(
        "{base} is not a loopback address; only http://127.0.0.1:<port> or http://localhost:<port> is allowed"
    )]
    NotLoopback { base: String },
    #[error("HTTP {status}: {body}")]
    Status { status: u16, body: String },
    #[error("no response within {limit_ms} ms")]
    Timeout { limit_ms: u64 },
    #[error("{0}")]
    TooLarge(LimitExceeded),
    #[error("{0}")]
    Io(String),
    #[error("{0}")]
    Decode(String),
}

#[derive(Clone)]
pub struct LoopbackHttp {
    port: u16,
    auth: Option<(BasicAuth, HeaderValue)>,
    client: Client<HttpConnector, Full<Bytes>>,
}

impl fmt::Debug for LoopbackHttp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoopbackHttp")
            .field("port", &self.port)
            .field("auth", &self.auth.as_ref().map(|(auth, _)| auth))
            .finish()
    }
}

impl LoopbackHttp {
    pub fn new(base: &str, auth: Option<BasicAuth>) -> Result<LoopbackHttp, HttpError> {
        let port = loopback_port(base).ok_or_else(|| HttpError::NotLoopback {
            base: base.to_owned(),
        })?;
        let auth = auth
            .map(|auth| {
                let token = base64::engine::general_purpose::STANDARD
                    .encode(format!("{}:{}", auth.user, auth.password));
                let mut value = HeaderValue::from_str(&format!("Basic {token}"))
                    .map_err(|e| HttpError::Io(format!("invalid credentials: {e}")))?;
                value.set_sensitive(true);
                Ok::<_, HttpError>((auth, value))
            })
            .transpose()?;
        let mut connector = HttpConnector::new();
        connector.set_nodelay(true);
        let client = Client::builder(TokioExecutor::new()).build(connector);
        Ok(LoopbackHttp { port, auth, client })
    }

    pub async fn request(
        &self,
        method: Method,
        path_and_query: &str,
        headers: &[(&str, &str)],
        body: Option<&Value>,
        timeout: Duration,
        with_auth: bool,
    ) -> Result<(u16, Option<Value>), HttpError> {
        bounded(timeout, async {
            let response = self
                .send(method, path_and_query, headers, body, with_auth, JSON)
                .await?;
            let status = response.status().as_u16();
            let bytes = read_body(response).await?;
            Ok((status, any_value(&bytes)))
        })
        .await
    }

    pub async fn json(
        &self,
        method: Method,
        path_and_query: &str,
        headers: &[(&str, &str)],
        body: Option<&Value>,
        timeout: Duration,
    ) -> Result<Option<Value>, HttpError> {
        let what = format!("{method} {path_and_query}");
        bounded(timeout, async {
            let response = self
                .send(method, path_and_query, headers, body, true, JSON)
                .await?;
            let response = success(response).await?;
            let bytes = read_body(response).await?;
            if bytes.trim_ascii().is_empty() {
                return Ok(None);
            }
            serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|e| HttpError::Decode(format!("the response to {what} is not JSON: {e}")))
        })
        .await
    }

    pub async fn events(
        &self,
        path_and_query: &str,
        headers: &[(&str, &str)],
    ) -> Result<SseStream, HttpError> {
        let response = self
            .send(
                Method::GET,
                path_and_query,
                headers,
                None,
                true,
                EVENT_STREAM,
            )
            .await?;
        let response = success(response).await?;
        Ok(SseStream::new(response.into_body()))
    }

    async fn send(
        &self,
        method: Method,
        path_and_query: &str,
        headers: &[(&str, &str)],
        body: Option<&Value>,
        with_auth: bool,
        accept: &'static str,
    ) -> Result<Response<Incoming>, HttpError> {
        let uri = self.uri(path_and_query)?;
        let mut request = Request::builder()
            .method(method)
            .uri(uri)
            .header(ACCEPT, accept);
        if with_auth && let Some((_, value)) = &self.auth {
            request = request.header(AUTHORIZATION, value.clone());
        }
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let body = match body {
            Some(body) => {
                request = request.header(CONTENT_TYPE, JSON);
                Full::new(Bytes::from(body.to_string()))
            }
            None => Full::new(Bytes::new()),
        };
        let request = request
            .body(body)
            .map_err(|e| HttpError::Io(format!("invalid request to {path_and_query}: {e}")))?;
        self.client
            .request(request)
            .await
            .map_err(|e| HttpError::Io(error_chain(&e)))
    }

    fn uri(&self, path_and_query: &str) -> Result<Uri, HttpError> {
        let invalid =
            |reason: &str| HttpError::Io(format!("invalid path {path_and_query:?}: {reason}"));
        if !path_and_query.starts_with('/') {
            return Err(invalid("it must start with /"));
        }
        let uri: Uri = format!("http://127.0.0.1:{}{path_and_query}", self.port)
            .parse()
            .map_err(|e: hyper::http::uri::InvalidUri| invalid(&e.to_string()))?;
        if uri.host() != Some("127.0.0.1") || uri.port_u16() != Some(self.port) {
            return Err(invalid("it changes the host"));
        }
        Ok(uri)
    }
}

const JSON: &str = "application/json";
const EVENT_STREAM: &str = "text/event-stream";

fn loopback_port(base: &str) -> Option<u16> {
    let rest = base.strip_prefix("http://")?;
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let (host, port) = rest.split_once(':')?;
    if host != "127.0.0.1" && host != "localhost" {
        return None;
    }
    if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    port.parse().ok().filter(|port| *port != 0)
}

async fn bounded<T>(
    timeout: Duration,
    work: impl Future<Output = Result<T, HttpError>>,
) -> Result<T, HttpError> {
    tokio::time::timeout(timeout, work)
        .await
        .unwrap_or_else(|_| {
            Err(HttpError::Timeout {
                limit_ms: u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
            })
        })
}

async fn success(response: Response<Incoming>) -> Result<Response<Incoming>, HttpError> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let mut body = response.into_body();
    let mut prefix = Vec::new();
    while prefix.len() < STATUS_BODY_CHARS * 4 {
        match body.frame().await {
            Some(Ok(frame)) => {
                if let Ok(data) = frame.into_data() {
                    prefix.extend_from_slice(&data);
                }
            }
            Some(Err(_)) | None => break,
        }
    }
    Err(HttpError::Status {
        status: status.as_u16(),
        body: String::from_utf8_lossy(&prefix)
            .chars()
            .take(STATUS_BODY_CHARS)
            .collect(),
    })
}

async fn read_body(response: Response<Incoming>) -> Result<Vec<u8>, HttpError> {
    let too_large = |actual: u64| {
        HttpError::TooLarge(LimitExceeded {
            name: "http_body_bytes",
            limit: MAX_HTTP_BYTES as u64,
            actual,
        })
    };
    let declared = response
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    if let Some(declared) = declared.filter(|n| *n > MAX_HTTP_BYTES as u64) {
        return Err(too_large(declared));
    }
    let mut body = response.into_body();
    let mut bytes = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|e| HttpError::Io(error_chain(&e)))?;
        if let Ok(data) = frame.into_data() {
            let total = bytes.len() + data.len();
            if total > MAX_HTTP_BYTES {
                return Err(too_large(total as u64));
            }
            bytes.extend_from_slice(&data);
        }
    }
    Ok(bytes)
}

fn any_value(bytes: &[u8]) -> Option<Value> {
    if bytes.trim_ascii().is_empty() {
        return None;
    }
    Some(
        serde_json::from_slice(bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(bytes).into_owned())),
    )
}

fn error_chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

pub struct SseStream {
    inner: Pin<Box<dyn Stream<Item = Result<SseEvent, HttpError>> + Send>>,
}

struct SseState {
    body: Incoming,
    decoder: SseDecoder,
    ready: VecDeque<SseEvent>,
    done: bool,
}

impl SseStream {
    fn new(body: Incoming) -> SseStream {
        let state = SseState {
            body,
            decoder: SseDecoder::new(MAX_HTTP_BYTES),
            ready: VecDeque::new(),
            done: false,
        };
        let inner = futures::stream::unfold(state, |mut state| async move {
            loop {
                if let Some(event) = state.ready.pop_front() {
                    return Some((Ok(event), state));
                }
                if state.done {
                    return None;
                }
                match state.body.frame().await {
                    None => state.done = true,
                    Some(Err(e)) => {
                        state.done = true;
                        return Some((Err(HttpError::Io(error_chain(&e))), state));
                    }
                    Some(Ok(frame)) => {
                        let Ok(data) = frame.into_data() else {
                            continue;
                        };
                        match state.decoder.push(&data) {
                            Ok(events) => state.ready.extend(events),
                            Err(e) => {
                                state.done = true;
                                return Some((Err(e), state));
                            }
                        }
                    }
                }
            }
        });
        SseStream {
            inner: Box::pin(inner),
        }
    }
}

impl Stream for SseStream {
    type Item = Result<SseEvent, HttpError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.inner.as_mut().poll_next(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback_bases_are_accepted() {
        for base in [
            "http://127.0.0.1:4096",
            "http://127.0.0.1:4096/",
            "http://localhost:1",
        ] {
            assert!(loopback_port(base).is_some(), "{base}");
        }
        for base in [
            "http://example.com:4096",
            "https://127.0.0.1:4096",
            "http://127.0.0.1",
            "http://127.0.0.1:0",
            "http://127.0.0.1:+80",
            "http://127.0.0.1:4096@example.com",
            "http://127.0.0.1:4096/api",
            "http://127.0.0.2:4096",
            "http://[::1]:4096",
        ] {
            assert!(loopback_port(base).is_none(), "{base}");
        }
    }

    #[test]
    fn a_path_cannot_change_the_host() {
        let http = LoopbackHttp::new("http://localhost:4096", None).expect("loopback");
        assert!(http.uri("@example.com/x").is_err());
        assert!(http.uri("example.com/x").is_err());
        let uri = http
            .uri("//example.com/x")
            .expect("a path that starts with //");
        assert_eq!(uri.host(), Some("127.0.0.1"));
        assert_eq!(uri.path(), "//example.com/x");
    }
}
