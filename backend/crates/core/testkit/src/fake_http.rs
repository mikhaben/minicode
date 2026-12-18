use std::collections::BTreeMap;
use std::convert::Infallible;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::connect_info::Connected;
use axum::extract::{ConnectInfo, Query, Request, State};
use axum::http::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, WWW_AUTHENTICATE};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::serve::{IncomingStream, Listener};
use base64::Engine as _;
use futures::StreamExt as _;
use futures::channel::mpsc as stream;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot, watch};

use super::scenario::{ExpectHttp, HttpAuth, HttpRecord, json_subset};

pub(crate) const OPENCODE_USER: &str = "opencode";
pub(crate) const OPENCODE_PASSWORD_ENV: &str = "OPENCODE_SERVER_PASSWORD";

const EVENT_STREAM: &str = "text/event-stream";

pub(crate) fn port_arg(args: &[String]) -> Result<u16, String> {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let value = if arg == "--port" {
            args.next().map_or("nothing", String::as_str)
        } else if let Some(value) = arg.strip_prefix("--port=") {
            value
        } else {
            continue;
        };
        return value.parse().map_err(|_| value.to_owned());
    }
    Ok(0)
}

pub struct FakeHttp {
    shared: Arc<Shared>,
    queue: mpsc::UnboundedReceiver<Exchange>,
    port: Option<u16>,
}

struct Shared {
    log: Box<dyn Fn(HttpRecord) + Send + Sync>,
    required: Mutex<Option<(String, String)>>,
    queue: mpsc::UnboundedSender<Exchange>,
    streams: watch::Sender<Vec<EventStream>>,
    unwritten: Arc<watch::Sender<usize>>,
    holding: AtomicBool,
}

struct EventStream {
    path: String,
    frames: stream::UnboundedSender<(Bytes, Unwritten)>,
}

struct Unwritten(Arc<watch::Sender<usize>>);

impl Unwritten {
    fn new(count: &Arc<watch::Sender<usize>>) -> Unwritten {
        count.send_modify(|count| *count += 1);
        Unwritten(count.clone())
    }
}

impl Drop for Unwritten {
    fn drop(&mut self) {
        self.0.send_modify(|count| *count -= 1);
    }
}

#[derive(Clone, Default)]
struct FlushBatch(Arc<Mutex<Vec<Unwritten>>>);

impl FlushBatch {
    fn consumed(&self, token: Unwritten) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(token);
    }

    fn flushed(&self) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

struct FlushSocket {
    socket: TcpStream,
    batch: FlushBatch,
}

impl AsyncRead for FlushSocket {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_read(cx, buf)
    }
}

impl AsyncWrite for FlushSocket {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.socket).poll_write(cx, buf)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.socket).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.socket.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let flushed = Pin::new(&mut self.socket).poll_flush(cx);
        if matches!(flushed, Poll::Ready(Ok(()))) {
            self.batch.flushed();
        }
        flushed
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_shutdown(cx)
    }
}

impl Drop for FlushSocket {
    fn drop(&mut self) {
        self.batch.flushed();
    }
}

struct FlushListener(TcpListener);

impl Listener for FlushListener {
    type Io = FlushSocket;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let (socket, addr) = Listener::accept(&mut self.0).await;
        (
            FlushSocket {
                socket,
                batch: FlushBatch::default(),
            },
            addr,
        )
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.0.local_addr()
    }
}

impl Connected<IncomingStream<'_, FlushListener>> for FlushBatch {
    fn connect_info(stream: IncomingStream<'_, FlushListener>) -> Self {
        stream.io().batch.clone()
    }
}

impl FakeHttp {
    pub fn new(log: impl Fn(HttpRecord) + Send + Sync + 'static) -> FakeHttp {
        let (queue, queue_rx) = mpsc::unbounded_channel();
        FakeHttp {
            shared: Arc::new(Shared {
                log: Box::new(log),
                required: Mutex::new(None),
                queue,
                streams: watch::Sender::new(Vec::new()),
                unwritten: Arc::new(watch::Sender::new(0)),
                holding: AtomicBool::new(false),
            }),
            queue: queue_rx,
            port: None,
        }
    }

