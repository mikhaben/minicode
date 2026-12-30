use super::*;

impl SessionCore {
    pub(super) async fn opened(&mut self, session_id: &str, process: u64, opened: OpenedProcess) {
        let (forked, run_id, park_requested) = {
            let current = self
                .runtime
                .get(session_id)
                .and_then(|runtime| runtime.process.as_ref())
                .filter(|current| current.id == process);
            let Some(current) = current else {
                if let Ok((harness, _, _, _, _)) = opened {
                    tokio::spawn(async move { harness.close().await });
                }
                return;
            };
            (
                current.forked,
                current.run_id.clone(),
                matches!(current.state, ProcessState::Opening { park: true, .. }),
            )
        };
        self.state.native_safe_ready.remove(session_id);
        self.state.native_safe_disabled.remove(session_id);
        let (harness, applied, continuity, login, resume_account) = match opened {
            Ok(opened) => opened,
            Err(failure) => {
                self.forget_process(session_id);
                if self.running(session_id).is_some() {
                    self.settle(session_id, failure).await;
                }
                return;
            }
        };
        if forked && continuity == Continuity::Resumed && !park_requested {
            let still_valid = self.resolve_fork_source(session_id).await.is_some();
            if !still_valid {
                let stale = self.runtime.get_mut(session_id).and_then(|runtime| {
                    runtime
                        .process
                        .as_ref()
                        .is_some_and(|current| current.id == process)
                        .then(|| runtime.process.take())
                        .flatten()
                });
                if stale.is_none() {
                    tokio::spawn(async move { harness.close().await });
                    return;
                }
                tokio::spawn(async move { harness.close().await });
                if let Some(state) = self.state.sessions.get_mut(session_id) {
                    state.fork_source = None;
                }
                if decide::conversation_lost(&mut self.state, session_id) {
                    let _ = self.apply(session_id, decide::saves_now()).await;
                }
                let cancelled = self.running(session_id).is_some_and(|run| run.cancelled);
                if self.state.closing || cancelled {
                    if self.running(session_id).is_some() {
                        self.settle(session_id, TurnOutcome::Cancelled).await;
                    }
                    return;
                }
                if let Some(session) = self
                    .state
                    .sessions
                    .get(session_id)
                    .map(|state| state.value.session.clone())
                {
                    let config = decide::open_config(&self.state.models, &session);
                    self.open(session, run_id, config, None, None, None);
                }
                return;
            }
        }
        let Some(current) = self
            .runtime
            .get_mut(session_id)
            .and_then(|runtime| runtime.process.as_mut())
            .filter(|current| current.id == process)
        else {
            tokio::spawn(async move { harness.close().await });
            return;
        };
        let park_requested = matches!(current.state, ProcessState::Opening { park: true, .. });
        current.state = ProcessState::Open(harness);
        current.applied = Some(applied);
        current.login = login;
        current.resume_account = resume_account;
        if park_requested {
            self.park(session_id);
            return;
        }
        if let Some(state) = self.state.sessions.get_mut(session_id) {
            state.fork_source = None;
        }
        if continuity != Continuity::Resumed
            && decide::conversation_lost(&mut self.state, session_id)
        {
            let _ = self.apply(session_id, decide::saves_now()).await;
        }
        let kickoff = self
            .runtime
            .get_mut(session_id)
            .and_then(|runtime| runtime.kickoff.take());
        let cancelled = self.running(session_id).is_some_and(|run| run.cancelled);
        if self.state.closing || cancelled {
            if self.state.closing || self.stopping(session_id) {
                self.park(session_id);
            }
            if self.running(session_id).is_some() {
                self.settle(session_id, TurnOutcome::Cancelled).await;
            }
            return;
        }
        if let Some(kickoff) = kickoff {
            self.kick(session_id, kickoff).await;
        } else if self.running(session_id).is_none() {
            self.arm_park(session_id, HARNESS_IDLE_PARK);
        }
    }

