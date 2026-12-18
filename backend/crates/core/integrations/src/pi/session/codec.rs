use super::*;

pub(super) struct PiCodec {
    pub(super) failure: Option<HarnessError>,
    pub(super) process: Arc<Process>,
    pub(super) stdout: StdoutLines,
    pub(super) ops: mpsc::UnboundedReceiver<Op>,
    pub(super) exit: watch::Sender<Option<ExitReceipt>>,
    pub(super) marks: watch::Sender<Marks>,
    pub(super) session_exit: Arc<watch::Sender<Option<ExitReceipt>>>,
    pub(super) extension: Option<Written>,
    pub(super) checkpoints: Option<Written>,
}

pub(super) enum Input {
    Op(Op),
    Frame(Result<Value, LineError>),
}

impl Codec for PiCodec {
    type Input = Input;

    fn writer_failure(
        &self,
    ) -> Pin<Box<dyn Future<Output = minicode_harness::shared::line_client::CallError> + Send>>
    {
        let rpc = self.process.rpc.clone();
        Box::pin(async move { rpc.failure().await })
    }

    fn failed(&mut self, error: HarnessError) {
        self.failure = Some(error);
    }

    async fn next(&mut self) -> Option<Input> {
        tokio::select! {
            biased;
            item = self.stdout.next() => match item {
                Some(item) => Some(Input::Frame(item)),
                None => {
                    self.process.rpc.close();
                    None
                }
            },
            Some(op) = self.ops.recv() => Some(Input::Op(op)),
        }
    }

    async fn handle(&mut self, input: Input, out: &mut Outlet<'_>) -> bool {
        let process = Arc::clone(&self.process);
        let mut fx = Effects::default();
        match input {
            Input::Op(op) => process.core().op(op, &mut fx),
            Input::Frame(Ok(frame)) if frame.is_object() => {
                if let Some(frame) = process.rpc.route(frame) {
                    process.core().frame(&frame, &mut fx);
                }
            }
            Input::Frame(Ok(Value::String(text))) => out.tail.push(&text),
            Input::Frame(Ok(other)) => out.tail.push(&other.to_string()),
            Input::Frame(Err(LineError::NotJson { preview, .. })) => out.tail.push(&preview),
            Input::Frame(Err(LineError::TooLong { limit, .. })) => {
                self.failed(HarnessError::LimitExceeded(limit));
                return false;
            }
        }
        if let Err(error) = write_all(&process.rpc, fx.writes.drain(..)) {
            self.failed(error);
            return false;
        }
        for task in fx.tasks.drain(..) {
            spawn_task(&process, task);
        }
        self.publish(&fx);
        if let Some(error) = fx.lost.take() {
            self.failed(error);
            return false;
        }
        let signals = process.core().take_outbox();
        out.send(signals).await
    }

    fn reaping(&mut self) {
        self.process.rpc.close();
    }

    fn exited(&mut self, exit: ExitInfo, stopped: bool, tail: &Tail) -> Option<Vec<HarnessSignal>> {
        drop(self.extension.take());
        drop(self.checkpoints.take());
        let receipt: ExitReceipt = exit.into();
        let message = exit_message("Pi", exit, tail);
        let mut fx = Effects::default();
        let signals = {
            let mut core = self.process.core();
            while let Ok(op) = self.ops.try_recv() {
                core.op(op, &mut fx);
            }
            core.exit_message = Some(message.clone());
            if core.retired || !core.bound {
                core.exited = true;
                None
            } else {
                core.exited(stopped, &message, self.failure.take(), &mut fx);
                Some(core.take_outbox())
            }
        };
        self.publish(&fx);
        self.exit.send_replace(Some(receipt));
        let signals = signals?;
        self.session_exit.send_replace(Some(receipt));
        Some(signals)
    }
}

impl PiCodec {
    pub(super) fn publish(&self, fx: &Effects) {
        if fx.acked.is_some() || fx.finished.is_some() {
            self.marks.send_modify(|marks| {
                marks.acked = marks.acked.max(fx.acked.unwrap_or(0));
                marks.finished = marks.finished.max(fx.finished.unwrap_or(0));
            });
        }
    }
}
