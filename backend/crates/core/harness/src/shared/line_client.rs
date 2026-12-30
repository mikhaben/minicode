use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot, watch};

use minicode_kernel::LimitExceeded;

type Answer<T> = oneshot::Sender<Result<T, CallError>>;

pub const RPC_WRITE_QUEUE: usize = 256;

pub const RPC_WRITE_TIMEOUT: Duration = Duration::from_secs(15);

pub trait Framing: Send + Sync + 'static {
    type Reply: Send + 'static;

    fn response(&self, frame: Value) -> Result<Option<(u64, Self::Reply)>, Value>;
}

pub struct WriteOnly;

impl Framing for WriteOnly {
    type Reply = ();

    fn response(&self, frame: Value) -> Result<Option<(u64, ())>, Value> {
        Err(frame)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CallError {
    #[error("the process closed its output")]
    Closed,
    #[error("stdin write did not finish within {} ms", millis(RPC_WRITE_TIMEOUT))]
    Stalled,
    #[error("stdin is closed")]
    Broken,
    #[error("{0}")]
    QueueFull(LimitExceeded),
    #[error("{0}")]
    LimitExceeded(LimitExceeded),
}

pub struct LineClient<F: Framing> {
    inner: Arc<Inner<F>>,
}

impl<F: Framing> Clone for LineClient<F> {
    fn clone(&self) -> Self {
        LineClient {
            inner: Arc::clone(&self.inner),
        }
    }
}

struct Inner<F: Framing> {
    framing: F,
    label: &'static str,
    next_id: AtomicU64,
    state: Arc<Mutex<State<F::Reply>>>,
    writes: mpsc::UnboundedSender<Line>,
    failure_tx: watch::Sender<Option<CallError>>,
    failure: watch::Receiver<Option<CallError>>,
}

struct State<R> {
    closed: bool,
    write_failure: Option<CallError>,
    queued: usize,
    calls: HashMap<u64, Answer<R>>,
}

struct Line {
    bytes: Vec<u8>,
    call: Option<u64>,
    written: Option<Answer<()>>,
}

impl<F: Framing> LineClient<F> {
    pub fn start<W>(stdin: W, framing: F, label: &'static str) -> Self
    where
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let state = Arc::new(Mutex::new(State {
            closed: false,
            write_failure: None,
            queued: 0,
            calls: HashMap::new(),
        }));
        let (writes, lines) = mpsc::unbounded_channel();
        let (failure_tx, failure) = watch::channel(None);
        tokio::spawn(write_loop(
            stdin,
            lines,
            Arc::clone(&state),
            failure_tx.clone(),
            label,
        ));
        LineClient {
            inner: Arc::new(Inner {
                framing,
                label,
                next_id: AtomicU64::new(1),
                state,
                writes,
                failure_tx,
                failure,
            }),
        }
    }

    pub fn call(
        &self,
        build: impl FnOnce(u64) -> Value,
    ) -> Result<PendingCall<F::Reply>, CallError> {
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.enqueue(&build(id), Some((id, tx)), None)?;
        Ok(PendingCall {
            id,
            reply: rx,
            state: Arc::clone(&self.inner.state),
        })
    }

    pub fn send(&self, frame: &Value) -> Result<(), CallError> {
        self.enqueue(frame, None, None)
    }

    pub fn write(&self, frame: &Value) -> Result<Written, CallError> {
        let (tx, rx) = oneshot::channel();
        self.enqueue(frame, None, Some(tx))?;
        Ok(Written(rx))
    }

    pub fn route(&self, frame: Value) -> Option<Value> {
        let label = self.inner.label;
        match self.inner.framing.response(frame) {
            Err(frame) => Some(frame),
            Ok(None) => {
                tracing::debug!(label, "skipped a response that names no request");
                None
            }
            Ok(Some((id, reply))) => {
                let waiting = lock(&self.inner.state).calls.remove(&id);
                match waiting {
                    Some(tx) => {
                        let _ = tx.send(Ok(reply));
                    }
                    None => tracing::debug!(label, id, "ignored a response nobody waits for"),
                }
                None
            }
        }
    }

    pub fn close(&self) {
        let mut state = lock(&self.inner.state);
        state.closed = true;
        state.calls.clear();
    }

    pub async fn failure(&self) -> CallError {
        let mut failure = self.inner.failure.clone();
        let error = failure
            .wait_for(Option::is_some)
            .await
            .ok()
            .and_then(|value| value.clone());
        match error {
            Some(error) => error,
            None => std::future::pending().await,
        }
    }

    pub fn fail(&self, error: CallError) {
        let mut state = lock(&self.inner.state);
        state.closed = true;
        for (_, call) in state.calls.drain() {
            let _ = call.send(Err(error.clone()));
        }
    }

    pub fn fail_write(&self, error: CallError) {
        let mut state = lock(&self.inner.state);
        if state.write_failure.is_none() {
            state.write_failure = Some(error.clone());
        }
        state.closed = true;
        for (_, call) in state.calls.drain() {
            let _ = call.send(Err(error.clone()));
        }
        drop(state);
        self.inner.failure_tx.send_if_modified(|current| {
            if current.is_some() {
                false
            } else {
                *current = Some(error);
                true
            }
        });
    }

    #[cfg(test)]
    pub(crate) fn pending_calls(&self) -> usize {
        lock(&self.inner.state).calls.len()
    }

    pub fn is_closed(&self) -> bool {
        let state = lock(&self.inner.state);
        state.closed || state.write_failure.is_some()
    }

    fn enqueue(
        &self,
        frame: &Value,
        call: Option<(u64, Answer<F::Reply>)>,
        written: Option<Answer<()>>,
    ) -> Result<(), CallError> {
        let mut bytes = frame.to_string().into_bytes();
        bytes.push(b'\n');
        let mut state = lock(&self.inner.state);
        if let Some(failure) = &state.write_failure {
            return Err(failure.clone());
        }
        if state.closed {
            return Err(CallError::Closed);
        }
        if state.queued >= RPC_WRITE_QUEUE {
            return Err(CallError::QueueFull(LimitExceeded {
                name: "rpc_write_queue",
                limit: RPC_WRITE_QUEUE as u64,
                actual: state.queued as u64 + 1,
            }));
        }
        let line = Line {
            bytes,
            call: call.as_ref().map(|(id, _)| *id),
            written,
        };
        if self.inner.writes.send(line).is_err() {
            return Err(CallError::Closed);
        }
        state.queued += 1;
        if let Some((id, tx)) = call {
            state.calls.insert(id, tx);
        }
        Ok(())
    }
}

pub struct PendingCall<R> {
    id: u64,
    reply: oneshot::Receiver<Result<R, CallError>>,
    state: Arc<Mutex<State<R>>>,
}

impl<R> Future for PendingCall<R> {
    type Output = Result<R, CallError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match Pin::new(&mut self.reply).poll(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(reply)) => Poll::Ready(reply),
            Poll::Ready(Err(_)) => Poll::Ready(Err(CallError::Closed)),
        }
    }
}

