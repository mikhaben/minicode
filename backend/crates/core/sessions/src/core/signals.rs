use super::*;

impl SessionCore {
    pub(super) async fn signal(&mut self, session_id: &str, process: u64, signal: HarnessSignal) {
        if let HarnessSignal::InputCapability { supported } = signal {
            if self.serving(session_id, process).is_some() && !self.elsewhere(session_id, process) {
                self.safe_input_capability(session_id, supported).await;
            }
            return;
        }
        if let HarnessSignal::InputLifecycle { id, state } = &signal {
            if self.serving(session_id, process).is_some() && !self.elsewhere(session_id, process) {
                if matches!(state.as_str(), "started" | "cancelled" | "refused") {
                    self.idle_input_resolved(session_id, id, process);
                }
                self.safe_input_lifecycle(session_id, process, id, state)
                    .await;
            }
            return;
        }
        if let HarnessSignal::NativeAgent(observation) = &signal {
            self.native_observed(session_id, process, observation).await;
            return;
        }
        let Some((serving, harness)) = self.serving(session_id, process) else {
            return;
        };
        let background = self.background_work(session_id);
        let repeated = self
            .runtime
            .get(session_id)
            .is_some_and(|runtime| runtime.execution.repeats(&signal));
        self.idle_activity(session_id, &signal);
        if let HarnessSignal::ExecutionState {
            running, agents, ..
        } = &signal
            && let Some(state) = self.state.sessions.get_mut(session_id)
        {
            state.native_jobs = running.len();
            let finished = state.native_agents > 0 && agents.is_empty() && state.run.is_none();
            state.native_agents = agents.len();
            if finished {
                self.arm_wake_grace(session_id);
            }
        }
        if let Some(runtime) = self.runtime.get_mut(session_id) {
            if let Some(current) = runtime.process.as_mut() {
                current.last_signal = Some(tokio::time::Instant::now());
            }
            let planned_exit = matches!(signal, HarnessSignal::Exited { .. })
                && runtime
                    .process
                    .as_ref()
                    .is_some_and(|process| matches!(process.state, ProcessState::Parking));
            if !planned_exit {
                runtime.execution.observe(&signal);
            }
        }
        if self.running(session_id).is_none()
            && !repeated
            && matches!(
                signal,
                HarnessSignal::ExecutionState { .. }
                    | HarnessSignal::BackgroundFinished { .. }
                    | HarnessSignal::TurnStarted { .. }
                    | HarnessSignal::Event(
                        HarnessEvent::BackgroundUpdated { .. }
                            | HarnessEvent::ToolUpdated { .. }
                            | HarnessEvent::AgentStep { .. }
                    )
            )
        {
            self.arm_park(session_id, HARNESS_IDLE_PARK);
        }
        if matches!(signal, HarnessSignal::ExecutionState { .. }) {
            if let Some(state) = self.state.sessions.get(session_id) {
                self.events.publish(crate::api::SessionEvent::Changed {
                    session_id: SessionId(session_id.to_owned()),
                    app: state.value.app,
                    revision: state.value.revision,
                });
            }
            if background > 0
                && self.background_work(session_id) == 0
                && self.running(session_id).is_none()
            {
                boxed(|| self.drain(session_id)).await;
            }
            self.ring_held_banner(session_id).await;
            return;
        }
        if matches!(signal, HarnessSignal::Bound { .. }) && self.elsewhere(session_id, process) {
            return;
        }
        if let Some(settles) = self.held(session_id, process, &signal) {
            self.hold(session_id, signal, settles);
            if settles {
                self.release_kickoff(session_id).await;
            }
            return;
        }
        if let HarnessSignal::TurnStarted { wake } = &signal
            && !self.wake_admitted(session_id, process, wake).await
        {
            return;
        }
        if let HarnessSignal::BackgroundFinished { summary } = signal {
            self.background_news
                .entry(session_id.to_owned())
                .or_default()
                .push(summary);
            self.reports_dirty = true;
            return;
        }
        let settling = match &signal {
            HarnessSignal::TurnSettled { outcome } => Some(outcome.clone()),
            _ => None,
        };
        let current = self
            .running(session_id)
            .is_some_and(|run| run.id == serving);
        if let HarnessSignal::Event(event) = &signal
            && current
        {
            self.track_checkpoint(session_id, event);
            if matches!(
                event,
                HarnessEvent::UsageLimited { .. } | HarnessEvent::AccountBlocked { .. }
            ) && let Err(error) = self.refuse(session_id).await
            {
                self.save_failed(session_id, &error);
            }
        }
        if let Some(outcome) = &settling
            && current
        {
            if self.defer_settle(session_id, outcome) {
                return;
            }
            self.requeue_undelivered(session_id);
            self.state.fallbacks = self.fallbacks_for(session_id, outcome).await;
        }
        self.state.auto_resume_at_reset = if current
            && matches!(
                signal,
                HarnessSignal::Event(HarnessEvent::UsageLimited { .. })
            ) {
            self.auto_resume_at_reset_enabled().await
        } else {
            false
        };
        self.state.refused_account = self
            .runtime
            .get(session_id)
            .and_then(|runtime| runtime.process.as_ref())
            .filter(|_| {
                current
                    && matches!(
                        signal,
                        HarnessSignal::Event(
                            HarnessEvent::UsageLimited { .. } | HarnessEvent::AccountBlocked { .. }
                        )
                    )
            })
            .and_then(|process| process.login.account_id.clone());
        let now = self.clock.now_ms();
        let decision =
            on_process_signal(&mut self.state, session_id, &serving, harness, &signal, now);
        if let HarnessSignal::Bound { resume, .. } = &signal
            && harness.as_str() == "antigravity"
        {
            let account = self
                .runtime
                .get(session_id)
                .and_then(|runtime| runtime.process.as_ref())
                .and_then(|worker| worker.resume_account.clone());
            if let Some(state) = self.state.sessions.get_mut(session_id)
                && crate::run::google_conversation_recoverable(&state.value.session, &resume.0)
            {
                state.resume_account = account.map(|account| crate::run::ConversationAccount {
                    conversation: resume.0.clone(),
                    account,
                });
            }
        }
        let _ = self.apply_settling(session_id, decision, settling).await;
        if current
            && matches!(
                signal,
                HarnessSignal::Event(
                    HarnessEvent::ApprovalResolved { .. } | HarnessEvent::QuestionResolved { .. }
                )
            )
        {
            boxed(|| self.retry_report_handoffs(session_id)).await;
        }
        if matches!(
            signal,
            HarnessSignal::Event(HarnessEvent::MessageDelta { .. })
        ) {
            testing::pause(OUTPUT_AFTER_APPLY);
        }
        if background > 0
            && self.background_work(session_id) == 0
            && self.running(session_id).is_none()
        {
            boxed(|| self.drain(session_id)).await;
        }
    }

