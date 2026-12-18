mod resolve;

pub use resolve::{ResolveHost, SystemResolver};

use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::Poll;
use std::time::Duration;

use async_trait::async_trait;
use bytes::{Bytes, BytesMut};
use futures::StreamExt;
use futures::stream::FuturesUnordered;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::client::conn::http1;
use hyper::header::{HOST, HeaderName, HeaderValue};
use hyper::{Request, Response, Uri};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls;
use tokio_rustls::rustls::pki_types::ServerName;

#[async_trait]
pub trait HttpClient: Send + Sync {
    async fn send(&self, req: HttpRequest) -> Result<HttpOutcome, HttpReadLimit>;
}

#[derive(Clone)]
pub struct HttpRequest {
    pub method: hyper::http::Method,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Bytes>,
    pub timeout: Duration,
    pub max_bytes: Option<usize>,
    pub truncate: bool,
    pub connect_to: Option<IpAddr>,
    pub scheme: SchemePolicy,
    pub accept_head: Option<HeadCheck>,
}

pub(crate) type HeadCheck = fn(u16, &[(String, String)]) -> bool;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemePolicy {
    HttpsOnly,
    HttpOrHttps,
}

impl fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpRequest")
            .field("method", &self.method)
            .field("url", &redacted_url(&self.url))
            .field("headers", &names(&self.headers))
            .field("body", &self.body.as_ref().map(|body| Length(body.len())))
            .field("timeout", &self.timeout)
            .field("max_bytes", &self.max_bytes)
            .field("truncate", &self.truncate)
            .field("connect_to", &self.connect_to)
            .field("scheme", &self.scheme)
            .field("accept_head", &self.accept_head.is_some())
            .finish()
    }
}

#[derive(Clone)]
pub enum HttpOutcome {
    Response {
        status: u16,
        body: Bytes,
        headers: Vec<(String, String)>,
    },
    Declined(String),
    Ambiguous(String),
}

impl fmt::Debug for HttpOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HttpOutcome::Response {
                status,
                body,
                headers,
            } => f
                .debug_struct("Response")
                .field("status", status)
                .field("body", &Length(body.len()))
                .field("headers", &names(headers))
                .finish(),
            HttpOutcome::Declined(reason) => f.debug_tuple("Declined").field(reason).finish(),
            HttpOutcome::Ambiguous(reason) => f.debug_tuple("Ambiguous").field(reason).finish(),
        }
    }
}

pub fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the response body is too long: max_bytes={max}, asked for {actual}")]
pub struct HttpReadLimit {
    pub max: usize,
    pub actual: usize,
}

#[derive(Debug, Clone)]
enum HttpRouting {
    Network,
    Test { base: Option<String> },
}

pub struct HyperHttp {
    routing: HttpRouting,
    tls: TlsConnector,
}

#[derive(Debug, thiserror::Error)]
#[error("TLS setup failed: {0}")]
pub struct HttpSetupError(#[from] rustls::Error);

impl minicode_kernel::LogCause for HttpSetupError {
    fn cause(&self) -> std::borrow::Cow<'static, str> {
        "http.tls_setup".into()
    }
}

impl HyperHttp {
    pub fn new(test_mode: bool, test_base: Option<String>) -> Result<HyperHttp, HttpSetupError> {
        let routing = if test_mode {
            HttpRouting::Test { base: test_base }
        } else {
            HttpRouting::Network
        };
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let roots = rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        let config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(HyperHttp {
            routing,
            tls: TlsConnector::from(Arc::new(config)),
        })
    }

    async fn exchange(
        &self,
        target: Target,
        req: HttpRequest,
        dispatched: &AtomicBool,
    ) -> Result<HttpOutcome, HttpReadLimit> {
        let request = match build_request(&target, &req) {
            Ok(request) => request,
            Err(reason) => return Ok(HttpOutcome::Declined(reason)),
        };
        let tcp = match connect(&target.addresses).await {
            Ok(tcp) => tcp,
            Err(reason) => return Ok(HttpOutcome::Declined(reason)),
        };
        let Some(name) = target.tls else {
            return over(tcp, request, &req, dispatched).await;
        };
        let Ok(server_name) = ServerName::try_from(name.clone()) else {
            return Ok(HttpOutcome::Declined(format!(
                "{name} is not a name TLS can check"
            )));
        };
        match self.tls.connect(server_name, tcp).await {
            Ok(tls) => over(tls, request, &req, dispatched).await,
            Err(error) => Ok(HttpOutcome::Declined(format!(
                "the TLS handshake with {name} failed: {error}"
            ))),
        }
    }
}

