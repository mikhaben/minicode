use super::*;

impl SessionCore {
    pub(super) async fn start_run(&mut self, session_id: &str, run: Run) {
        let run_id = run.id.clone();
        let lease = self.fence.lease_admitted(WORK_SESSION, session_id).await;
        if let Some(state) = self.state.sessions.get_mut(session_id) {
            state.run = Some(run);
            self.preparations
                .started(session_id, &run_id, &state.value.session);
        }
        self.wake_started(session_id);
        let runtime = self.runtime.entry(session_id.to_owned()).or_default();
        runtime.lease = Some(lease);
        runtime.park_timer = None;
        let Some(session) = self
            .state
            .sessions
            .get(session_id)
            .map(|state| state.value.session.clone())
        else {
            return;
        };
        let config = decide::open_config(&self.state.models, &session);
        self.start_process(session, run_id, config).await;
    }

    pub(super) fn adopt_run(&mut self, session_id: &str, run_id: String, resumes_at_reset: bool) {
        let Some(session) = self
            .state
            .sessions
            .get(session_id)
            .map(|state| state.value.session.clone())
        else {
            return;
        };
        let (folder, title) = self.claim_of(&session);
        let Some(state) = self.state.sessions.get_mut(session_id) else {
            return;
        };
        state.run = Some(Run {
            accepted: true,
            resumes_at_reset,
            ..Run::new(run_id.clone())
        });
        let _ = self.switches.claim(&folder, session_id, &title);
        self.wake_started(session_id);
        let runtime = self.runtime.entry(session_id.to_owned()).or_default();
        runtime.park_timer = None;
        if let Some(process) = runtime.process.as_mut() {
            process.run_id = run_id.clone();
        }
        self.activate_grant(session_id, &run_id);
    }

    async fn start_process(&mut self, session: Session, run_id: String, config: TurnConfig) {
        let session_id = session.id.clone();
        if self.stale_process(&session_id, &session).await {
            self.park(&session_id);
        }
        let runtime = self.runtime.entry(session_id).or_default();
        runtime.park_timer = None;
        let (after, after_park) = match &mut runtime.process {
            Some(Process {
                state: ProcessState::Parking | ProcessState::Opening { park: true, .. },
                ended,
                parked,
                ..
            }) => (Some(ended.clone()), parked.clone()),
            Some(process) => {
                process.run_id = run_id;
                return;
            }
            None => (None, None),
        };
        let fork_from = self.resolve_fork_source(&session.id).await;
        self.open(session, run_id, config, fork_from, after, after_park);
    }

    pub(super) async fn resolve_fork_source(&mut self, session_id: &str) -> Option<ResumeRef> {
        let source = {
            let state = self.state.sessions.get(session_id)?;
            let source = state.fork_source.clone()?;
            let session = &state.value.session;
            if session.harness != source.harness
                || session.provider_session_id.is_some()
                || session.handoff.is_some()
                || session.worktree_removed
            {
                if let Some(state) = self.state.sessions.get_mut(session_id) {
                    state.fork_source = None;
                }
                return None;
            }
            source
        };
        let orig_id = source.session_id.clone();
        let in_memory_busy = self.wake_held(&orig_id)
            || self.state.sessions.get(&orig_id).is_some_and(|orig| {
                orig.run.is_some()
                    || orig.value.status == SessionStatus::Running
                    || orig.value.session.busy
            });
        if in_memory_busy {
            if let Some(state) = self.state.sessions.get_mut(session_id) {
                state.fork_source = None;
            }
            return None;
        }
        let orig = match self.state.sessions.get(&orig_id) {
            Some(orig) if !self.history_shed(&orig_id) => Some(orig.value.clone()),
            _ => SessionStore::read(&self.store, move |conn| SessionStore::find(conn, &orig_id))
                .await
                .ok()
                .flatten(),
        };
        let valid = orig.is_some_and(|orig| {
            orig.status != SessionStatus::Running
                && !orig.session.busy
                && orig.session.harness == source.harness
                && orig.session.provider_session_id.as_deref() == Some(source.conversation.as_str())
                && decide::fork_fingerprint(&orig.session.blocks) == source.fingerprint
        });
        if valid {
            Some(ResumeRef(source.conversation))
        } else {
            if let Some(state) = self.state.sessions.get_mut(session_id) {
                state.fork_source = None;
            }
            None
        }
    }