    pub(super) async fn submitted(
        &mut self,
        session_id: &str,
        process: u64,
        run_id: &str,
        admission: Admission,
    ) {
        let harness = self.harness_of(session_id).map(str::to_owned);
        let Some(run) = self.running_mut(session_id).filter(|run| run.id == run_id) else {
            if self.state.closing {
                match admission {
                    Admission::Rejected { .. } => {
                        self.edit_refused(session_id, run_id).await;
                        self.rejected_after_settling(session_id, run_id).await;
                    }
                    Admission::Accepted => self.edit_taken(session_id, run_id).await,
                    Admission::Unknown { .. } => {}
                }
            }
            return;
        };
        tracing::info!(
            event = "turn.accepted",
            outcome = match &admission {
                Admission::Accepted => "accepted",
                Admission::Rejected { .. } => "rejected",
                Admission::Unknown { .. } => "unknown",
            },
            session_id,
            turn_id = run_id,
            harness = harness.as_deref(),
            process,
        );
        match admission {
            Admission::Accepted => {
                run.accepted = true;
                let cancelled = run.cancelled;
                let edit = std::mem::take(&mut run.edit);
                if let Some(runtime) = self.runtime.get_mut(session_id) {
                    if runtime
                        .prepared
                        .as_ref()
                        .is_some_and(|input| input.run_id == run_id)
                    {
                        runtime.prepared = None;
                    }
                    if runtime
                        .submit_stop
                        .as_ref()
                        .is_some_and(|(id, _)| id == run_id)
                    {
                        runtime.submit_stop = None;
                    }
                }
                let maintenance = self
                    .state
                    .sessions
                    .get(session_id)
                    .is_some_and(|state| idle_compaction::maintenance(&state.value));
                if !maintenance {
                    self.idle_inputs_submitted(session_id, process);
                }
                if edit {
                    self.edit_taken(session_id, run_id).await;
                }
                let now = self.clock.now_ms();
                let mut stamped = decide::stamp_turn(&mut self.state, session_id, run_id, |turn| {
                    turn.accepted_at.get_or_insert(now);
                });
                stamped |= decide::hand_over(&mut self.state, session_id, run_id);
                if stamped {
                    let _ = self.apply(session_id, decide::saves_now()).await;
                }
                self.context_taken(session_id, run_id, true).await;
                self.pump_steers(session_id).await;
                if self.state.sessions.get(session_id).is_some_and(|state| {
                    self.state
                        .safe_inputs
                        .contains(&state.value.session.harness)
                        || self
                            .state
                            .retained_steers
                            .contains(&state.value.session.harness)
                }) {
                    self.pump_safe_input(session_id).await;
                    self.drain_safe_inputs(session_id).await;
                }
                if cancelled
                    && let Some((open, harness)) = self.open_process(session_id)
                    && open == process
                {
                    run::interrupt(
                        harness,
                        session_id.to_owned(),
                        open,
                        Some(run_id.to_owned()),
                        self.outbox.clone(),
                    );
                }
            }
            Admission::Rejected { reason, cause } => {
                if matches!(cause, Some(HarnessError::ConversationLost { .. }))
                    && boxed(|| self.relaunch(session_id, process, run_id)).await
                {
                    return;
                }
                if let Some(runtime) = self.runtime.get_mut(session_id) {
                    runtime.prepared = None;
                    runtime.submit_stop = None;
                }
                if self.state.closing {
                    decide::stamp_turn(&mut self.state, session_id, run_id, |turn| {
                        turn.dispatched_at = None;
                    });
                    self.edit_refused(session_id, run_id).await;
                }
                let failed = run::failed_by(&reason, cause.as_ref());
                self.settle(session_id, failed).await;
            }
            Admission::Unknown { reason } => {
                if let Some(runtime) = self.runtime.get_mut(session_id) {
                    runtime.prepared = None;
                    runtime.submit_stop = None;
                }
                self.context_taken(session_id, run_id, false).await;
                self.settle(session_id, run::failed_by(&reason, None)).await;
            }
        }
    }

    pub(super) async fn edit_reached(
        &self,
        session_id: &str,
        run_id: &str,
        stage: EditStage,
    ) -> Result<(), SessionError> {
        let (id, run) = (session_id.to_owned(), run_id.to_owned());
        SessionStore::write(&self.store, move |tx| {
            SessionStore::set_pending_edit_stage(tx, &id, &run, stage)
        })
        .await
    }

    async fn edit_taken(&self, session_id: &str, run_id: &str) {
        let (id, run) = (session_id.to_owned(), run_id.to_owned());
        let cleared = SessionStore::write(&self.store, move |tx| {
            SessionStore::clear_pending_edit_of(tx, &id, &run)
        })
        .await;
        if let Err(error) = cleared {
            tracing::warn!(
                event = "sessions.submit",
                subsystem = "sessions",
                outcome = "error",
                session = %session_id,
                run = %run_id,
                "cannot record that the harness took an edit: {error}"
            );
        }
    }

