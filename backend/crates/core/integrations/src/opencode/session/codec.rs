use super::*;

pub(super) struct OpenCodeCodec {
    pub(super) shared: Arc<Shared>,
    pub(super) events: Events,
    pub(super) lookups: mpsc::UnboundedReceiver<Resolved>,
    pub(super) stdout: Option<LineReader<ChildStdout>>,
    pub(super) _stdin: Option<ChildStdin>,
    pub(super) stream_failure: Option<String>,
    pub(super) exit: watch::Sender<Option<ExitReceipt>>,
}

pub(super) enum Input {
    Wake,
    Resolved(Resolved),
    Tick,
    Reconnect,
    Frame(Option<Result<SseEvent, HttpError>>),
    Output(String),
}

impl OpenCodeCodec {
    pub(super) fn dropped(&mut self) -> bool {
        {
            let mut core = self.shared.core();
            core.resync_id += 1;
            core.recovered = false;
        }
        self.shared
            .act(|stream, out| stream.execution_disconnected(out));
        match self.events.dropped() {
            Ok(()) => true,
            Err(message) => {
                self.stream_failure = Some(message);
                false
            }
        }
    }
}

impl Codec for OpenCodeCodec {
    type Input = Input;

    fn failed(&mut self, error: HarnessError) {
        self.stream_failure = Some(error.to_string());
    }

    fn watches_exit(&self) -> bool {
        true
    }

    async fn next(&mut self) -> Option<Input> {
        let deadline = self.shared.core().stream.deadline();
        let reconnect_at = self.events.reconnect_at;
        let reading = self.events.stream.is_some();
        tokio::select! {
            biased;
            () = self.shared.wake.notified() => Some(Input::Wake),
            Some(resolved) = self.lookups.recv() => Some(Input::Resolved(resolved)),
            () = sleep_until(deadline) => Some(Input::Tick),
            () = sleep_until(reconnect_at) => Some(Input::Reconnect),
            frame = next_frame(&mut self.events.stream), if reading => Some(Input::Frame(frame)),
            line = async {
                match self.stdout.as_mut() {
                    Some(stdout) => stdout.next_line().await,
                    None => std::future::pending().await,
                }
            } => match line {
                Ok(Some(Ok(line))) => Some(Input::Output(String::from_utf8_lossy(line.bytes).into_owned())),
                Ok(Some(Err(too_long))) => Some(Input::Output(format!("stdout {too_long}"))),
                Ok(None) | Err(_) => {
                    self.stdout = None;
                    Some(Input::Wake)
                }
            },
        }
    }

    async fn handle(&mut self, input: Input, out: &mut Outlet<'_>) -> bool {
        let shared = Arc::clone(&self.shared);
        match input {
            Input::Wake => {}
            Input::Resolved(resolved) => shared.resolved(resolved),
            Input::Tick => shared.act(|stream, signals| stream.tick(Instant::now(), signals)),
            Input::Reconnect => {
                let reopened = tokio::select! {
                    biased;
                    () = shared.stop.cancelled() => return false,
                    reopened = self.events.reopen(shared.client.events()) => reopened,
                };
                match reopened {
                    Ok(true) => shared.resync(),
                    Ok(false) => {}
                    Err(message) => {
                        self.stream_failure = Some(message);
                        return false;
                    }
                }
            }
            Input::Frame(Some(Ok(event))) => {
                self.events.attempts = 0;
                shared.on_event(&event);
            }
            Input::Frame(Some(Err(_)) | None) => {
                if !self.dropped() {
                    return false;
                }
            }
            Input::Output(line) => out.tail.push(&line),
        }
        let queued: Vec<HarnessSignal> = shared.core().queue.drain(..).collect();
        out.send(queued).await
    }

    fn reaping(&mut self) {
        self.events.stream = None;
    }

    fn exited(&mut self, exit: ExitInfo, stopped: bool, tail: &Tail) -> Option<Vec<HarnessSignal>> {
        let ending = match (stopped, self.stream_failure.take()) {
            (true, Some(message)) => Ending::Failed(message),
            (true, None) => Ending::Cancelled,
            (false, _) => {
                Ending::Failed(format!("OpenCode server exited{}", exit_detail(exit, tail)))
            }
        };
        let queued = {
            let mut core = self.shared.core();
            let mut out = Out::default();
            core.stream.exit(ending, &mut out);
            core.exited = true;
            let mut queued: Vec<HarnessSignal> = core.queue.drain(..).collect();
            queued.append(&mut out.signals);
            queued
        };
        self.exit.send_replace(Some(exit.into()));
        Some(queued)
    }
}

pub(super) struct Events {
    pub(super) stream: Option<SseStream>,
    pub(super) attempts: u32,
    pub(super) reconnect_at: Option<Instant>,
    pub(super) delay: Duration,
}

impl Events {
    pub(super) fn dropped(&mut self) -> Result<(), String> {
        self.stream = None;
        if self.attempts >= SSE_RECONNECTS {
            return Err(format!(
                "{STREAM_ENDED} opencode_sse_reconnects={SSE_RECONNECTS}, asked for {}",
                self.attempts + 1
            ));
        }
        self.reconnect_at = Some(Instant::now() + self.delay);
        Ok(())
    }

    pub(super) async fn reopen(
        &mut self,
        open: impl std::future::Future<Output = Result<SseStream, HttpError>>,
    ) -> Result<bool, String> {
        self.reconnect_at = None;
        self.attempts += 1;
        match reopen(open).await {
            Some(stream) => {
                self.stream = Some(stream);
                Ok(true)
            }
            None => self.dropped().map(|()| false),
        }
    }
}

pub(super) async fn reopen(
    open: impl std::future::Future<Output = Result<SseStream, HttpError>>,
) -> Option<SseStream> {
    match tokio::time::timeout(SERVER_START_TIMEOUT, open).await {
        Ok(opened) => opened.ok(),
        Err(_) => {
            let ms = SERVER_START_TIMEOUT.as_millis();
            tracing::warn!(
                event = "harness.stream_reopen_timeout",
                subsystem = "opencode",
                outcome = "timeout",
                error_kind = "timeout.opencode_start",
                waited_ms = ms as u64,
            );
            None
        }
    }
}

pub(super) async fn next_frame(
    stream: &mut Option<SseStream>,
) -> Option<Result<SseEvent, HttpError>> {
    match stream {
        Some(stream) => stream.next().await,
        None => std::future::pending().await,
    }
}