    pub(super) fn open(
        &mut self,
        session: Session,
        run_id: String,
        config: TurnConfig,
        fork_from: Option<ResumeRef>,
        after: Option<CancellationToken>,
        after_park: Option<CancellationToken>,
    ) {
        let process = self.next_id();
        let session_id = &session.id;
        let Some(state) = self.state.sessions.get_mut(session_id) else {
            return;
        };
        state.live = true;
        state.native_policy = None;
        state.native_jobs = 0;
        state.native_agents = 0;
        let instructions = Some(app_instructions(
            &session,
            state.value.app,
            state.value.agent_mode,
        ));
        let objectives_delivered = state.objectives_delivered.clone();
        let rotation_target = self.rotations.google_target(&session, &run_id);
        let resume_required = idle_compaction::maintenance(&state.value);
        let grant = self.open_grant(session_id);
        let resume = decide::resumable(&session).cloned().map(ResumeRef);
        let restore = resume.as_ref().map(|_| RestoreState {
            task_lists: session
                .blocks
                .iter()
                .filter_map(|block| match &**block {
                    Block::Tasks(tasks) => Some(tasks.clone()),
                    _ => None,
                })
                .collect(),
        });
        let ended = CancellationToken::new();
        let stop = CancellationToken::new();
        let edits = self.edit_gate(session_id);
        let owner = lifecycle::session_owner(&self.outbox, SessionId(session_id.to_owned()));
        self.runtime
            .entry(session_id.to_owned())
            .or_default()
            .process = Some(Process {
            id: process,
            responses_pending: 0,
            last_signal: None,
            harness: session.harness,
            applied: None,
            login: ProcessLogin::default(),
            resume_account: None,
            run_id,
            forked: fork_from.is_some(),
            state: ProcessState::Opening {
                park: false,
                stop: stop.clone(),
            },
            ended: ended.clone(),
            parked: None,
            foreign: None,
            native: Default::default(),
        });
        let expected_stamp = if resume_required {
            self.idle_stamp(session_id)
        } else {
            None
        };
        let leaf = self.leaf(session_id);
        let opening = Opening {
            expected_stamp,
            resume_required,
            session,
            resume,
            fork_from,
            rotation_target,
            config,
            instructions,
            objectives_delivered,
            grant,
            restore,
            media: Arc::clone(&self.media),
            edits,
            process,
            after,
            after_park,
            unwritten: self.unwritten.clone(),
            ended,
            stop,
            owner,
            leaf,
        };
        run::open(Arc::clone(&self.launcher), opening, self.outbox.clone());
    }