    async fn edit_refused(&self, session_id: &str, run_id: &str) {
        if let Err(error) = self
            .edit_reached(session_id, run_id, EditStage::Rewound)
            .await
        {
            tracing::warn!(
                event = "sessions.submit",
                subsystem = "sessions",
                outcome = "error",
                session = %session_id,
                run = %run_id,
                "cannot record that the harness refused an edit: {error}"
            );
        }
    }

    async fn rejected_after_settling(&mut self, session_id: &str, run_id: &str) {
        let key = session_id.to_owned();
        let requeue = SessionStore::read(&self.store, move |conn| {
            SessionStore::turn_requeue(conn, &key)
        })
        .await;
        let decision = match (requeue, self.load(session_id).await) {
            (Ok(Some(message)), Ok(())) => {
                decide::withdraw_rejected(&self.state, session_id, run_id, message)
            }
            _ => Decision::default(),
        };
        if decision.next.is_none() {
            tracing::warn!(
                event = "sessions.submit",
                subsystem = "sessions",
                outcome = "skipped",
                session = %session_id,
                run = %run_id,
                "the harness rejected a turn that already ended; the session keeps it"
            );
            return;
        }
        let _ = self.apply(session_id, decision).await;
    }

    pub(super) async fn compacted(
        &mut self,
        session_id: &str,
        process: u64,
        run_id: &str,
        outcome: Result<ControlOutcome, HarnessError>,
    ) {
        let admission = match outcome {
            Ok(ControlOutcome::Compaction(admission)) => admission,
            Ok(other) => Admission::Rejected {
                reason: format!("the harness answered a compaction with {other:?}"),
                cause: None,
            },
            Err(error) => Admission::rejected_by(error),
        };
        self.submitted(session_id, process, run_id, admission).await;
    }

    pub(super) async fn rewound(
        &mut self,
        session_id: &str,
        rewind: Rewind,
        outcome: Result<ControlOutcome, HarnessError>,
    ) {
        let Some(run) = self
            .running(session_id)
            .filter(|run| run.id == rewind.run_id)
        else {
            return;
        };
        let cancelled = run.cancelled;
        if cancelled {
            if outcome.is_err()
                && let Some(state) = self.state.sessions.get(session_id)
            {
                let restored = intents::restore_transcript(state, rewind.original);
                self.state.sessions.insert(session_id.to_owned(), restored);
            }
            self.settle(session_id, TurnOutcome::Cancelled).await;
            return;
        }
        let mut cause = None;
        let message = match outcome {
            Ok(ControlOutcome::Rewound { resume }) => {
                if let Err(error) = self
                    .edit_reached(session_id, &rewind.run_id, EditStage::Rewound)
                    .await
                {
                    self.save_failed(session_id, &error);
                    return;
                }
                if let Some(state) = self.state.sessions.get_mut(session_id) {
                    state.objectives_delivered =
                        objectives::derived(state.objectives_delivered.take());
                    state.value.session.context = None;
                    state.pending.fields = true;
                }
                if self.apply(session_id, decide::saves_now()).await.is_err() {
                    return;
                }
                if let (Some(resume), Some((serving, harness))) =
                    (resume, self.serving(session_id, rewind.process))
                {
                    let bound = HarnessSignal::Bound {
                        resume,
                        model: None,
                        transcript: None,
                    };
                    let now = self.clock.now_ms();
                    let decision = on_process_signal(
                        &mut self.state,
                        session_id,
                        &serving,
                        harness,
                        &bound,
                        now,
                    );
                    if self.apply(session_id, decision).await.is_err() {
                        return;
                    }
                }
                self.kick(session_id, Kickoff::Submit(rewind.input)).await;
                return;
            }
            Ok(ControlOutcome::RewindUncertain { reason }) => reason,
            Ok(other) => format!("the harness answered a rewind with {other:?}"),
            Err(error) => {
                if let Some(state) = self.state.sessions.get(session_id) {
                    let restored = intents::restore_transcript(state, rewind.original);
                    self.state.sessions.insert(session_id.to_owned(), restored);
                }
                let message = error.to_string();
                cause = Some(error);
                message
            }
        };
        let failed = run::failed_by(&message, cause.as_ref());
        self.settle(session_id, failed).await;
    }