#[async_trait]
impl HttpClient for HyperHttp {
    async fn send(&self, req: HttpRequest) -> Result<HttpOutcome, HttpReadLimit> {
        if minicode_kernel::testing::test_mode() && matches!(self.routing, HttpRouting::Network) {
            return Ok(HttpOutcome::Declined(
                "network HTTP is disabled in MINICODE_TEST; configure a test-mode client"
                    .to_owned(),
            ));
        }
        let target = match target(&self.routing, &req.url, req.connect_to, req.scheme) {
            Ok(target) => target,
            Err(reason) => return Ok(HttpOutcome::Declined(reason)),
        };
        let timeout = req.timeout;
        let dispatched = AtomicBool::new(false);
        match tokio::time::timeout(timeout, self.exchange(target, req, &dispatched)).await {
            Ok(outcome) => outcome,
            Err(_) if dispatched.load(Ordering::SeqCst) => Ok(HttpOutcome::Ambiguous(format!(
                "no whole response within the request's timeout_ms={}",
                timeout.as_millis()
            ))),
            Err(_) => Ok(HttpOutcome::Declined(format!(
                "the connection wasn't ready within the request's timeout_ms={}",
                timeout.as_millis()
            ))),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Target {
    addresses: Addresses,
    tls: Option<String>,
    host: String,
    path: String,
}

#[derive(Debug, PartialEq, Eq)]
enum Addresses {
    Pinned(SocketAddr),
    Lookup { host: String, port: u16 },
}

fn target(
    routing: &HttpRouting,
    url: &str,
    connect_to: Option<IpAddr>,
    policy: SchemePolicy,
) -> Result<Target, String> {
    let not_absolute = || format!("{} is not an absolute URL", redacted_url(url));
    let uri: Uri = url.parse().map_err(|_| not_absolute())?;
    let (Some(scheme), Some(authority)) = (uri.scheme_str(), uri.authority()) else {
        return Err(not_absolute());
    };
    if authority.as_str().contains('@') {
        return Err("a URL with credentials in it is not sent".to_owned());
    }
    let tls = match (scheme, policy) {
        ("https", _) => true,
        ("http", SchemePolicy::HttpOrHttps) => false,
        _ => return Err(format!("{scheme} URLs are not sent for this request")),
    };
    let host = authority.as_str().to_owned();
    let path = match uri.path_and_query().map(|path| path.as_str()) {
        None | Some("") => "/".to_owned(),
        Some(path) => path.to_owned(),
    };
    match routing {
        HttpRouting::Network => {
            let name = bare(authority.host()).to_owned();
            let port = uri.port_u16().unwrap_or(if tls { 443 } else { 80 });
            let addresses = match connect_to.or_else(|| name.parse().ok()) {
                Some(ip) => Addresses::Pinned(SocketAddr::new(ip, port)),
                None => Addresses::Lookup {
                    host: name.clone(),
                    port,
                },
            };
            Ok(Target {
                addresses,
                tls: tls.then_some(name),
                host,
                path,
            })
        }
        HttpRouting::Test { base: None } => {
            Err("test mode sends requests only to a loopback test base, and none is set".to_owned())
        }
        HttpRouting::Test { base: Some(base) } => Ok(Target {
            addresses: Addresses::Pinned(test_base(base)?),
            tls: None,
            host,
            path,
        }),
    }
}

fn test_base(base: &str) -> Result<SocketAddr, String> {
    let refuse = || {
        format!("test base {base} is not http:// and a loopback IP literal with nothing after it")
    };
    let uri: Uri = base.parse().map_err(|_| refuse())?;
    let Some(authority) = uri.authority() else {
        return Err(refuse());
    };
    if uri.scheme_str() != Some("http")
        || authority.as_str().contains('@')
        || !matches!(uri.path(), "" | "/")
        || uri.query().is_some()
    {
        return Err(refuse());
    }
    let ip: IpAddr = bare(authority.host()).parse().map_err(|_| refuse())?;
    if !ip.is_loopback() {
        return Err(refuse());
    }
    Ok(SocketAddr::new(ip, uri.port_u16().unwrap_or(80)))
}

fn bare(host: &str) -> &str {
    host.strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host)
}

fn build_request(target: &Target, req: &HttpRequest) -> Result<Request<Full<Bytes>>, String> {
    let mut request = Request::builder()
        .method(req.method.clone())
        .uri(target.path.as_str())
        .header(HOST, target.host.as_str())
        .body(Full::new(req.body.clone().unwrap_or_default()))
        .map_err(|error| format!("the request can't be built: {error}"))?;
    for (name, value) in &req.headers {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| format!("{name:?} is not a header name"))?;
        if name == HOST {
            return Err("the Host header comes from the URL".to_owned());
        }
        let value = HeaderValue::from_str(value)
            .map_err(|_| format!("the value of header {name} can't be sent in HTTP/1"))?;
        request.headers_mut().append(name, value);
    }
    Ok(request)
}

async fn connect(addresses: &Addresses) -> Result<TcpStream, String> {
    let candidates: Vec<SocketAddr> = match addresses {
        Addresses::Pinned(address) => vec![*address],
        Addresses::Lookup { host, port } => tokio::net::lookup_host((host.as_str(), *port))
            .await
            .map_err(|error| format!("looking up {host} failed: {error}"))?
            .collect(),
    };
    let mut attempts: FuturesUnordered<_> = candidates
        .into_iter()
        .map(|address| async move { (address, TcpStream::connect(address).await) })
        .collect();
    let mut failure = None;
    while let Some((address, attempt)) = attempts.next().await {
        match attempt {
            Ok(stream) => return Ok(stream),
            Err(error) => failure = Some(format!("connecting to {address} failed: {error}")),
        }
    }
    Err(failure.unwrap_or_else(|| "the host has no address".to_owned()))
}

async fn over<T>(
    io: T,
    request: Request<Full<Bytes>>,
    req: &HttpRequest,
    dispatched: &AtomicBool,
) -> Result<HttpOutcome, HttpReadLimit>
where
    T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut sender, connection) = match http1::handshake::<_, Full<Bytes>>(TokioIo::new(io)).await
    {
        Ok(parts) => parts,
        Err(error) => {
            return Ok(HttpOutcome::Declined(format!(
                "the HTTP/1 connection couldn't start: {error}"
            )));
        }
    };
    let (max_bytes, truncate, accept_head) = (req.max_bytes, req.truncate, req.accept_head);
    let exchange = async move {
        if let Err(error) = sender.ready().await {
            return Ok(HttpOutcome::Declined(format!(
                "the connection closed before the request was sent: {error}"
            )));
        }
        dispatched.store(true, Ordering::SeqCst);
        let response = match sender.try_send_request(request).await {
            Ok(response) => response,
            Err(mut error) => {
                let unsent = error.take_message().is_some();
                let error = error.into_error();
                return Ok(if unsent {
                    HttpOutcome::Declined(format!(
                        "the connection gave the request back unsent: {error}"
                    ))
                } else {
                    HttpOutcome::Ambiguous(format!("the request failed once sent: {error}"))
                });
            }
        };
        read(response, max_bytes, truncate, accept_head).await
    };
    drive(connection, exchange).await
}

