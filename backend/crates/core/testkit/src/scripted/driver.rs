use super::*;

pub(super) enum Stop {
    Exit(ExitReceipt),
    Closed,
    Terminated,
    Gone,
}

pub(super) struct Driver {
    pub(super) signals: mpsc::Sender<HarnessSignal>,
    pub(super) submits: mpsc::UnboundedReceiver<SubmitRequest>,
    pub(super) steers: mpsc::UnboundedReceiver<SteerRequest>,
    pub(super) responds: mpsc::UnboundedReceiver<()>,
    pub(super) interrupts: mpsc::UnboundedReceiver<()>,
    pub(super) controls: mpsc::UnboundedReceiver<ControlRequest>,
    pub(super) natives: mpsc::UnboundedReceiver<NativeRequest>,
    pub(super) safe_inputs: mpsc::UnboundedReceiver<SafeInputRequest>,
    pub(super) terminate: CancellationToken,
    pub(super) close: CancellationToken,
    pub(super) exit: watch::Sender<Option<ExitReceipt>>,
    pub(super) emits_exited: bool,
    pub(super) open_turns: usize,
    pub(super) edits: EditGateSlot,
}

impl Driver {
    pub(super) async fn run(mut self, script: VecDeque<ScriptStep>) {
        for step in script {
            let stop = match step {
                ScriptStep::Emit(_) if self.terminate.is_cancelled() => Some(Stop::Terminated),
                ScriptStep::Emit(signal) => self.emit(signal).await,
                step => {
                    let terminate = self.terminate.clone();
                    let close = self.close.clone();
                    tokio::select! {
                        biased;
                        () = terminate.cancelled() => Some(Stop::Terminated),
                        () = close.cancelled() => Some(Stop::Closed),
                        stop = self.step(step) => stop,
                    }
                }
            };
            if let Some(stop) = stop {
                return self.finish(stop).await;
            }
        }
        self.idle().await;
    }

    async fn emit(&mut self, signal: HarnessSignal) -> Option<Stop> {
        match signal {
            HarnessSignal::TurnStarted { .. } => self.open_turns += 1,
            HarnessSignal::TurnSettled { .. } => {
                self.open_turns = self.open_turns.saturating_sub(1);
            }
            _ => {}
        }
        match self.signals.try_send(signal) {
            Ok(()) => None,
            Err(TrySendError::Closed(_)) => Some(Stop::Gone),
            Err(TrySendError::Full(signal)) => self.send_or_stop(signal).await,
        }
    }

    async fn send_or_stop(&self, signal: HarnessSignal) -> Option<Stop> {
        tokio::select! {
            biased;
            () = self.terminate.cancelled() => Some(Stop::Terminated),
            () = self.close.cancelled() => Some(Stop::Closed),
            sent = self.signals.send(signal) => sent.err().map(|_| Stop::Gone),
        }
    }

    async fn step(&mut self, step: ScriptStep) -> Option<Stop> {
        match step {
            ScriptStep::Submit(admission) => {
                let Some((_input, reply)) = self.submits.recv().await else {
                    return std::future::pending().await;
                };
                if admission == Admission::Accepted {
                    self.open_turns += 1;
                }
                let _ = reply.send(admission);
                None
            }
            ScriptStep::Emit(signal) => self.emit(signal).await,
            ScriptStep::Wait(gate) => {
                gate.released().await;
                None
            }
            ScriptStep::EditBefore(call) => {
                if let Some(edits) = &self.edits {
                    edits.before(call).await;
                }
                None
            }
            ScriptStep::EditAfter { call_id, receipts } => {
                if let Some(edits) = &self.edits {
                    edits.after(&call_id, receipts).await;
                }
                None
            }
            ScriptStep::Respond => {
                if self.responds.recv().await.is_none() {
                    return std::future::pending().await;
                }
                None
            }
            ScriptStep::Interrupt => {
                if self.interrupts.recv().await.is_none() {
                    return std::future::pending().await;
                }
                None
            }
            ScriptStep::Steer(outcome) => {
                let Some((_input, reply)) = self.steers.recv().await else {
                    return std::future::pending().await;
                };
                let _ = reply.send(Ok(outcome));
                None
            }
            ScriptStep::Control(result) => {
                let Some((_op, reply)) = self.controls.recv().await else {
                    return std::future::pending().await;
                };
                if result == Ok(ControlOutcome::Compaction(Admission::Accepted)) {
                    self.open_turns += 1;
                }
                let _ = reply.send(result);
                None
            }
            ScriptStep::Native(admission) => {
                let Some((_op, reply)) = self.natives.recv().await else {
                    return std::future::pending().await;
                };
                let _ = reply.send(admission);
                None
            }
            ScriptStep::SafeInput => {
                let Some((id, reply)) = self.safe_inputs.recv().await else {
                    return std::future::pending().await;
                };
                let _ = reply.send(InputWrite::Written);
                let started = HarnessSignal::InputLifecycle {
                    id,
                    state: "started".into(),
                };
                return self.emit(started).await;
            }
            ScriptStep::SafeInputReply(outcome) => {
                let Some((_id, reply)) = self.safe_inputs.recv().await else {
                    return std::future::pending().await;
                };
                let _ = reply.send(outcome);
                None
            }
            ScriptStep::SafeInputDelayed { gate, outcome } => {
                let Some((_id, reply)) = self.safe_inputs.recv().await else {
                    return std::future::pending().await;
                };
                tokio::spawn(async move {
                    gate.released().await;
                    let _ = reply.send(outcome);
                });
                None
            }
            ScriptStep::SafeInputLifecycle { first, gate, then } => {
                let Some((id, reply)) = self.safe_inputs.recv().await else {
                    return std::future::pending().await;
                };
                let _ = reply.send(InputWrite::Written);
                let initial = HarnessSignal::InputLifecycle {
                    id: id.clone(),
                    state: first,
                };
                if let Some(stop) = self.emit(initial).await {
                    return Some(stop);
                }
                if let Some(next) = then {
                    let signals = self.signals.clone();
                    match gate {
                        Some(gate) => {
                            tokio::spawn(async move {
                                gate.released().await;
                                let _ = signals
                                    .send(HarnessSignal::InputLifecycle { id, state: next })
                                    .await;
                            });
                        }
                        None => {
                            return self
                                .emit(HarnessSignal::InputLifecycle { id, state: next })
                                .await;
                        }
                    }
                }
                None
            }
            ScriptStep::Flood => loop {
                let status = HarnessSignal::Event(HarnessEvent::Status {
                    text: "flood".into(),
                });
                if let Some(stop) = self.send_or_stop(status).await {
                    return Some(stop);
                }
            },
            ScriptStep::Exit { code, signal } => Some(Stop::Exit(ExitReceipt { code, signal })),
            ScriptStep::LoseResume(_) => None,
        }
    }