    pub async fn listen(&mut self, port: u16) -> io::Result<u16> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
        let port = listener.local_addr()?.port();
        let app = Router::new()
            .fallback(handle)
            .with_state(self.shared.clone());
        tokio::spawn(async move {
            if let Err(error) = axum::serve(
                FlushListener(listener),
                app.into_make_service_with_connect_info::<FlushBatch>(),
            )
            .await
            {
                eprintln!("fake-harness: HTTP server: {error}");
            }
        });
        self.port = Some(port);
        Ok(port)
    }

    pub fn port(&self) -> Option<u16> {
        self.port
    }

    pub(crate) fn reject_unauthenticated(&self, user: &str, password: &str) {
        *self
            .shared
            .required
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some((user.to_owned(), password.to_owned()));
    }

    pub(crate) async fn next_request(&mut self) -> Exchange {
        match self.queue.recv().await {
            Some(exchange) => exchange,
            None => std::future::pending().await,
        }
    }

    pub async fn sse_wait(&self, path: &str) {
        let mut streams = self.shared.streams.subscribe();
        let _ = streams
            .wait_for(|open| {
                open.iter()
                    .any(|stream| stream.path == path && !stream.frames.is_closed())
            })
            .await;
    }

    pub fn sse_emit(&self, data: &str) -> usize {
        let frame = Bytes::from(format!("data: {data}\n\n"));
        let unwritten = &self.shared.unwritten;
        let mut sent = 0;
        self.shared.streams.send_if_modified(|open| {
            open.retain(|stream| {
                stream
                    .frames
                    .unbounded_send((frame.clone(), Unwritten::new(unwritten)))
                    .is_ok()
            });
            sent = open.len();
            false
        });
        sent
    }

    pub fn sse_close(&self) {
        self.shared.streams.send_if_modified(|open| {
            open.clear();
            false
        });
    }

    pub(crate) fn sse_hold(&self) {
        self.shared.holding.store(true, Ordering::Relaxed);
    }

    pub async fn flush(&self) {
        let mut unwritten = self.shared.unwritten.subscribe();
        let _ = unwritten.wait_for(|count| *count == 0).await;
    }
}

pub(crate) struct Exchange {
    pub(crate) record: HttpRecord,
    query: Vec<(String, String)>,
    credentials: Credentials,
    reply: oneshot::Sender<(Response, Unwritten)>,
    unwritten: Arc<watch::Sender<usize>>,
}

impl Exchange {
    pub(crate) fn check(&self, expect: &ExpectHttp) -> Result<(), String> {
        let record = &self.record;
        let query = expect.query.iter().all(|(name, value)| {
            self.query
                .iter()
                .any(|(got_name, got_value)| got_name == name && got_value == value)
        });
        let headers = expect
            .headers
            .iter()
            .all(|(name, value)| record.headers.get(&name.to_ascii_lowercase()) == Some(value));
        let body = expect
            .body
            .as_ref()
            .is_none_or(|pattern| json_subset(pattern, &record.body));
        let (auth, credentials) = match &expect.auth {
            HttpAuth::None(_) => (
                matches!(self.credentials, Credentials::None),
                self.credentials.describe(None),
            ),
            HttpAuth::Basic {
                basic_user,
                password_env,
            } => match std::env::var(password_env) {
                Ok(password) => (
                    self.credentials.are(basic_user, &password),
                    self.credentials.describe(Some(&password)),
                ),
                Err(_) => (
                    false,
                    format!(
                        "{}, and {password_env} is not set for the fake",
                        self.credentials.describe(None)
                    ),
                ),
            },
        };
        if record.method == expect.method
            && record.path == expect.path
            && query
            && headers
            && body
            && auth
        {
            return Ok(());
        }
        let record = serde_json::to_string(record).unwrap_or_else(|e| e.to_string());
        Err(format!("{record} with {credentials}"))
    }

    pub(crate) fn respond(self, status: u16, body: Option<&str>) -> Result<(), String> {
        let status = StatusCode::from_u16(status).map_err(|e| format!("status {status}: {e}"))?;
        let response = match body {
            Some(body) => (
                status,
                [(CONTENT_TYPE, "application/json")],
                body.to_owned(),
            )
                .into_response(),
            None => status.into_response(),
        };
        let _ = self.reply.send((response, Unwritten::new(&self.unwritten)));
        Ok(())
    }
}

enum Credentials {
    None,
    Basic { user: String, password: String },
    Unreadable,
}