    pub(super) async fn kick(&mut self, session_id: &str, kickoff: Kickoff) {
        if self.settle_deferred(session_id) {
            return;
        }
        let Some(kickoff) = self.ensure_before(session_id, kickoff) else {
            return;
        };
        let Some(mut kickoff) = self.prepare_before(session_id, kickoff) else {
            return;
        };
        if self.foreign_running(session_id) {
            if let Some(runtime) = self.runtime.get_mut(session_id) {
                runtime.kickoff = Some(kickoff);
            }
            return;
        }
        let Some((process, harness)) = self.open_process(session_id) else {
            if let Some(runtime) = self.runtime.get_mut(session_id) {
                runtime.kickoff = Some(kickoff);
            }
            return;
        };
        let Some(run_id) = self.running(session_id).map(|run| run.id.clone()) else {
            return;
        };
        let automatic = self
            .state
            .sessions
            .get(session_id)
            .is_some_and(|state| idle_compaction::maintenance(&state.value));
        if automatic && self.idle_dispatch_safe(session_id).await.is_err() {
            boxed(|| self.settle(session_id, TurnOutcome::Completed)).await;
            return;
        }
        let mut handed = false;
        if let Kickoff::Submit(input) = &mut kickoff {
            if self.has_unaccepted_report_turn(session_id, &run_id) {
                match boxed(|| self.revalidate_primary_submit(session_id, &run_id, input)).await {
                    super::report_dispatch::PrimarySubmit::Ready => {}
                    super::report_dispatch::PrimarySubmit::Reprepare => {
                        boxed(|| self.kick(session_id, kickoff)).await;
                        return;
                    }
                    super::report_dispatch::PrimarySubmit::Aborted => return,
                }
            }
            handed = decide::hand_over_fresh(&mut self.state, session_id, &run_id, input);
            if let Some(runtime) = self.runtime.get_mut(session_id) {
                runtime.prepared = Some(input.clone());
            }
            self.context_into(session_id, &run_id, input).await;
        }
        self.activate_grant(session_id, &run_id);
        let instructions = self.state.sessions.get(session_id).map(|state| {
            app_instructions(
                &state.value.session,
                state.value.app,
                state.value.agent_mode,
            )
        });
        let objectives = self.state.sessions.get(session_id).and_then(|state| {
            minicode_transcript::agent_app::format_objectives(
                &state
                    .value
                    .objectives
                    .iter()
                    .map(|objective| objective.text.as_str())
                    .collect::<Vec<_>>(),
            )
        });
        if matches!(kickoff, Kickoff::Submit(_))
            && self.running(session_id).is_some_and(|run| run.edit)
            && let Err(error) = self
                .edit_reached(session_id, &run_id, EditStage::Submitting)
                .await
        {
            self.save_failed(session_id, &error);
            return;
        }
        let now = self.clock.now_ms();
        let stamped = decide::stamp_turn(&mut self.state, session_id, &run_id, |turn| {
            turn.dispatched_at.get_or_insert(now);
        });
        if (stamped || handed)
            && boxed(|| self.apply(session_id, decide::saves_now()))
                .await
                .is_err()
        {
            return;
        }
        tracing::info!(
            event = "turn.dispatched",
            outcome = match &kickoff {
                Kickoff::Submit(_) => "submit",
                Kickoff::Compact(_) => "compact",
                Kickoff::Rewind { .. } => "rewind",
            },
            session_id,
            turn_id = run_id.as_str(),
            harness = self.harness_of(session_id),
            process,
        );
        if matches!(kickoff, Kickoff::Rewind { .. }) {
            testing::pause(EDIT_BEFORE_REWIND);
        }
        let (session, outbox) = (session_id.to_owned(), self.outbox.clone());
        self.answers_due += 1;
        let span = run::harness_span(session_id, self.harness_of(session_id));
        span.in_scope(|| match kickoff {
            Kickoff::Submit(input) => {
                let stop = CancellationToken::new();
                self.runtime
                    .entry(session_id.to_owned())
                    .or_default()
                    .submit_stop = Some((run_id, stop.clone()));
                run::submit(harness, input, stop, session, process, outbox)
            }
            Kickoff::Compact(config) => {
                let op = if automatic {
                    SessionControl::IdleCompact {
                        config,
                        instructions,
                        objectives,
                    }
                } else {
                    SessionControl::Compact {
                        config,
                        instructions,
                        objectives,
                    }
                };
                let lost = |reason| Ok(ControlOutcome::Compaction(Admission::Unknown { reason }));
                run::control(harness, op, outbox, lost, move |outcome| {
                    CoreMsg::Compacted {
                        session_id: session,
                        process,
                        run_id,
                        outcome,
                    }
                });
            }
            Kickoff::Rewind {
                provider_turn_id,
                input,
                original,
            } => {
                let op = SessionControl::Rewind { provider_turn_id };
                let lost = |reason| Ok(ControlOutcome::RewindUncertain { reason });
                run::control(harness, op, outbox, lost, move |outcome| CoreMsg::Rewound {
                    session_id: session,
                    process,
                    run_id,
                    outcome,
                    input,
                    original,
                });
            }
        });
    }

    pub(super) fn keep_question_open(&mut self, session_id: &str, request: RequestId) {
        let (Some((_, harness)), Some(run)) =
            (self.open_process(session_id), self.running(session_id))
        else {
            return;
        };
        let (session, run_id) = (session_id.to_owned(), run.id.clone());
        let op = SessionControl::KeepQuestionOpen {
            request_id: request,
        };
        let lost = |message| Err(HarnessError::Failed { message });
        run::control(harness, op, self.outbox.clone(), lost, move |outcome| {
            CoreMsg::QuestionKept {
                session_id: session,
                run_id,
                outcome,
            }
        });
    }

    pub(super) fn forget(&mut self, session_id: &str) {
        self.grants.forget(session_id);
        let Some(process) = self.runtime.get_mut(session_id).and_then(|runtime| {
            runtime.park_timer = None;
            runtime.process.as_mut()
        }) else {
            return;
        };
        let ProcessState::Open(harness) = &process.state else {
            return;
        };
        let harness = Arc::clone(harness);
        process.state = ProcessState::Parking;
        run::close(harness);
    }

