use super::*;

impl SessionCore {
    pub(super) async fn apply(
        &mut self,
        session_id: &str,
        decision: Decision,
    ) -> Result<(), SessionError> {
        if let Some(next) = decision.next {
            self.state.sessions.insert(session_id.to_owned(), next);
        }
        let result = self.run_effects(session_id, decision.effects).await;
        if let Err(error) = &result {
            self.save_failed(session_id, error);
        }
        result
    }

    pub(super) async fn apply_settling(
        &mut self,
        session_id: &str,
        decision: Decision,
        settling: Option<TurnOutcome>,
    ) -> Result<(), SessionError> {
        let (Some(outcome), Some(next)) = (settling, decision.next.clone()) else {
            return self.apply(session_id, decision).await;
        };
        tracing::info!(
            event = "turn.settled",
            outcome = match &outcome {
                TurnOutcome::Completed => "completed",
                TurnOutcome::Failed { .. } | TurnOutcome::FailedBy { .. } => "failed",
                TurnOutcome::Cancelled => "cancelled",
            },
            session_id,
            turn_id = self.running(session_id).map(|run| run.id.as_str()),
            harness = self.harness_of(session_id),
            auth_required = outcome.auth_required(),
            error_kind = usage_resume::settled_error_kind(&outcome, &next.value).as_deref(),
        );
        if outcome.auth_required()
            && let Err(error) = self.drop_refusal(session_id).await
        {
            self.save_failed(session_id, &error);
        }
        if let Some(fallback) = self
            .running(session_id)
            .and_then(|run| fallback::recorded(&next.value.session, &run.id))
        {
            tracing::info!(
                event = "sessions.fallback",
                session_id,
                reason = ?fallback.reason,
                from_harness = fallback.from.harness.as_str(),
                to_harness = fallback.to.harness.as_str(),
            );
        }
        let mut effects = decision.effects;
        let held = self.wake_held(session_id);
        let drains = held && effects.contains(&Effect::Drain);
        if held {
            effects.retain(|effect| *effect != Effect::Drain);
        }
        let before = self.state.sessions.insert(session_id.to_owned(), next);
        let result = self.run_effects(session_id, effects).await;
        let Err(error) = &result else {
            if held {
                self.replay_foreign(session_id).await;
                if drains && self.running(session_id).is_none() {
                    boxed(|| self.drain(session_id)).await;
                }
            }
            return result;
        };
        tracing::error!(
            event = "sessions.settle",
            subsystem = "sessions",
            outcome = "error",
            session = %session_id,
            "cannot save the end of a turn: {error}"
        );
        if let Some(mut before) = before {
            let closing = self.state.closing;
            let runtime = self.runtime.entry(session_id.to_owned()).or_default();
            match before.run.as_mut() {
                Some(_) if closing => {
                    before.run = None;
                    runtime.lease = None;
                }
                Some(run) => {
                    run.storage_failed = true;
                    if !runtime.settle_retry {
                        runtime.settle_retry = true;
                        let retry = CoreMsg::RetrySettle {
                            session_id: session_id.to_owned(),
                            run_id: run.id.clone(),
                            outcome,
                        };
                        after(RETRY_SETTLE, self.outbox.clone(), retry);
                    }
                }
                None => {}
            }
            self.state.sessions.insert(session_id.to_owned(), before);
        }
        self.park(session_id);
        result
    }

    pub(super) fn save_failed(&mut self, session_id: &str, error: &SessionError) {
        tracing::error!(
            event = "sessions.save",
            subsystem = "sessions",
            outcome = "error",
            session = %session_id,
            "cannot save the session; its harness is stopped: {error}"
        );
        if let Some(run) = self
            .state
            .sessions
            .get_mut(session_id)
            .and_then(|state| state.run.as_mut())
        {
            run.storage_failed = true;
        }
        self.end_stale_grant(session_id);
        self.park(session_id);
    }

