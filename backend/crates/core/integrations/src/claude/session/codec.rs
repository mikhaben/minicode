use super::*;

pub(super) struct Outgoing {
    pub(super) opening: Option<Vec<HarnessSignal>>,
    pub(super) held: Vec<HarnessSignal>,
}

impl Outgoing {
    pub(super) fn take(&mut self, ready: bool, signals: Vec<HarnessSignal>) -> Vec<HarnessSignal> {
        if !ready {
            self.held.extend(signals);
            return Vec::new();
        }
        let mut out = self.opening.take().unwrap_or_default();
        out.append(&mut self.held);
        out.extend(signals);
        out
    }
}

pub(super) struct ClaudeCodec {
    pub(super) failure: Option<HarnessError>,
    pub(super) process: Arc<Process>,
    pub(super) stdout: StdoutLines,
    pub(super) out: Outgoing,
    pub(super) ready: watch::Sender<()>,
    pub(super) exit: watch::Sender<Option<ExitReceipt>>,
    pub(super) session_exit: Arc<watch::Sender<Option<ExitReceipt>>>,
    initialize_id: String,
}

pub(super) enum Input {
    Wake,
    Tick,
    Line(Result<Value, LineError>),
}

impl ClaudeCodec {
    pub(super) fn new(
        process: Arc<Process>,
        stdout: ChildStdout,
        opening: Vec<HarnessSignal>,
        link: &Link,
        exit: watch::Sender<Option<ExitReceipt>>,
        ready: watch::Sender<()>,
        initialize_id: String,
    ) -> ClaudeCodec {
        let reader = JsonlReader::new(stdout, HARNESS_LINE_BYTES);
        let stdout = futures::stream::unfold(reader, |mut reader| async {
            match reader.next_value().await {
                Ok(Some(item)) => Some((item, reader)),
                Ok(None) | Err(_) => None,
            }
        });
        ClaudeCodec {
            failure: None,
            process,
            stdout: Box::pin(stdout),
            out: Outgoing {
                opening: Some(opening),
                held: Vec::new(),
            },
            ready,
            exit,
            session_exit: Arc::clone(&link.exit),
            initialize_id,
        }
    }
}

impl Codec for ClaudeCodec {
    type Input = Input;

    fn writer_failure(
        &self,
    ) -> Pin<Box<dyn Future<Output = minicode_harness::shared::line_client::CallError> + Send>>
    {
        let stdin = self.process.stdin.clone();
        Box::pin(async move { stdin.failure().await })
    }

    fn failed(&mut self, error: HarnessError) {
        self.failure = Some(error);
    }

    async fn next(&mut self) -> Option<Input> {
        let deadline = {
            let core = self.process.core();
            [core.settle.deadline(), core.retry_deadline()]
                .into_iter()
                .flatten()
                .min()
        };
        tokio::select! {
            biased;
            () = self.process.wake.notified() => Some(Input::Wake),
            () = sleep_until(deadline) => Some(Input::Tick),
            item = self.stdout.next() => item.map(Input::Line),
        }
    }

    async fn handle(&mut self, input: Input, out: &mut Outlet<'_>) -> bool {
        let process = &self.process;
        let mut fx = Effects::default();
        match input {
            Input::Wake => process.core().wake(&mut fx),
            Input::Tick => process.core().tick(Instant::now(), &mut fx),
            Input::Line(Ok(rec)) if rec.is_object() => {
                if rec.get("type").and_then(Value::as_str) == Some("rate_limit_event")
                    && let Some(usage) = &process.usage
                {
                    usage.observer.observe(&rec);
                }
                if let Some(reply) = wire::control_reply(&rec) {
                    let subtype = rec.pointer("/response/subtype").and_then(Value::as_str);
                    let reason = rec.pointer("/response/error").and_then(Value::as_str);
                    if reply.id == self.initialize_id {
                        let mut core = process.core();
                        if core.readiness == Readiness::Starting {
                            fx.ready = subtype == Some("success");
                            if !reply.ok {
                                let mut refusal = Tail::default();
                                if let Some(reason) = reason {
                                    refusal.push(reason);
                                }
                                let message = refusal.text().map_or_else(
                                    || "Claude Code refused initialize".to_owned(),
                                    |reason| format!("Claude Code refused initialize: {reason}"),
                                );
                                core.readiness = Readiness::Refused(message);
                                return false;
                            }
                        }
                    }
                    if let Some(waiting) = lock(&process.controls).remove(&reply.id) {
                        let result = if subtype == Some("success") {
                            Ok(())
                        } else {
                            Err(reason
                                .unwrap_or("Claude Code refused the control request")
                                .to_owned())
                        };
                        let _ = waiting.send(result);
                    }
                }
                process.core().line(&rec, Instant::now(), &mut fx);
            }
            Input::Line(Ok(Value::String(text))) => out.tail.push(&text),
            Input::Line(Ok(other)) => out.tail.push(&other.to_string()),
            Input::Line(Err(LineError::NotJson { preview, .. })) => out.tail.push(&preview),
            Input::Line(Err(LineError::TooLong { limit, .. })) => {
                self.failed(HarnessError::LimitExceeded(limit));
                return false;
            }
        }
        let is_ready = {
            let mut core = process.core();
            if fx.ready && core.readiness == Readiness::Starting {
                core.readiness = Readiness::Ready;
                self.ready.send_replace(());
            }
            core.readiness == Readiness::Ready
        };
        for line in &fx.writes {
            if let Err(error) = process.stdin.send(line) {
                self.failed(driver::write_error(error));
                return false;
            }
        }
        for gate in fx.gates {
            run_gate(process, gate);
        }
        out.send(self.out.take(is_ready, fx.signals)).await
    }

    fn exited(&mut self, exit: ExitInfo, stopped: bool, tail: &Tail) -> Option<Vec<HarnessSignal>> {
        let receipt: ExitReceipt = exit.into();
        let message = exit_message("Claude Code", exit, tail);
        let mut fx = Effects::default();
        let quiet = {
            let mut core = self.process.core();
            if core.retired || core.reconfiguring || matches!(core.readiness, Readiness::Refused(_))
            {
                core.exited = true;
                true
            } else if core.readiness == Readiness::Abandoned {
                core.readiness = Readiness::Exited {
                    message: init_timeout_message(tail),
                    no_conversation: false,
                    timed_out: true,
                    receipt,
                };
                true
            } else if core.readiness == Readiness::Starting {
                core.readiness = Readiness::Exited {
                    no_conversation: tail.contains(NO_CONVERSATION),
                    message,
                    timed_out: false,
                    receipt,
                };
                true
            } else {
                let outcome = if let Some(error) = self.failure.take() {
                    TurnOutcome::failed_by(error)
                } else if stopped || core.cancelled {
                    TurnOutcome::Cancelled
                } else {
                    TurnOutcome::failed(message)
                };
                core.exited(outcome, &mut fx);
                false
            }
        };
        self.exit.send_replace(Some(receipt));
        lock(&self.process.controls).clear();
        self.ready.send_replace(());
        if quiet {
            return None;
        }
        self.session_exit.send_replace(Some(receipt));
        Some(self.out.take(true, fx.signals))
    }
}

pub(super) fn init_timeout_message(tail: &Tail) -> String {
    let mut message = format!(
        "Claude Code did not answer initialize within {} s (claude_init_ms={})",
        INIT_TIMEOUT.as_secs(),
        INIT_TIMEOUT.as_millis()
    );
    if let Some(text) = tail.text() {
        message.push_str("\n\nRecent Claude Code output:\n");
        message.push_str(&text);
    }
    message
}