impl Credentials {
    fn from_headers(headers: &HeaderMap) -> Credentials {
        let Some(value) = headers.get(AUTHORIZATION) else {
            return Credentials::None;
        };
        value
            .to_str()
            .ok()
            .and_then(|value| value.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("basic"))
            .and_then(|(_, token)| {
                base64::engine::general_purpose::STANDARD
                    .decode(token.trim())
                    .ok()
            })
            .and_then(|pair| String::from_utf8(pair).ok())
            .and_then(|pair| {
                pair.split_once(':')
                    .map(|(user, password)| Credentials::Basic {
                        user: user.to_owned(),
                        password: password.to_owned(),
                    })
            })
            .unwrap_or(Credentials::Unreadable)
    }

    fn are(&self, want_user: &str, want_password: &str) -> bool {
        matches!(self, Credentials::Basic { user, password } if user == want_user && password == want_password)
    }

    fn describe(&self, expected: Option<&str>) -> String {
        match self {
            Credentials::None => "no credentials".to_owned(),
            Credentials::Unreadable => "unreadable credentials".to_owned(),
            Credentials::Basic { user, password } => match expected {
                Some(expected) if expected == password => {
                    format!("Basic credentials for {user:?} with the expected password")
                }
                Some(_) => format!("Basic credentials for {user:?} with another password"),
                None => format!("Basic credentials for {user:?}"),
            },
        }
    }
}

async fn handle(
    State(shared): State<Arc<Shared>>,
    ConnectInfo(batch): ConnectInfo<FlushBatch>,
    request: Request,
) -> Response {
    let (parts, body) = request.into_parts();
    let bytes = match axum::body::to_bytes(body, usize::MAX).await {
        Ok(bytes) => bytes,
        Err(error) => {
            return (StatusCode::BAD_REQUEST, format!("fake-harness: {error}")).into_response();
        }
    };
    let record = HttpRecord {
        method: parts.method.to_string(),
        path: parts.uri.path().to_owned(),
        query: parts.uri.query().unwrap_or_default().to_owned(),
        headers: recorded_headers(&parts.headers),
        body: body_value(&bytes),
    };
    (shared.log)(record.clone());

    let credentials = Credentials::from_headers(&parts.headers);
    let required = shared
        .required
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if let Some((user, password)) = required
        && !credentials.are(&user, &password)
    {
        return (
            StatusCode::UNAUTHORIZED,
            [(WWW_AUTHENTICATE, "Basic realm=\"opencode\"")],
        )
            .into_response();
    }

    if parts.method == Method::GET && accepts_events(&parts.headers) {
        if shared.holding.load(Ordering::Relaxed) {
            return std::future::pending().await;
        }
        let (frames, frames_rx) = stream::unbounded();
        shared.streams.send_modify(|open| {
            open.push(EventStream {
                path: record.path,
                frames,
            });
        });
        let body = Body::from_stream(frames_rx.map(move |(frame, token)| {
            batch.consumed(token);
            Ok::<_, Infallible>(frame)
        }));
        return ([(CONTENT_TYPE, EVENT_STREAM)], body).into_response();
    }

    let query = Query::<Vec<(String, String)>>::try_from_uri(&parts.uri)
        .map(|Query(pairs)| pairs)
        .unwrap_or_default();
    let (reply, answer) = oneshot::channel();
    let exchange = Exchange {
        record,
        query,
        credentials,
        reply,
        unwritten: shared.unwritten.clone(),
    };
    if shared.queue.send(exchange).is_err() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    match answer.await {
        Ok((response, token)) => {
            if parts.method == Method::HEAD
                || (parts.method == Method::CONNECT && response.status().is_success())
                || response.status() == StatusCode::NO_CONTENT
                || response.status() == StatusCode::NOT_MODIFIED
                || response.status().is_informational()
            {
                batch.consumed(token);
                return response;
            }
            let (parts, body) = response.into_parts();
            let body = futures::stream::unfold(
                (body.into_data_stream(), Some(token), batch),
                |(mut body, mut token, batch)| async move {
                    match body.next().await {
                        Some(bytes) => Some((bytes, (body, token, batch))),
                        None => {
                            if let Some(token) = token.take() {
                                batch.consumed(token);
                            }
                            None
                        }
                    }
                },
            );
            Response::from_parts(parts, Body::from_stream(body))
        }
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "fake-harness: the scenario never answered this request",
        )
            .into_response(),
    }
}

fn accepts_events(headers: &HeaderMap) -> bool {
    headers.get_all(ACCEPT).iter().any(|value| {
        value
            .to_str()
            .is_ok_and(|value| value.contains(EVENT_STREAM))
    })
}