async fn drive<C, E>(connection: C, exchange: E) -> E::Output
where
    C: Future,
    E: Future,
{
    let mut connection = std::pin::pin!(Some(connection));
    let mut exchange = std::pin::pin!(exchange);
    std::future::poll_fn(|cx| {
        if let Poll::Ready(output) = exchange.as_mut().poll(cx) {
            return Poll::Ready(output);
        }
        if let Some(open) = connection.as_mut().as_pin_mut()
            && open.poll(cx).is_ready()
        {
            connection.set(None);
            return exchange.as_mut().poll(cx);
        }
        Poll::Pending
    })
    .await
}

async fn read(
    response: Response<Incoming>,
    max_bytes: Option<usize>,
    truncate: bool,
    accept_head: Option<HeadCheck>,
) -> Result<HttpOutcome, HttpReadLimit> {
    let status = response.status().as_u16();
    let headers: Vec<(String, String)> = response
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_owned(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect();
    if accept_head.is_some_and(|accept| !accept(status, &headers)) {
        return Ok(HttpOutcome::Response {
            status,
            body: Bytes::new(),
            headers,
        });
    }
    let mut body = response.into_body();
    let mut bytes = BytesMut::new();
    while let Some(frame) = body.frame().await {
        let frame = match frame {
            Ok(frame) => frame,
            Err(error) => {
                return Ok(HttpOutcome::Ambiguous(format!(
                    "the response body broke off after {} bytes: {error}",
                    bytes.len()
                )));
            }
        };
        if let Ok(data) = frame.into_data() {
            let actual = bytes.len().saturating_add(data.len());
            if let Some(max) = max_bytes
                && actual > max
            {
                if !truncate {
                    return Err(HttpReadLimit { max, actual });
                }
                bytes.extend_from_slice(&data[..max - bytes.len()]);
                break;
            }
            bytes.extend_from_slice(&data);
        }
    }
    Ok(HttpOutcome::Response {
        status,
        body: bytes.freeze(),
        headers,
    })
}

pub fn redacted_url(url: &str) -> String {
    let (head, rest) = match url.split_once(['?', '#']) {
        Some((head, _)) => (head, "?<redacted>"),
        None => (url, ""),
    };
    let head = match head.split_once("://") {
        Some((scheme, after)) => {
            let authority_end = after.find('/').unwrap_or(after.len());
            match after[..authority_end].rsplit_once('@') {
                Some((_, host)) => {
                    format!("{scheme}://<redacted>@{host}{}", &after[authority_end..])
                }
                None => head.to_owned(),
            }
        }
        None => head.to_owned(),
    };
    format!("{head}{rest}")
}

fn names(headers: &[(String, String)]) -> Vec<&str> {
    headers.iter().map(|(name, _)| name.as_str()).collect()
}

struct Length(usize);

impl fmt::Debug for Length {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<{} bytes>", self.0)
    }
}
