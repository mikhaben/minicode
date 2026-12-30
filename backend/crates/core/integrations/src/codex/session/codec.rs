use super::*;

pub(super) struct CodexCodec {
    pub(super) failure: Option<HarnessError>,
    pub(super) shared: Arc<Shared>,
    pub(super) copy: Option<Copy>,
    pub(super) incoming: mpsc::Receiver<Incoming>,
    pub(super) incoming_open: bool,
    pub(super) exit: watch::Sender<Option<ExitReceipt>>,
}

pub(super) enum Input {
    Failed(RpcError),
    Wake,
    Tick,
    Notification(String, Value),
    Request(RpcId, String, Value),
    Response(u64, Result<Value, RpcError>),
}

impl CodexCodec {
    pub(super) fn new(
        shared: Arc<Shared>,
        stdout: ChildStdout,
        pipe: DuplexStream,
        incoming: mpsc::Receiver<Incoming>,
        exit: watch::Sender<Option<ExitReceipt>>,
    ) -> CodexCodec {
        let copy = async move {
            let (mut stdout, mut pipe) = (stdout, pipe);
            let _ = tokio::io::copy(&mut stdout, &mut pipe).await;
        };
        CodexCodec {
            failure: None,
            shared,
            copy: Some(Box::pin(copy)),
            incoming,
            incoming_open: true,
            exit,
        }
    }
}

pub(super) async fn copied(copy: &mut Option<Copy>) {
    match copy {
        Some(copy) => copy.await,
        None => std::future::pending().await,
    }
}

impl Codec for CodexCodec {
    type Input = Input;

    fn writer_failure(
        &self,
    ) -> Pin<Box<dyn Future<Output = minicode_harness::shared::line_client::CallError> + Send>>
    {
        let rpc = self.shared.rpc.clone();
        Box::pin(async move { rpc.failure().await })
    }

    fn failed(&mut self, error: HarnessError) {
        self.failure = Some(error);
    }

    async fn next(&mut self) -> Option<Input> {
        loop {
            if self.copy.is_none() && !self.incoming_open {
                return None;
            }
            let deadline = self.shared.core().deadline();
            tokio::select! {
                biased;
                () = self.shared.wake.notified() => return Some(Input::Wake),
                () = sleep_until(deadline) => return Some(Input::Tick),
                message = self.incoming.recv(), if self.incoming_open => match message {
                    Some(Incoming::Notification { method, params }) => {
                        return Some(Input::Notification(method, params));
                    }
                    Some(Incoming::Request { id, method, params }) => {
                        return Some(Input::Request(id, method, params));
                    }
                    Some(Incoming::Closed { .. }) | None => self.incoming_open = false,
                    Some(Incoming::Failed { error }) => return Some(Input::Failed(error)),
                    Some(Incoming::Response { id, result }) => return Some(Input::Response(id,result)),
                },
                () = copied(&mut self.copy), if self.copy.is_some() => self.copy = None,
            }
        }
    }

    async fn handle(&mut self, input: Input, out: &mut Outlet<'_>) -> bool {
        let shared = &self.shared;
        let mut fx = Effects::default();
        match input {
            Input::Failed(error) => {
                self.failed(match error {
                    RpcError::LimitExceeded(limit) => HarnessError::LimitExceeded(limit),
                    other => HarnessError::Protocol {
                        message: other.to_string(),
                    },
                });
                return false;
            }
            Input::Wake => shared.core().wake(&mut fx),
            Input::Response(id, result) => shared.core().input_reply(id, result, &mut fx),
            Input::Tick => shared.core().tick(Instant::now(), &mut fx),
            Input::Notification(method, params) => match (&shared.gates, method.as_str()) {
                (Some(gates), "turn/diff/updated") => gates.turn_diff(&params),
                (gates, _) => {
                    if method == "account/rateLimits/updated"
                        && let Some(usage) = &shared.usage
                    {
                        usage.observer.observe(&params);
                    }
                    if let Some(gates) = gates
                        && matches!(method.as_str(), "turn/completed" | "turn/aborted")
                    {
                        gates.turn_ended(&params);
                    }
                    shared.core().notification(&method, params, &mut fx);
                }
            },
            Input::Request(id, method, params) => {
                shared.core().request(id, &method, params, &mut fx);
            }
        }
        shared.progress.notify_waiters();
        let failure = shared.core().failure.take();
        if let Some(error) = failure {
            self.failed(error);
            return false;
        }
        if let Some((seq, thread, turn)) = fx.root_interrupt.take() {
            tokio::spawn(interrupt_root(Arc::clone(shared), seq, thread, turn));
        }
        let pending = std::mem::take(&mut fx.out);
        let _ = shared.run_writes(fx);
        let outbox = shared.core().take_outbox();
        let mut going = true;
        for item in outbox.into_iter().map(Out::Signal).chain(pending) {
            match item {
                Out::Signal(signal) => going &= out.send([signal]).await,
                Out::Image(job) if going => match save_image(shared, job).await {
                    Some(ready) => going &= out.send(ready).await,
                    None => going = false,
                },
                Out::Image(_) => {}
            }
        }
        going
    }

    fn reaping(&mut self) {
        self.copy = None;
        self.shared.rpc.close();
    }

    fn exited(&mut self, exit: ExitInfo, stopped: bool, tail: &Tail) -> Option<Vec<HarnessSignal>> {
        let message = exit_message("Codex app-server", exit, tail);
        let out = {
            let mut core = self.shared.core();
            let outcome = TurnOutcome::after_exit(self.failure.take(), stopped, message);
            let mut fx = Effects::default();
            core.exited(outcome, &mut fx);
            let mut out = core.take_outbox();
            out.extend(fx.out.into_iter().filter_map(|out| match out {
                Out::Signal(signal) => Some(signal),
                Out::Image(_) => None,
            }));
            out
        };
        *self
            .shared
            .last_output
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = tail.text();
        self.exit.send_replace(Some(exit.into()));
        self.shared.progress.notify_waiters();
        Some(out)
    }
}

pub(super) async fn save_image(shared: &Arc<Shared>, job: ImageJob) -> Option<Vec<HarnessSignal>> {
    let Some((sink, session)) = shared.media.clone() else {
        let reason = "this session has no place to save generated images";
        return Some(shared.core().image_failed(&job, reason));
    };
    let saving: JoinHandle<Result<SavedImage, String>> = {
        let (sink, session, data, name) = (
            Arc::clone(&sink),
            session.clone(),
            job.data.clone(),
            job.name.clone(),
        );
        tokio::spawn(async move { sink.save_image(&session, &data, &name).await })
    };
    let mut saving = saving;
    let saved = tokio::select! {
        biased;
        () = shared.stop.cancelled() => {
            tokio::spawn(async move {
                if let Ok(Ok(saved)) = saving.await {
                    sink.discard(&session, &[saved.blob_id]).await;
                }
            });
            return None;
        }
        joined = &mut saving => joined.unwrap_or_else(|error| Err(error.to_string())),
    };
    match saved {
        Ok(saved) => {
            let shown = shared.core().image_saved(job, &saved);
            if shown.is_none() {
                sink.discard(&session, &[saved.blob_id]).await;
            }
            Some(shown.unwrap_or_default())
        }
        Err(reason) => Some(shared.core().image_failed(&job, &reason)),
    }
}