    pub(super) async fn check_background_work(
        &self,
        session_id: &str,
        outcome: &decide::AdmitOutcome,
    ) -> Result<(), SessionError> {
        let starts = outcome
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::StartRun { .. }));
        let tasks = self.background_work(session_id);
        let Some((_, harness)) = self
            .open_process(session_id)
            .filter(|_| starts && tasks > 0)
        else {
            return Ok(());
        };
        let next = &outcome.next;
        let instructions = app_instructions(&next.session, next.app, next.agent_mode);
        let in_place = outcome.effects.iter().all(|effect| match effect {
            Effect::Submit(input) | Effect::Rewind { input, .. } => {
                !harness.replaces_process(&input.config, input.instructions.as_deref())
            }
            Effect::Compact(config) => !harness.replaces_process(config, Some(&instructions)),
            _ => true,
        });
        if in_place && !self.stale_process(session_id, &next.session).await {
            return Ok(());
        }
        Err(SessionError::BackgroundWorkRunning(tasks))
    }

    async fn stale_process(&self, session_id: &str, session: &Session) -> bool {
        let Some(Process {
            state: ProcessState::Open(_),
            harness,
            applied: Some(applied),
            ..
        }) = self
            .runtime
            .get(session_id)
            .and_then(|runtime| runtime.process.as_ref())
        else {
            return false;
        };
        if *harness != session.harness {
            return true;
        }
        match self.launcher.applied_config(session).await {
            Ok(mut next) => {
                next.grant = self.granted(session_id);
                next.disable_builtin_subagents |= self.leaf(session_id);
                needs_reopen(applied, &next)
            }
            Err(error) => {
                tracing::warn!(
                    event = "sessions.reopen",
                    subsystem = "sessions",
                    outcome = "error",
                    session = %session_id,
                    "cannot tell how a new process would launch, so the warm one serves: {error}"
                );
                false
            }
        }
    }

    pub(super) fn park(&mut self, session_id: &str) {
        let Some(runtime) = self.runtime.get_mut(session_id) else {
            return;
        };
        runtime.park_timer = None;
        let Some(process) = runtime.process.as_mut() else {
            return;
        };
        if let ProcessState::Opening { park, stop } = &mut process.state {
            *park = true;
            if self.state.closing {
                stop.cancel();
            }
            return;
        }
        let ProcessState::Open(harness) = &process.state else {
            return;
        };
        let harness = Arc::clone(harness);
        process.state = ProcessState::Parking;
        let parked = CancellationToken::new();
        process.parked = Some(parked.clone());
        let parking = run::Parking {
            session_id: session_id.to_owned(),
            process: process.id,
            harness: process.harness,
            unwritten: self.unwritten.clone(),
            parked,
        };
        run::park(harness, parking, self.outbox.clone());
    }

    pub(super) async fn relaunch(&mut self, session_id: &str, process: u64, run_id: &str) -> bool {
        let cancelled = self.running(session_id).is_none_or(|run| run.cancelled);
        let Some(runtime) = self.runtime.get_mut(session_id) else {
            return false;
        };
        let current = runtime
            .process
            .as_ref()
            .is_some_and(|current| current.id == process);
        if self.state.closing
            || cancelled
            || !current
            || runtime.relaunched.as_deref() == Some(run_id)
        {
            return false;
        }
        let Some(input) = runtime
            .prepared
            .take()
            .filter(|input| input.run_id == run_id)
        else {
            return false;
        };
        runtime.relaunched = Some(run_id.to_owned());
        if let Some(Process {
            state: ProcessState::Open(harness),
            ..
        }) = runtime.process.take()
        {
            tokio::spawn(async move { harness.close().await });
        }
        if self.drop_process(session_id) {
            let _ = self.apply(session_id, decide::saves_quietly()).await;
        }
        let Some(session) = self
            .state
            .sessions
            .get(session_id)
            .map(|state| state.value.session.clone())
        else {
            return false;
        };
        let config = input.config.clone();
        if let Some(runtime) = self.runtime.get_mut(session_id) {
            runtime.kickoff = Some(Kickoff::Submit(input));
        }
        self.start_process(session, run_id.to_owned(), config).await;
        true
    }

    pub(super) fn forget_process(&mut self, session_id: &str) -> bool {
        self.end_wake(session_id);
        self.drop_process(session_id)
    }

    pub(super) fn drop_process(&mut self, session_id: &str) -> bool {
        self.grants.forget(session_id);
        if let Some(runtime) = self.runtime.get_mut(session_id) {
            runtime.process = None;
            runtime.park_timer = None;
            runtime.kickoff = None;
        }
        let now = self.clock.now_ms();
        let Some(state) = self.state.sessions.get_mut(session_id) else {
            return false;
        };
        state.live = false;
        state.native_policy = None;
        state.native_jobs = 0;
        state.native_agents = 0;
        let gone = native::process_gone(&mut state.value.session, now);
        if gone {
            state.pending.fields = true;
        }
        gone
    }
}