    pub(super) fn background_work(&self, session_id: &str) -> usize {
        self.state
            .sessions
            .get(session_id)
            .map_or(0, SessionState::background_work)
    }

    fn hold_wake(&mut self, session_id: &str, wake: Wake) {
        let Some(process) = self
            .runtime
            .get_mut(session_id)
            .and_then(|runtime| runtime.process.as_mut())
        else {
            return;
        };
        match &mut process.foreign {
            Some(foreign) => {
                foreign.signals.push(HarnessSignal::TurnStarted { wake });
                foreign.settled = false;
            }
            None => {
                process.foreign = Some(Foreign {
                    wake,
                    signals: Vec::new(),
                    settled: false,
                });
            }
        }
    }

    fn held(&self, session_id: &str, process: u64, signal: &HarnessSignal) -> Option<bool> {
        let holds = self
            .runtime
            .get(session_id)
            .and_then(|runtime| runtime.process.as_ref())
            .filter(|current| current.id == process)
            .and_then(|current| current.foreign.as_ref())
            .is_some_and(|foreign| !foreign.settled);
        if !holds {
            return None;
        }
        match signal {
            HarnessSignal::Event(HarnessEvent::BackgroundUpdated { .. }) => None,
            HarnessSignal::Event(_) | HarnessSignal::TurnStarted { .. } => Some(false),
            HarnessSignal::TurnSettled { .. } => Some(true),
            _ => None,
        }
    }