impl<R> Drop for PendingCall<R> {
    fn drop(&mut self) {
        lock(&self.state).calls.remove(&self.id);
    }
}

pub struct Written(oneshot::Receiver<Result<(), CallError>>);

impl Future for Written {
    type Output = Result<(), CallError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match Pin::new(&mut self.0).poll(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(written)) => Poll::Ready(written),
            Poll::Ready(Err(_)) => Poll::Ready(Err(CallError::Closed)),
        }
    }
}

async fn write_loop<W: AsyncWrite + Unpin, R>(
    mut stdin: W,
    mut lines: mpsc::UnboundedReceiver<Line>,
    state: Arc<Mutex<State<R>>>,
    failure_tx: watch::Sender<Option<CallError>>,
    label: &'static str,
) {
    while let Some(line) = lines.recv().await {
        let write = async {
            stdin.write_all(&line.bytes).await?;
            stdin.flush().await
        };
        let failure = match tokio::time::timeout(RPC_WRITE_TIMEOUT, write).await {
            Ok(Ok(())) => {
                let mut state = lock(&state);
                state.queued = state.queued.saturating_sub(1);
                if let Some(written) = line.written {
                    let _ = written.send(Ok(()));
                }
                continue;
            }
            Ok(Err(error)) => {
                tracing::debug!(label, %error, "stdin write failed");
                CallError::Broken
            }
            Err(_) => {
                tracing::debug!(
                    label,
                    limit_ms = millis(RPC_WRITE_TIMEOUT),
                    "stdin write stalled"
                );
                CallError::Stalled
            }
        };
        let mut state = lock(&state);
        state.write_failure = Some(failure.clone());
        state.queued = 0;
        lines.close();
        let unsent = std::iter::once(line).chain(std::iter::from_fn(|| lines.try_recv().ok()));
        for line in unsent {
            if let Some(tx) = line.call.and_then(|id| state.calls.remove(&id)) {
                let _ = tx.send(Err(failure.clone()));
            }
            if let Some(written) = line.written {
                let _ = written.send(Err(failure.clone()));
            }
        }
        for (_, call) in state.calls.drain() {
            let _ = call.send(Err(failure.clone()));
        }
        failure_tx.send_replace(Some(failure));
        return;
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn lock<R>(state: &Mutex<State<R>>) -> MutexGuard<'_, State<R>> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}
