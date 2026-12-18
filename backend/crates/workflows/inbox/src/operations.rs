use std::future::Future;
use std::sync::Mutex;

use futures::FutureExt;
use futures::future::BoxFuture;
use tokio::sync::oneshot;
use tokio::task::JoinSet;

use minicode_forges::stopped;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::lock;

pub(crate) struct Operations {
    state: Mutex<State>,
}

struct State {
    closed: bool,
    tasks: JoinSet<()>,
}

impl Operations {
    pub(crate) fn new() -> Operations {
        Operations {
            state: Mutex::new(State {
                closed: false,
                tasks: JoinSet::new(),
            }),
        }
    }

    pub(crate) fn spawn<T, F>(
        &self,
        work: F,
    ) -> Result<BoxFuture<'static, Result<T, BackendError>>, BackendError>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, BackendError>> + Send + 'static,
    {
        let mut state = lock(&self.state);
        if state.closed {
            return Err(stopped());
        }
        while state.tasks.try_join_next().is_some() {}
        let (reply, answer) = oneshot::channel();
        state.tasks.spawn(async move {
            let _ = reply.send(work.await);
        });
        Ok(async move {
            answer.await.unwrap_or_else(|_| {
                Err(BackendError::new(
                    ErrorCode::Internal,
                    "an inbox task ended without an answer",
                ))
            })
        }
        .boxed())
    }

    pub(crate) async fn run<T, F>(&self, work: F) -> Result<T, BackendError>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, BackendError>> + Send + 'static,
    {
        self.spawn(work)?.await
    }

    pub(crate) fn close(&self) -> JoinSet<()> {
        let mut state = lock(&self.state);
        state.closed = true;
        std::mem::take(&mut state.tasks)
    }
}

pub(crate) async fn drain(mut tasks: JoinSet<()>) {
    while let Some(joined) = tasks.join_next().await {
        if let Err(error) = joined {
            tracing::error!(
                error_kind = if error.is_panic() {
                    "join.panic"
                } else {
                    "join.cancelled"
                },
                event = "inbox.operation",
                subsystem = "inbox",
                outcome = "error",
                "an inbox task failed: {error}"
            );
        }
    }
}
