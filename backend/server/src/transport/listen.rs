use std::collections::VecDeque;
use std::io;
use std::net::Ipv4Addr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream, UnixListener, UnixStream};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use super::io::{Metered, Progress};

use minicode_kernel::{LimitExceeded, LogCause};
use minicode_platform::fs::peer_uid;

#[derive(Debug, thiserror::Error)]
pub enum BindError {
    #[error(
        "the socket path {path} is too long: {limit} (bytes with the terminating NUL)",
        path = path.display()
    )]
    PathTooLong { path: PathBuf, limit: LimitExceeded },
    #[error("cannot listen on {path}: {source}", path = path.display())]
    Io { path: PathBuf, source: io::Error },
}

impl LogCause for BindError {
    fn cause(&self) -> std::borrow::Cow<'static, str> {
        match self {
            BindError::PathTooLong { limit, .. } => limit.cause(),
            BindError::Io { source, .. } => source.cause(),
        }
    }
}

pub fn bind_socket(path: &Path) -> Result<UnixListener, BindError> {
    check_socket_path(path)?;
    let io_error = |source| BindError::Io {
        path: path.to_owned(),
        source,
    };
    let listener = UnixListener::bind(path).map_err(io_error)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(io_error)?;
    Ok(listener)
}

pub fn check_socket_path(path: &Path) -> Result<(), BindError> {
    let limit = socket_path_limit();
    let actual = path.as_os_str().len() + 1;
    if actual > limit {
        return Err(BindError::PathTooLong {
            path: path.to_owned(),
            limit: LimitExceeded {
                name: "socket_path_bytes",
                limit: limit as u64,
                actual: actual as u64,
            },
        });
    }
    Ok(())
}

pub async fn bind_loopback(port: u16) -> io::Result<TcpListener> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await
}

pub const HTTP_DRAIN: Duration = super::connection::BYE_TIMEOUT;

const HTTP_BODY_DEADLINE: Duration = Duration::from_secs(12);

struct DeadlineBody {
    body: hyper::body::Incoming,
    deadline: Pin<Box<tokio::time::Sleep>>,
    expired: CancellationToken,
}

impl hyper::body::Body for DeadlineBody {
    type Data = hyper::body::Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<hyper::body::Frame<Self::Data>, Self::Error>>> {
        if self.deadline.as_mut().poll(cx).is_ready() {
            self.expired.cancel();
            return Poll::Ready(Some(Err(axum::Error::new(io::Error::from(
                io::ErrorKind::TimedOut,
            )))));
        }
        Pin::new(&mut self.body)
            .poll_frame(cx)
            .map(|frame| frame.map(|result| result.map_err(axum::Error::new)))
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> hyper::body::SizeHint {
        self.body.size_hint()
    }
}

const PRE_UPGRADE_SLOTS: usize = 64;

const WRITE_STALL_DEADLINE: Duration = Duration::from_secs(30);

const EVICTION_RELEASE: Duration = Duration::from_secs(1);

#[derive(Default)]
struct PreUpgrade {
    connections: Mutex<VecDeque<(u64, CancellationToken)>>,
}

impl PreUpgrade {
    fn add(&self, id: u64, expired: CancellationToken) {
        self.held().push_back((id, expired));
    }

    fn remove(&self, id: u64) {
        self.held().retain(|(held, _)| *held != id);
    }

    fn evict_when_full(&self) -> bool {
        let mut held = self.held();
        if held.len() < PRE_UPGRADE_SLOTS {
            return false;
        }
        if let Some((_, expired)) = held.pop_front() {
            expired.cancel();
        }
        true
    }