    async fn idle(mut self) {
        let terminate = self.terminate.clone();
        let close = self.close.clone();
        let (mut submits_open, mut steers_open, mut controls_open) = (true, true, true);
        let (mut natives_open, mut safe_inputs_open) = (true, true);
        loop {
            tokio::select! {
                biased;
                () = terminate.cancelled() => return self.finish(Stop::Terminated).await,
                () = close.cancelled() => return self.finish(Stop::Closed).await,
                next = self.submits.recv(), if submits_open => match next {
                    Some((_input, reply)) => {
                        let _ = reply.send(Admission::Rejected {
                            reason: "the script has no step for this submit".into(),
                            cause: None,
                        });
                    }
                    None => submits_open = false,
                },
                next = self.steers.recv(), if steers_open => match next {
                    Some((_input, reply)) => {
                        let _ = reply.send(Err(HarnessError::Protocol {
                            message: "the script has no step for this steer".into(),
                        }));
                    }
                    None => steers_open = false,
                },
                next = self.controls.recv(), if controls_open => match next {
                    Some((op, reply)) => {
                        let _ = reply.send(Err(HarnessError::Protocol {
                            message: format!("the script has no step for this {}", op.name()),
                        }));
                    }
                    None => controls_open = false,
                },
                next = self.safe_inputs.recv(), if safe_inputs_open => match next {
                    Some((_id, reply)) => {
                        let _ = reply.send(InputWrite::Refused {
                            reason: "the script has no step for this input".into(),
                        });
                    }
                    None => safe_inputs_open = false,
                },
                next = self.natives.recv(), if natives_open => match next {
                    Some((_op, reply)) => {
                        let _ = reply.send(NativeAdmission::Refused {
                            reason: NativeRefusal::Unsupported,
                            message: "the script has no step for this operation".into(),
                        });
                    }
                    None => natives_open = false,
                },
            }
        }
    }

    async fn finish(self, stop: Stop) {
        let receipt = match stop {
            Stop::Exit(receipt) => receipt,
            Stop::Closed => ExitReceipt {
                code: Some(0),
                signal: None,
            },
            Stop::Terminated => ExitReceipt {
                code: None,
                signal: Some(SIGKILL),
            },
            Stop::Gone => ExitReceipt {
                code: None,
                signal: None,
            },
        };
        self.exit.send_replace(Some(receipt));
        if matches!(stop, Stop::Gone) {
            return;
        }
        for _ in 0..self.open_turns {
            let failed = HarnessSignal::TurnSettled {
                outcome: TurnOutcome::Failed {
                    message: "the scripted harness exited during the turn".into(),
                    auth_required: false,
                    unavailable: None,
                },
            };
            if self.signals.send(failed).await.is_err() {
                return;
            }
        }
        if self.emits_exited {
            let _ = self
                .signals
                .send(HarnessSignal::Exited {
                    code: receipt.code,
                    signal: receipt.signal,
                })
                .await;
        }
    }
}