    fn hold(&mut self, session_id: &str, signal: HarnessSignal, settles: bool) {
        if let Some(foreign) = self
            .runtime
            .get_mut(session_id)
            .and_then(|runtime| runtime.process.as_mut())
            .and_then(|process| process.foreign.as_mut())
        {
            foreign.signals.push(signal);
            foreign.settled |= settles;
        }
    }

    pub(super) fn foreign_running(&self, session_id: &str) -> bool {
        self.runtime
            .get(session_id)
            .and_then(|runtime| runtime.process.as_ref())
            .and_then(|process| process.foreign.as_ref())
            .is_some_and(|foreign| !foreign.settled)
    }

    pub(super) fn wake_held(&self, session_id: &str) -> bool {
        self.runtime
            .get(session_id)
            .and_then(|runtime| runtime.process.as_ref())
            .is_some_and(|process| process.foreign.is_some())
    }

    async fn release_kickoff(&mut self, session_id: &str) {
        let kickoff = self
            .runtime
            .get_mut(session_id)
            .filter(|runtime| runtime.open().is_some())
            .and_then(|runtime| runtime.kickoff.take());
        let Some(kickoff) = kickoff else {
            return;
        };
        if self.running(session_id).is_some_and(|run| run.cancelled) {
            self.settle(session_id, TurnOutcome::Cancelled).await;
            return;
        }
        boxed(|| self.kick(session_id, kickoff)).await;
    }

    pub(super) async fn replay_foreign(&mut self, session_id: &str) {
        let held = self
            .runtime
            .get_mut(session_id)
            .and_then(|runtime| runtime.process.as_mut())
            .and_then(|process| Some((process.id, process.foreign.take()?)));
        let Some((process, foreign)) = held else {
            return;
        };
        let started = HarnessSignal::TurnStarted { wake: foreign.wake };
        boxed(|| self.signal(session_id, process, started)).await;
        for signal in foreign.signals {
            boxed(|| self.signal(session_id, process, signal)).await;
        }
    }

    async fn wake_admitted(&mut self, session_id: &str, process: u64, wake: &Wake) -> bool {
        let reason = if self.state.closing {
            Some("closing")
        } else if self.lifecycle.retiring.contains(session_id) {
            Some("retiring")
        } else if self.open_process(session_id).map(|(open, _)| open) != Some(process) {
            Some("not_open")
        } else if let Some(run) = self.running(session_id) {
            let run_id = run.id.clone();
            if decide::dispatched(&self.state, session_id, &run_id)
                && !self.settle_deferred(session_id)
            {
                Some("run_open")
            } else {
                self.hold_wake(session_id, wake.clone());
                tracing::info!(
                    event = "sessions.wake.held",
                    subsystem = "sessions",
                    session_id,
                    process,
                );
                testing::pause(WAKE_HELD);
                return false;
            }
        } else {
            None
        };
        let reason = match reason {
            Some(reason) => reason,
            None => match self.fence.admit(WORK_SESSION, session_id).await {
                Ok(lease) => {
                    self.runtime.entry(session_id.to_owned()).or_default().lease = Some(lease);
                    return true;
                }
                Err(_) => "fenced",
            },
        };
        tracing::info!(
            event = "sessions.wake.ignored",
            subsystem = "sessions",
            reason,
            session_id,
            process,
        );
        false
    }

    pub(super) fn elsewhere(&self, session_id: &str, process: u64) -> bool {
        let Some(state) = self.state.sessions.get(session_id) else {
            return false;
        };
        self.runtime
            .get(session_id)
            .and_then(|runtime| runtime.process.as_ref())
            .filter(|current| current.id == process)
            .and_then(|current| current.applied.as_ref())
            .is_some_and(|applied| applied.cwd != Path::new(&state.value.session.cwd))
    }

    pub(super) fn serving(&self, session_id: &str, process: u64) -> Option<(String, HarnessId)> {
        self.runtime
            .get(session_id)
            .and_then(|runtime| runtime.process.as_ref())
            .filter(|current| current.id == process)
            .map(|current| (current.run_id.clone(), current.harness))
    }
}
