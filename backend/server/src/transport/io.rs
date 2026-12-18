use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};

use axum::extract::connect_info::Connected;
use axum::serve::{IncomingStream, Listener};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::OwnedSemaphorePermit;
use tokio::time::Instant;

#[derive(Clone, Debug)]
pub(crate) struct Progress(Arc<Mutex<Writes>>);

#[derive(Debug)]
struct Writes {
    last: Instant,
    blocked_since: Option<Instant>,
}

impl Progress {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(Writes {
            last: Instant::now(),
            blocked_since: None,
        })))
    }

    pub(crate) fn last_write(&self) -> Instant {
        self.writes().last
    }

    pub(crate) fn blocked_since(&self) -> Option<Instant> {
        self.writes().blocked_since
    }

    fn writes(&self) -> MutexGuard<'_, Writes> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn written(&self, result: &Poll<io::Result<usize>>) {
        match result {
            Poll::Ready(Ok(bytes)) if *bytes > 0 => {
                let mut writes = self.writes();
                writes.last = Instant::now();
                writes.blocked_since = None;
            }
            Poll::Pending => {
                self.writes().blocked_since.get_or_insert_with(Instant::now);
            }
            Poll::Ready(_) => {}
        }
    }
}

pub(crate) struct Metered<S> {
    stream: S,
    progress: Progress,
    _permit: Option<OwnedSemaphorePermit>,
}

impl<S> Metered<S> {
    fn new(stream: S) -> Self {
        Self {
            stream,
            progress: Progress::new(),
            _permit: None,
        }
    }

    pub(crate) fn tcp(stream: S, permit: OwnedSemaphorePermit) -> (Self, Progress) {
        let mut metered = Self::new(stream);
        metered._permit = Some(permit);
        let progress = metered.progress.clone();
        (metered, progress)
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Metered<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Metered<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.stream).poll_write(cx, buf);
        self.progress.written(&result);
        result
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.stream).poll_write_vectored(cx, bufs);
        self.progress.written(&result);
        result
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

pub(crate) struct MeteredListener<L>(pub(crate) L);

impl<L: Listener> Listener for MeteredListener<L> {
    type Io = Metered<L::Io>;
    type Addr = L::Addr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let (stream, addr) = self.0.accept().await;
        (Metered::new(stream), addr)
    }

    fn local_addr(&self) -> io::Result<Self::Addr> {
        self.0.local_addr()
    }
}

impl<L: Listener> Connected<IncomingStream<'_, MeteredListener<L>>> for Progress {
    fn connect_info(stream: IncomingStream<'_, MeteredListener<L>>) -> Self {
        stream.io().progress.clone()
    }
}