    pub(super) async fn run_effects(
        &mut self,
        session_id: &str,
        effects: Vec<Effect>,
    ) -> Result<(), SessionError> {
        let drains = effects.contains(&Effect::Drain);
        let mut effects = effects.into_iter().peekable();
        while let Some(effect) = effects.next() {
            let between = matches!(
                (&effect, effects.peek()),
                (
                    Effect::Persist { .. }
                        | Effect::PersistQuietly
                        | Effect::PersistRequeued { .. }
                        | Effect::PersistDelivered { .. },
                    Some(Effect::Publish)
                ) | (
                    Effect::Publish,
                    Some(
                        Effect::Persist { .. }
                            | Effect::PersistQuietly
                            | Effect::PersistRequeued { .. }
                            | Effect::PersistDelivered { .. }
                    )
                )
            );
            self.run_effect(session_id, effect, drains).await?;
            if between {
                testing::pause_each(FLUSH_BETWEEN_EFFECTS);
            }
        }
        Ok(())
    }

    pub(super) async fn run_effect(
        &mut self,
        session_id: &str,
        effect: Effect,
        drains: bool,
    ) -> Result<(), SessionError> {
        match effect {
            Effect::PersistQuietly => {
                let Some(state) = self.state.sessions.get_mut(session_id) else {
                    return Ok(());
                };
                let (changed, at) = (state.pending.clone(), state.value.updated_at);
                let event = SaveEvent::Changed;
                effects::injected_fault(&event)?;
                boxed(|| effects::persist(&self.store, state, &changed, &event, at, &self.agents))
                    .await?;
                self.reports_dirty = true;
                self.ring_held_banner(session_id).await;
            }
            Effect::PersistRequeued { anchor } => {
                let now = self.clock.now_ms();
                let Some(state) = self.state.sessions.get_mut(session_id) else {
                    return Ok(());
                };
                effects::injected_fault(&SaveEvent::Changed)?;
                let changed = state.pending.clone();
                let settled = Arc::clone(&self.settled);
                boxed(|| {
                    effects::persist_requeued(
                        &self.store,
                        state,
                        &changed,
                        now,
                        &self.agents,
                        settled,
                        anchor,
                    )
                })
                .await?;
                self.reports_dirty = true;
                self.ring_held_banner(session_id).await;
            }
            Effect::PersistDelivered { message_id } => {
                let now = self.clock.now_ms();
                let Some(state) = self.state.sessions.get_mut(session_id) else {
                    return Ok(());
                };
                effects::injected_fault(&SaveEvent::Changed)?;
                let changed = state.pending.clone();
                let settled = Arc::clone(&self.settled);
                boxed(|| {
                    effects::persist_delivered(
                        &self.store,
                        state,
                        &changed,
                        now,
                        &self.agents,
                        settled,
                        message_id,
                    )
                })
                .await?;
                self.reports_dirty = true;
                self.ring_held_banner(session_id).await;
            }
            Effect::QueueDiscarded { .. } => {}
            Effect::Persist { event } => {
                let now = self.clock.now_ms();
                let wake_held = self.wake_held(session_id);
                let drains = drains && self.drain_sends(session_id).await;
                let background_work = self.background_work(session_id);
                let hold_timer = self.next_id();
                let Some(state) = self.state.sessions.get_mut(session_id) else {
                    return Ok(());
                };
                effects::injected_fault(&event)?;
                let goes_on = wake_held || drains || state.native_agents > 0;
                let held = matches!(event, SaveEvent::Settled { .. })
                    && state
                        .value
                        .session
                        .sending
                        .iter()
                        .any(|message| message.refused.is_none());
                let over_background = !goes_on
                    && background_work > 0
                    && matches!(
                        event,
                        SaveEvent::Settled {
                            error: None,
                            cancelled: false,
                        }
                    )
                    && !idle_compaction::maintenance(&state.value);
                if matches!(event, SaveEvent::Settled { .. }) {
                    let holds = (held && !goes_on) || over_background;
                    match state.value.run_id.clone().filter(|_| holds) {
                        Some(run_id) => self.held_banners.insert(
                            session_id.to_owned(),
                            HeldBanner {
                                run_id,
                                background: over_background
                                    .then(|| BackgroundHold::new(hold_timer)),
                            },
                        ),
                        None => self.held_banners.remove(session_id),
                    };
                }
                let projections = effects::Projections {
                    settled: Arc::clone(&self.settled),
                    wakes_again: goes_on || held,
                    stopping: self.state.closing,
                    banner_held: over_background,
                    background_running: false,
                    retiring: self.lifecycle.retiring.contains(session_id),
                };
                let changed = state.pending.clone();
                let wakes_again = projections.wakes_again;
                boxed(|| {
                    effects::persist_projected(
                        &self.store,
                        state,
                        &changed,
                        &event,
                        now,
                        projections,
                        &self.agents,
                    )
                })
                .await?;
                if wakes_again && matches!(event, SaveEvent::Settled { .. }) {
                    self.arm_wake_grace(session_id);
                }
                if over_background {
                    let due = CoreMsg::HeldBannerDue {
                        session_id: session_id.to_owned(),
                        timer: hold_timer,
                    };
                    after(BACKGROUND_BANNER_HOLD, self.outbox.clone(), due);
                }
                self.reports_dirty = true;
                self.ring_held_banner(session_id).await;
            }
            Effect::ArmSending { id, delay_ms } => {
                let due = CoreMsg::SendingDue {
                    session_id: session_id.to_owned(),
                    id,
                    attempt: 0,
                };
                after(Duration::from_millis(delay_ms), self.outbox.clone(), due);
            }
            Effect::DeleteSession { kept_uploads } => {
                let (reply, answer) = oneshot::channel();
                let delete = LifecycleMsg::delete_undone_create(session_id, kept_uploads, reply);
                self.reports_dirty = true;
                boxed(|| self.lifecycle(delete)).await;
                let session = session_id.to_owned();
                tokio::spawn(async move {
                    if let Ok(Err(error)) = answer.await {
                        tracing::warn!(
                            error_kind = %error.cause(),
                            event = "sessions.undo_send",
                            subsystem = "sessions",
                            outcome = "error",
                            session = %session,
                            "cannot delete the session whose first message the user took back: {error}"
                        );
                    }
                });
            }
            Effect::Publish => {
                if let Some(state) = self.state.sessions.get(session_id) {
                    effects::publish(&self.events, state);
                    if let Some(runtime) = self.runtime.get_mut(session_id) {
                        runtime.published_at = Some(tokio::time::Instant::now());
                    }
                }
            }
            Effect::StartRun {
                run_id,
                requeue,
                resumes_at_reset,
            } => {
                let run = Run {
                    requeue: requeue.map(|message| *message),
                    resumes_at_reset,
                    ..Run::new(run_id)
                };
                boxed(|| self.start_run(session_id, run)).await;
            }
            Effect::AdoptRun {
                run_id,
                resumes_at_reset,
            } => {
                self.adopt_run(session_id, run_id, resumes_at_reset);
                let id = session_id.to_owned();
                SessionStore::write(&self.store, move |tx| {
                    SessionStore::set_turn_requeue(tx, &id, None)
                })
                .await?;
            }
            Effect::Submit(input) => boxed(|| self.kick(session_id, Kickoff::Submit(input))).await,
            Effect::Compact(config) => {
                if let Some(run) = self.running_mut(session_id) {
                    run.compacting = true;
                }
                boxed(|| self.kick(session_id, Kickoff::Compact(config))).await;
            }
            Effect::Rewind {
                provider_turn_id,
                input,
                original,
                pending: _,
            } => {
                if let Some(run) = self.running_mut(session_id) {
                    run.edit = true;
                }
                let rewind = Kickoff::Rewind {
                    provider_turn_id,
                    input,
                    original,
                };
                boxed(|| self.kick(session_id, rewind)).await;
            }
            Effect::KeepQuestionOpen { request } => self.keep_question_open(session_id, request),
            Effect::Forget => self.forget(session_id),
            Effect::Retire => {
                self.forget(session_id);
                if self.drop_process(session_id) {
                    let _ = boxed(|| self.apply(session_id, decide::saves_quietly())).await;
                }
            }
            Effect::Respond {
                request,
                reply,
                record,
            } => {
                let after_block_id = self.answer_anchor(session_id);
                let anchored = record.map(|record| AnchoredQuestionAnswer {
                    block_id: record.block_id,
                    after_block_id,
                    answer: record.answer,
                });
                if let Some(process) = self
                    .runtime
                    .get_mut(session_id)
                    .and_then(|runtime| runtime.process.as_mut())
                    && let ProcessState::Open(harness) = &process.state
                {
                    process.responses_pending += 1;
                    run::respond(
                        Arc::clone(harness),
                        request,
                        reply,
                        session_id.to_owned(),
                        process.id,
                        anchored,
                        self.outbox.clone(),
                    );
                }
            }
            Effect::NativeRespond {
                operation,
                request,
                reply,
                record,
            } => {
                let after_block_id = self.answer_anchor(session_id);
                let anchored = record.map(|record| AnchoredQuestionAnswer {
                    block_id: record.block_id,
                    after_block_id,
                    answer: record.answer,
                });
                match self.open_process(session_id) {
                    Some((_, harness)) => run::native_respond(
                        harness,
                        session_id.to_owned(),
                        operation,
                        request,
                        reply,
                        anchored,
                        self.outbox.clone(),
                    ),
                    None => {
                        let gone = NativeAdmission::Refused {
                            reason: minicode_harness::api::NativeRefusal::Unavailable,
                            message: "the session's process is gone".to_owned(),
                        };
                        boxed(|| self.native_admitted(session_id, &operation, &gone, None)).await;
                    }
                }
            }
            Effect::Native(call) => boxed(|| self.native_call(session_id, *call)).await?,
            Effect::Forced => {
                if let Some(run) = self.running_mut(session_id) {
                    run.forced = true;
                }
            }
            Effect::Interrupt => {
                let run_id = self.running_mut(session_id).map(|run| {
                    run.cancelled = true;
                    run.forced = false;
                    run.drain_after_pause = false;
                    run.id.clone()
                });
                let held = run_id.as_deref().is_some_and(|run_id| {
                    if let Some(runtime) = self.runtime.get(session_id) {
                        runtime.stop_submit(run_id);
                    }
                    self.checkpoints.holds(session_id, run_id)
                        || self.preparations.holds(session_id, run_id)
                });
                self.end_stale_grant(session_id);
                self.safe_inputs_stopping(session_id).await;
                if !held && let Some((process, harness)) = self.open_process(session_id) {
                    run::interrupt(
                        harness,
                        session_id.to_owned(),
                        process,
                        run_id,
                        self.outbox.clone(),
                    );
                }
            }
            Effect::ScheduleFlush => {
                let window = Duration::from_millis(FLUSH_MS);
                let runtime = self.runtime.entry(session_id.to_owned()).or_default();
                let quiet = runtime.published_at.is_none_or(|at| at.elapsed() >= window);
                if !runtime.flush_due {
                    if quiet {
                        let _ = boxed(|| self.flush(session_id)).await;
                    } else {
                        runtime.flush_due = true;
                        let flush = CoreMsg::Flush {
                            session_id: session_id.to_owned(),
                        };
                        after(window, self.outbox.clone(), flush);
                    }
                }
            }
            Effect::SchedulePark => self.arm_park(session_id, HARNESS_IDLE_PARK),
            Effect::Park => self.park(session_id),
            Effect::ReleaseLease => {
                if self.running(session_id).is_none() {
                    self.safe_inputs_settled(session_id).await;
                }
                if let Some(runtime) = self.runtime.get_mut(session_id) {
                    runtime.lease = None;
                    runtime.prepared = None;
                    runtime.submit_stop = None;
                }
            }
            Effect::AutoContinue { command_id } => {
                let params = SessionSendParams {
                    session_id: session_id.to_owned(),
                    text: CONTINUE_PROMPT.to_owned(),
                    ..SessionSendParams::default()
                };
                let sent = match (serde_json::to_value(params), self.app_of(session_id).await) {
                    (Ok(params), Ok(owner)) => match parse_command(SessionsSend::NAME, params) {
                        Ok(command) => {
                            let ctx = CommandContext::system(CommandId(command_id), owner);
                            boxed(|| self.command(command, ctx)).await.map(drop)
                        }
                        Err(error) => Err(error),
                    },
                    (_, Err(error)) => Err(error),
                    (Err(error), _) => Err(SessionError::Encode {
                        what: "a continue".to_owned(),
                        source: error,
                    }),
                };
                if let Err(error) = sent {
                    tracing::warn!(
                        event = "sessions.continue",
                        subsystem = "sessions",
                        outcome = "error",
                        session = %session_id,
                        "cannot continue an interrupted turn: {error}"
                    );
                }
            }
            Effect::Drain => boxed(|| self.drain(session_id)).await,
            Effect::Steer(request) => boxed(|| self.steer(session_id, *request)).await,
            Effect::SafeInput { queue_id, block_id } => {
                self.begin_safe_input(session_id, &queue_id, Some(block_id))
                    .await
            }
            Effect::Hold(hold) => self.set_hold(session_id, hold),
            Effect::RequestNaming {
                message,
                title,
                branch,
            } => self.request_naming(session_id, message, title, branch),
        }
        Ok(())
    }