    fn held(&self) -> std::sync::MutexGuard<'_, VecDeque<(u64, CancellationToken)>> {
        self.connections
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

struct Member {
    pool: Arc<PreUpgrade>,
    id: u64,
}

impl Drop for Member {
    fn drop(&mut self) {
        self.pool.remove(self.id);
    }
}

async fn write_stalled(progress: &Progress) {
    loop {
        let now = tokio::time::Instant::now();
        let due = progress.blocked_since().unwrap_or(now) + WRITE_STALL_DEADLINE;
        if due <= now {
            return;
        }
        tokio::time::sleep_until(due).await;
    }
}

const SECURE_DEADLINE: Duration = super::connection::BYE_TIMEOUT;

pub(super) trait Incoming: Send {
    fn next(&mut self) -> impl Future<Output = io::Result<TcpStream>> + Send;
}

impl Incoming for TcpListener {
    async fn next(&mut self) -> io::Result<TcpStream> {
        self.accept().await.map(|(stream, _)| stream)
    }
}

pub async fn serve_tcp(
    mut listener: TcpListener,
    router: axum::Router,
    cap: usize,
    shutdown: CancellationToken,
) -> io::Result<()> {
    let plain = |stream| std::future::ready(Ok::<Metered<TcpStream>, io::Error>(stream));
    let connections = accept(&mut listener, router, cap, shutdown, plain).await;
    drain(connections).await;
    Ok(())
}

pub(super) async fn accept<L, F, Secured, S>(
    listener: &mut L,
    router: axum::Router,
    cap: usize,
    shutdown: CancellationToken,
    secure: F,
) -> tokio::task::JoinSet<()>
where
    L: Incoming,
    F: Fn(Metered<TcpStream>) -> Secured,
    Secured: Future<Output = io::Result<S>> + Send + 'static,
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    use axum::extract::ConnectInfo;
    use hyper_util::rt::{TokioIo, TokioTimer};
    use hyper_util::service::TowerToHyperService;
    let slots = Arc::new(Semaphore::new(cap));
    let pre_upgrade = Arc::new(PreUpgrade::default());
    let mut next_connection = 0;
    let mut connections = tokio::task::JoinSet::new();
    let mut warned = None;
    let mut warned_pre_upgrade = None;
    loop {
        let accepted = tokio::select! {
            biased;
            () = shutdown.cancelled() => break,
            Some(_) = connections.join_next(), if !connections.is_empty() => continue,
            accepted = listener.next() => accepted,
        };
        let stream = match accepted {
            Ok(accepted) => accepted,
            Err(error) => {
                tracing::warn!(event = "listener.accept_failed", outcome = "error", error_kind = ?error.kind());
                tokio::select! {
                    () = shutdown.cancelled() => break,
                    () = tokio::time::sleep(Duration::from_millis(50)) => {},
                }
                continue;
            }
        };
        let evicted = pre_upgrade.evict_when_full();
        if evicted {
            let now = tokio::time::Instant::now();
            if warned_pre_upgrade
                .is_none_or(|last| now.saturating_duration_since(last) >= Duration::from_secs(60))
            {
                tracing::warn!(
                    event = "listener.pre_upgrade_limit",
                    outcome = "limit_exceeded",
                    pre_upgrade_connections = PRE_UPGRADE_SLOTS as u64,
                    asked_for = PRE_UPGRADE_SLOTS as u64 + 1,
                );
                warned_pre_upgrade = Some(now);
            }
        }
        let permit = match slots.clone().try_acquire_owned() {
            Ok(permit) => Some(permit),
            Err(_) if evicted => {
                let released =
                    tokio::time::timeout(EVICTION_RELEASE, slots.clone().acquire_owned());
                tokio::select! {
                    () = shutdown.cancelled() => break,
                    released = released => released.ok().and_then(Result::ok),
                }
            }
            Err(_) => None,
        };
        let Some(permit) = permit else {
            let now = tokio::time::Instant::now();
            if warned
                .is_none_or(|last| now.saturating_duration_since(last) >= Duration::from_secs(60))
            {
                tracing::warn!(
                    event = "listener.limit",
                    outcome = "limit_exceeded",
                    tcp_connections = cap as u64,
                    asked_for = cap as u64 + 1,
                );
                warned = Some(now);
            }
            continue;
        };
        if let Err(error) = stream.set_nodelay(true) {
            tracing::warn!(event = "listener.accept_failed", outcome = "error", error_kind = ?error.kind());
            continue;
        }
        let (io, progress) = Metered::tcp(stream, permit);
        let writes = progress.clone();
        let service =
            TowerToHyperService::new(router.clone().layer(axum::Extension(ConnectInfo(progress))));
        let expired = CancellationToken::new();
        next_connection += 1;
        pre_upgrade.add(next_connection, expired.clone());
        let member = Member {
            pool: Arc::clone(&pre_upgrade),
            id: next_connection,
        };
        let body_expired = expired.clone();
        let service =
            hyper::service::service_fn(move |request: hyper::Request<hyper::body::Incoming>| {
                let request = request.map(|body| {
                    axum::body::Body::new(DeadlineBody {
                        body,
                        deadline: Box::pin(tokio::time::sleep(HTTP_BODY_DEADLINE)),
                        expired: body_expired.clone(),
                    })
                });
                hyper::service::Service::call(&service, request)
            });
        let stopping = shutdown.clone();
        let secured = tokio::time::timeout(SECURE_DEADLINE, secure(io));
        connections.spawn(async move {
            let _member = member;
            let secured = tokio::select! {
                biased;
                secured = secured => secured.unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into())),
                () = stopping.cancelled() => return,
                () = expired.cancelled() => return,
            };
            let io = match secured {
                Ok(io) => io,
                Err(error) => {
                    tracing::debug!(event = "listener.secure_failed", outcome = "error", error_kind = ?error.kind());
                    return;
                }
            };
            let mut builder = hyper::server::conn::http1::Builder::new();
            builder.timer(TokioTimer::new()).header_read_timeout(Duration::from_secs(30));
            let connection = builder.serve_connection(TokioIo::new(io), service).with_upgrades();
            tokio::pin!(connection);
            let mut closing = false;
            loop {
                tokio::select! {
                    () = expired.cancelled() => break,
                    () = write_stalled(&writes) => {
                        tracing::debug!(event = "listener.http_ended", outcome = "error", error_kind = "write_stalled");
                        break;
                    }
                    result = &mut connection => {
                        if let Err(error) = result { tracing::debug!(event = "listener.http_ended", outcome = "error", error_kind = http_error_kind(&error)); }
                        break;
                    }
                    () = stopping.cancelled(), if !closing => {
                        closing = true;
                        connection.as_mut().graceful_shutdown();
                    }
                }
            }
        });
    }
    connections
}