    pub(super) async fn question_kept(
        &mut self,
        session_id: &str,
        run_id: &str,
        outcome: Result<ControlOutcome, HarnessError>,
    ) {
        let notice = match outcome {
            Ok(ControlOutcome::QuestionKeptOpen { notice }) => notice,
            Ok(other) => {
                tracing::warn!(
                    event = "sessions.keep_question_open",
                    subsystem = "sessions",
                    outcome = "error",
                    session = %session_id,
                    "the harness answered keeping a question open with {other:?}"
                );
                None
            }
            Err(error) => {
                tracing::warn!(
                    event = "sessions.keep_question_open",
                    subsystem = "sessions",
                    outcome = "error",
                    session = %session_id,
                    "the harness did not keep the question open: {error}"
                );
                None
            }
        };
        if let Some(text) = notice {
            let status = HarnessSignal::Event(HarnessEvent::Status { text });
            let now = self.clock.now_ms();
            let decision = decide::on_signal(&mut self.state, session_id, run_id, &status, now);
            let _ = self.apply(session_id, decision).await;
        }
    }

    pub(super) async fn parked(
        &mut self,
        session_id: &str,
        process: u64,
        resume: Option<ResumeRef>,
    ) {
        if self.elsewhere(session_id, process) {
            return;
        }
        if let (Some((serving, harness)), Some(resume)) =
            (self.serving(session_id, process), resume)
        {
            let bound = HarnessSignal::Bound {
                resume,
                model: None,
                transcript: None,
            };
            let now = self.clock.now_ms();
            let decision =
                on_process_signal(&mut self.state, session_id, &serving, harness, &bound, now);
            let _ = self.apply(session_id, decision).await;
        }
    }

    pub(super) async fn gone(&mut self, session_id: &str, process: u64) {
        let current = self
            .runtime
            .get(session_id)
            .and_then(|runtime| runtime.process.as_ref())
            .is_some_and(|current| current.id == process);
        if !current {
            return;
        }
        self.safe_inputs_lost(session_id).await;
        if let Some(runtime) = self.runtime.get_mut(session_id)
            && runtime
                .process
                .as_ref()
                .is_some_and(|process| !matches!(process.state, ProcessState::Parking))
        {
            runtime.execution.lost();
        }
        let background = self.background_work(session_id) > 0;
        let mut forgot = self.forget_process(session_id);
        let idle = self.running(session_id).is_none();
        if let Some(state) = self.state.sessions.get_mut(session_id)
            && !state.value.session.background_tasks.is_empty()
        {
            state.value.session.background_tasks.clear();
            state.value.session.background_agents = 0;
            state.pending.fields = true;
            if idle {
                let ended = end_open_tools(&mut state.value.session, 0, "cancelled", true);
                state.pending.merge(ended);
            }
            forgot = true;
        }
        let retrying = self
            .runtime
            .get(session_id)
            .is_some_and(|runtime| runtime.settle_retry);
        if self.running(session_id).is_some() && !retrying {
            let failed = TurnOutcome::Failed {
                message: "the harness process ended during the turn".to_owned(),
                auth_required: false,
                unavailable: None,
            };
            self.settle(session_id, failed).await;
        } else if self.running(session_id).is_none() {
            if forgot {
                let _ = self.apply(session_id, decide::saves_quietly()).await;
            }
            if background {
                boxed(|| self.drain(session_id)).await;
            }
        }
        self.ring_held_banner(session_id).await;
    }

    pub(super) async fn retry_settle(
        &mut self,
        session_id: &str,
        run_id: &str,
        outcome: TurnOutcome,
    ) {
        if let Some(runtime) = self.runtime.get_mut(session_id) {
            runtime.settle_retry = false;
        }
        if self.running(session_id).is_some_and(|run| run.id == run_id) {
            self.settle(session_id, outcome).await;
        }
    }

    pub(super) async fn settle(&mut self, session_id: &str, outcome: TurnOutcome) {
        if self.defer_settle(session_id, &outcome) {
            return;
        }
        self.context_lost(session_id).await;
        let vanished = match outcome {
            TurnOutcome::Failed { .. } | TurnOutcome::FailedBy { .. } => {
                self.vanished_worktree(session_id).await
            }
            TurnOutcome::Completed | TurnOutcome::Cancelled => None,
        };
        let outcome = match &vanished {
            Some((path, _)) => TurnOutcome::Failed {
                message: format!(
                    "The worktree {} no longer exists. Pick where this chat continues.",
                    path.display()
                ),
                auth_required: false,
                unavailable: None,
            },
            None => outcome,
        };
        if self.running(session_id).is_some() {
            self.requeue_undelivered(session_id);
        }
        self.state.fallbacks = self.fallbacks_for(session_id, &outcome).await;
        let decision = decide::settle(&self.state, session_id, &outcome, self.clock.now_ms());
        let _ = self
            .apply_settling(session_id, decision, Some(outcome))
            .await;
        if let Some((path, main)) = vanished {
            self.detach_vanished(path, main).await;
        }
    }
}