    fn request_naming(&self, session_id: &str, message: String, title: bool, branch: bool) {
        let (Some(naming), Some(state)) = (&self.naming, self.state.sessions.get(session_id))
        else {
            return;
        };
        let value = &state.value;
        let temporary_branch = branch.then(|| value.auto_worktree_branch.clone()).flatten();
        if !title && temporary_branch.is_none() {
            return;
        }
        let session = &value.session;
        naming.request(NamingRequest {
            session_id: session_id.to_owned(),
            message,
            wants_title: title,
            temporary_branch,
            cwd: session.cwd.clone(),
            project_id: value.project_id.clone(),
            harness: session.harness,
            model: session.model.clone(),
            expected_title: session.title.clone(),
        });
    }

    fn answer_anchor(&self, session_id: &str) -> Option<String> {
        self.state
            .sessions
            .get(session_id)
            .and_then(|state| {
                state.value.session.blocks.iter().rev().find(|block| {
                    !matches!(
                        &***block,
                        Block::Approval(approval) if approval.decided.is_none()
                    )
                })
            })
            .map(|block| block.id().to_owned())
    }

    pub(super) async fn record_question_answer(
        &mut self,
        session_id: &str,
        mut anchored: AnchoredQuestionAnswer,
    ) {
        let block_id = anchored.block_id.clone();
        if let Err(error) = self.load(session_id).await {
            tracing::error!(
                event = "sessions.question_answer",
                subsystem = "sessions",
                outcome = "error",
                session = %session_id,
                block_id = %block_id,
                "cannot load session to save accepted question answer: {error}"
            );
            return;
        }
        let now = self.clock.now_ms();
        anchored.answer.answered_at = now;
        let before = {
            let Some(state) = self.state.sessions.get_mut(session_id) else {
                return;
            };
            if state.value.app != AppId::MINICODE {
                return;
            }
            let snapshot = (state.value.session.blocks.clone(), state.pending.clone());
            let changed = minicode_transcript::apply::insert_question_answer(
                &mut state.value.session,
                anchored.block_id,
                anchored.after_block_id.as_deref(),
                anchored.answer,
            );
            if changed.is_empty() {
                return;
            }
            state.pending.merge(changed);
            snapshot
        };
        if let Err(error) = self.apply(session_id, decide::saves_now()).await {
            tracing::error!(
                event = "sessions.question_answer",
                subsystem = "sessions",
                outcome = "error",
                session = %session_id,
                block_id = %block_id,
                "cannot save accepted question answer: {error}"
            );
            if let Some(state) = self.state.sessions.get_mut(session_id) {
                state.value.session.blocks = before.0;
                state.pending = before.1;
            }
        }
    }

    pub(super) async fn titled(
        &mut self,
        session_id: &str,
        expected: &str,
        title: Option<&str>,
        linked: Option<LinkedWorkItem>,
    ) {
        let loaded = match self.load(session_id).await {
            Ok(()) => self.flush(session_id).await,
            Err(error) => Err(error),
        };
        if let Err(SessionError::SessionNotFound(_)) = loaded {
            return;
        }
        if let Err(error) = loaded {
            tracing::warn!(
                event = "sessions.title",
                subsystem = "sessions",
                outcome = "error",
                session = %session_id,
                "cannot apply a generated title: {error}"
            );
            return;
        }
        let decision = decide::named(&self.state, session_id, expected, title, linked);
        let _ = self.apply(session_id, decision).await;
    }
}