pub(super) async fn drain(mut connections: tokio::task::JoinSet<()>) {
    let drained = tokio::time::timeout(HTTP_DRAIN, async {
        while connections.join_next().await.is_some() {}
    })
    .await;
    if drained.is_err() {
        tracing::warn!(
            event = "listener.drain_aborted",
            outcome = "timeout",
            connections = connections.len() as u64,
            http_drain_ms = HTTP_DRAIN.as_millis() as u64,
        );
        connections.abort_all();
        while connections.join_next().await.is_some() {}
    }
}

fn http_error_kind(error: &hyper::Error) -> &'static str {
    if error.is_timeout() {
        "timeout"
    } else if error.is_incomplete_message() {
        "incomplete_message"
    } else if error.is_parse() {
        "parse"
    } else if error.is_closed() {
        "closed"
    } else if error.is_canceled() {
        "canceled"
    } else {
        "other"
    }
}

fn socket_path_limit() -> usize {
    size_of::<libc::sockaddr_un>() - std::mem::offset_of!(libc::sockaddr_un, sun_path)
}

pub struct PeerChecked {
    listener: UnixListener,
    expected_uid: u32,
}

impl PeerChecked {
    pub fn new(listener: UnixListener, expected_uid: u32) -> PeerChecked {
        PeerChecked {
            listener,
            expected_uid,
        }
    }
}

impl axum::serve::Listener for PeerChecked {
    type Io = UnixStream;
    type Addr = tokio::net::unix::SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            let (stream, addr) = axum::serve::Listener::accept(&mut self.listener).await;
            match peer_uid(&stream) {
                Ok(uid) if uid == self.expected_uid => return (stream, addr),
                Ok(uid) => {
                    tracing::warn!(event = "listener.peer_refused", outcome = "refused", uid)
                }
                Err(error) => tracing::warn!(
                    event = "listener.peer_refused",
                    outcome = "unidentified",
                    error_kind = ?error.kind(),
                ),
            }
        }
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.listener.local_addr()
    }
}