fn recorded_headers(headers: &HeaderMap) -> BTreeMap<String, String> {
    let mut recorded: BTreeMap<String, String> = BTreeMap::new();
    for (name, value) in headers {
        if name == AUTHORIZATION {
            continue;
        }
        let value = String::from_utf8_lossy(value.as_bytes());
        recorded
            .entry(name.as_str().to_owned())
            .and_modify(|joined| {
                joined.push_str(", ");
                joined.push_str(&value);
            })
            .or_insert_with(|| value.into_owned());
    }
    recorded
}

fn body_value(bytes: &[u8]) -> Value {
    if bytes.is_empty() {
        return Value::Null;
    }
    serde_json::from_slice(bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(bytes).into_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn port_comes_from_either_spelling() {
        assert_eq!(port_arg(&args(&["serve", "--port=4101"])), Ok(4101));
        assert_eq!(
            port_arg(&args(&["serve", "--port", "4102", "-x"])),
            Ok(4102)
        );
        assert_eq!(port_arg(&args(&["serve", "--hostname=127.0.0.1"])), Ok(0));
        assert_eq!(port_arg(&args(&["--port=http"])), Err("http".to_owned()));
        assert_eq!(port_arg(&args(&["--port"])), Err("nothing".to_owned()));
    }

    async fn suppressed_body_keeps_its_head_pending(method: Method) {
        use futures::FutureExt as _;
        use tokio::io::AsyncWriteExt as _;

        let mut server = FakeHttp::new(|_| {});
        let batch = FlushBatch::default();
        let request = Request::builder()
            .method(method.clone())
            .uri("/head")
            .body(Body::empty())
            .expect("request");
        let task = tokio::spawn(handle(
            State(server.shared.clone()),
            ConnectInfo(batch.clone()),
            request,
        ));
        server
            .next_request()
            .await
            .respond(200, Some(r#"{"answer":"unused body"}"#))
            .expect("answer");
        let response = task.await.expect("handler");
        assert_eq!(response.status(), StatusCode::OK);
        drop(response);
        assert_eq!(
            *server.shared.unwritten.borrow(),
            1,
            "{method} released the head before flushing"
        );
        assert!(
            server.flush().now_or_never().is_none(),
            "{method} exit would run too early"
        );

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("listener");
        let (client, accepted) = tokio::join!(
            TcpStream::connect(listener.local_addr().expect("addr")),
            listener.accept()
        );
        let _client = client.expect("client");
        let mut socket = FlushSocket {
            socket: accepted.expect("accepted").0,
            batch,
        };
        socket
            .write_all(b"HTTP/1.1 200 OK\r\n\r\n")
            .await
            .expect("head write");
        socket.flush().await.expect("head flush");
        assert_eq!(*server.shared.unwritten.borrow(), 0);
        assert!(
            server.flush().now_or_never().is_some(),
            "{method} head did not finish flushing"
        );
    }

    #[tokio::test]
    async fn a_head_response_keeps_exit_waiting_for_its_socket_flush() {
        suppressed_body_keeps_its_head_pending(Method::HEAD).await;
    }

    #[tokio::test]
    async fn a_successful_connect_keeps_exit_waiting_for_its_socket_flush() {
        suppressed_body_keeps_its_head_pending(Method::CONNECT).await;
    }

    #[tokio::test]
    async fn a_rejected_connect_flushes_its_error_body_normally() {
        let mut server = FakeHttp::new(|_| {});
        let batch = FlushBatch::default();
        let request = Request::builder()
            .method(Method::CONNECT)
            .uri("/head")
            .body(Body::empty())
            .expect("request");
        let task = tokio::spawn(handle(
            State(server.shared.clone()),
            ConnectInfo(batch.clone()),
            request,
        ));
        let error = r#"{"error":"refused"}"#;
        server
            .next_request()
            .await
            .respond(400, Some(error))
            .expect("answer");
        let response = task.await.expect("handler");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(
            batch.0.lock().expect("batch").is_empty(),
            "the body was marked suppressed"
        );
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body");
        assert_eq!(body, error);
        assert_eq!(
            *server.shared.unwritten.borrow(),
            1,
            "EOF alone released the answer"
        );
        assert_eq!(batch.0.lock().expect("batch").len(), 1);
        batch.flushed();
        assert_eq!(*server.shared.unwritten.borrow(), 0);
    }
}
