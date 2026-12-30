use super::*;
use minicode_harness::api::InteractionReply;

pub(super) struct RecoveredCancel<'a> {
    run_id: Option<&'a str>,
    command_id: CommandId,
    signature: String,
}

impl SessionCore {
    pub(super) async fn command(
        &mut self,
        command: ParsedCommand,
        mut ctx: CommandContext,
    ) -> Result<CommandReceipt, SessionError> {
        if self.state.closing {
            return Err(SessionError::Stopping);
        }
        if let Some(grant) = &ctx.grant {
            self.check_grant(grant).await?;
        }
        let signature = queue::signature(&command, &ctx);
        if let ParsedCommand::Cancel(cancel) = &command
            && cancel.agents == Some(true)
        {
            return boxed(|| self.stop_all(cancel.clone(), ctx, signature)).await;
        }
        if ctx.sending_id.is_none()
            && let Some(receipt) = self.receipt(&ctx.command_id, &signature).await?
        {
            return Ok(receipt);
        }
        if command.undo_ms().is_some() && ctx.sending_id.is_none() {
            ctx.follow_up = Some(self.follow_up().await);
        }
        if let Some(session_id) = command.session_id() {
            self.check_owner(session_id, ctx.owner).await?;
        }
        let creator = ctx
            .creation
            .as_ref()
            .map(|creation| creation.creator_id.as_str());
        if let Some(session_id) = command.session_id().or(creator)
            && self.lifecycle.retiring.contains(session_id)
        {
            return Err(SessionError::Retiring(session_id.to_owned()));
        }
        self.check_tree_admission(&command, &ctx, creator)?;
        match (&command, command.session_id()) {
            (ParsedCommand::Create(create), _) => {
                self.load_project(&create.params.project_id).await?;
            }
            (_, Some(session_id)) => {
                boxed(|| self.load(session_id)).await?;
                boxed(|| self.flush(session_id)).await?;
            }
            (_, None) => {}
        }
        let mut command = self.steer_or_new_turn(command, &ctx);
        if let ParsedCommand::Cancel(cancel) = &command
            && let Some(revision) = boxed(|| {
                self.settle_left_running(
                    &cancel.session_id,
                    Some(RecoveredCancel {
                        run_id: cancel.run_id.as_deref(),
                        command_id: ctx.command_id.clone(),
                        signature: signature.clone(),
                    }),
                )
            })
            .await?
        {
            return Ok(CommandReceipt {
                command_id: ctx.command_id.0,
                session_id: cancel.session_id.clone(),
                revision,
            });
        }
        if idle_compaction::command_is_maintenance(&ctx.command_id.0) {
            if !matches!(command, ParsedCommand::Compact(_)) || ctx.user_origin {
                return Err(BackendError::new(
                    ErrorCode::BadRequest,
                    "reserved maintenance command id",
                )
                .into());
            }
            self.idle_admission_safe(command.session_id().unwrap_or_default())
                .await?;
        }
        if let Some(id) = command.session_id() {
            if matches!(
                command,
                ParsedCommand::Cancel(_) | ParsedCommand::Configure(_)
            ) {
                self.supersede_rotation(id).await?;
            } else if self
                .state
                .sessions
                .get(id)
                .is_some_and(|state| self.rotation_admission_held(&state.value))
                && matches!(
                    command,
                    ParsedCommand::Send(_)
                        | ParsedCommand::Steer(_)
                        | ParsedCommand::Compact(_)
                        | ParsedCommand::EditLastTurn(_)
                        | ParsedCommand::QueueSteer(_)
                        | ParsedCommand::QueueForceSteer(_)
                )
            {
                return Err(BackendError::new(
                    ErrorCode::Busy,
                    "account rotation is waiting to finish",
                )
                .with_reason("account_rotation_pending")
                .into());
            }
        }
        self.check_not_removing(&command)?;
        self.check_safe_input_command(&command).await?;
        self.check_selection(&mut command).await?;
        self.check_reset(&mut command);
        self.check_fork(&mut command);
        let queued_text = match &mut command {
            ParsedCommand::Send(send) => Some((&send.session_id, &mut send.text)),
            ParsedCommand::Steer(steer) => Some((&steer.session_id, &mut steer.text)),
            _ => None,
        };
        if let Some((session_id, text)) = queued_text {
            boxed(|| self.prepare_queued_reports(session_id, text, &mut ctx)).await?;
        }
        let steered = match &command {
            ParsedCommand::QueueSteer(entry) | ParsedCommand::QueueForceSteer(entry) => self
                .state
                .sessions
                .get(&entry.session_id)
                .and_then(|state| {
                    let queue = &state.value.session.queued_messages;
                    queue.iter().find(|message| message.id == entry.queue_id)
                })
                .map(|message| message.attachments.clone()),
            _ => None,
        };
        let attached = command.attachments();
        media::check_local_files(steered.as_deref().unwrap_or(&attached)).await?;
        let mut outcome = decide::admit(&self.state, &command, &ctx, self.clock.now_ms())?;
        if !ctx.report_batches.is_empty() {
            report_dispatch::remove_projected(
                &mut outcome.next.session.pending_agent_messages,
                &ctx.report_batches,
            );
        }
        let session_id = outcome.receipt.session_id.clone();
        let individual_stop = ctx.user_origin
            && !self.stopping_all
            && ctx.owner == AppId::MINICODE
            && matches!(command, ParsedCommand::Cancel(_));
        if individual_stop && self.running(&session_id).is_some_and(|run| run.cancelled) {
            queue::pause(&mut outcome.next.session);
        }
        if let Some((_, harness)) = self.open_process(&session_id) {
            for effect in &outcome.effects {
                if let Effect::Respond {
                    request,
                    reply: InteractionReply::Answer(reply),
                    ..
                } = effect
                {
                    harness
                        .validate_answer(request, reply)
                        .map_err(|error| SessionError::InvalidCommand(error.to_string()))?;
                }
            }
        }
        if outcome.effects.iter().any(|effect| {
            matches!(
                effect,
                Effect::StartRun { .. } | Effect::Steer(_) | Effect::SafeInput { .. }
            )
        }) && self.rotation_admission_held(&outcome.next)
        {
            return Err(BackendError::new(
                ErrorCode::Busy,
                "account rotation is waiting to finish",
            )
            .with_reason("account_rotation_pending")
            .into());
        }
        self.check_background_work(&session_id, &outcome).await?;
        let mode_before = self
            .state
            .sessions
            .get(&session_id)
            .map(|state| AgentMode::grant(state.value.agent_mode));
        if mode_before.is_some_and(|mode| mode != AgentMode::grant(outcome.next.agent_mode)) {
            self.grants.keep_only(&session_id, None);
        }
        if outcome.checks_reservation {
            let (folder, title) = self.claim_of(&outcome.next.session);
            self.switches.claim(&folder, &session_id, &title)?;
        }
        let (signals, effects): (Vec<Effect>, Vec<Effect>) = outcome
            .effects
            .iter()
            .cloned()
            .partition(|effect| match effect {
                Effect::Interrupt => true,
                Effect::Native(call) => call.action == NativeAction::Stop,
                _ => false,
            });
        boxed(|| self.run_effects(&session_id, signals)).await?;
        let clear_unknown_reset_auto_guard =
            ctx.user_origin && matches!(&command, ParsedCommand::UsageLimitUpdate(_));
        let clear_fork_source = matches!(&command, ParsedCommand::Reset(_));
        let releases = self.pause_releases(&command, &ctx, &outcome);
        let committed = boxed(|| {
            self.commit(
                &ctx,
                signature,
                &outcome,
                clear_unknown_reset_auto_guard,
                clear_fork_source,
                releases.clone(),
            )
        })
        .await;
        self.reports_dirty = true;
        if let Committed::Replayed(receipt) = committed? {
            return Ok(receipt);
        }
        let (released, timers) = self.apply_pause_releases(releases);
        if idle_compaction::command_is_maintenance(&ctx.command_id.0) {
            self.idle_attempted(&session_id);
        }
        if ctx.user_origin && matches!(command, ParsedCommand::Cancel(_)) {
            self.background_news.remove(&session_id);
        }
        if matches!(command, ParsedCommand::Cancel(_)) {
            self.end_wake(&session_id);
        }
        if ctx.user_origin
            && !self.stopping_all
            && outcome
                .effects
                .iter()
                .any(|effect| matches!(effect, Effect::StartRun { .. }))
        {
            self.release_stopped_reports(&outcome.next);
        }
        let state = self
            .state
            .sessions
            .entry(session_id.clone())
            .or_insert_with(|| SessionState::saved(outcome.next.clone()));
        if state.value.session.harness != outcome.next.session.harness
            || state.value.session.provider_session_id != outcome.next.session.provider_session_id
        {
            state.objectives_delivered = None;
        }
        if outcome.fork_source.is_some() {
            state.fork_source = outcome.fork_source;
        } else if clear_fork_source
            || state.value.session.harness != outcome.next.session.harness
            || outcome.next.session.provider_session_id.is_some()
            || outcome.next.session.handoff.is_some()
            || outcome.next.session.worktree_removed
        {
            state.fork_source = None;
        }
        state.saved = outcome.next.clone();
        if individual_stop
            || effects
                .iter()
                .any(|effect| matches!(effect, Effect::StartRun { .. }))
        {
            state.drain_after_pause = false;
        }
        state.value = outcome.next;
        state.pending = ChangedBlocks::default();
        if clear_unknown_reset_auto_guard
            || !crate::store::keeps_unknown_reset_auto_guard(&state.value)
        {
            state.unknown_reset_auto_guard = false;
        }
        if ctx.user_origin
            && self.rotations.saved.contains_key(&session_id)
            && !self.rotation_holds(&session_id)
            && (matches!(command, ParsedCommand::Send(_))
                || matches!(&command, ParsedCommand::UsageLimitUpdate(update) if update.resume_at_reset == Some(true)))
        {
            self.save_continuation(&session_id, None).await?;
        }
        if matches!(&command, ParsedCommand::UsageLimitUpdate(update) if update.dismiss) {
            self.usage_limit_dismissed(&session_id).await?;
        }
        if let ParsedCommand::UsageLimitUpdate(update) = &command
            && let Some(run) = self.running_mut(&session_id)
        {
            run.resumes_at_reset =
                !update.dismiss && update.resume_at_reset.unwrap_or(run.resumes_at_reset);
            if ctx.user_origin {
                if update.dismiss || update.resume_at_reset == Some(false) {
                    run.armed_by_owner = false;
                    run.disarmed_by_owner = true;
                } else if update.resume_at_reset == Some(true) {
                    run.armed_by_owner = true;
                    run.disarmed_by_owner = false;
                }
            }
        }
        self.ring_held_banner(&session_id).await;
        if ctx.queued_message_id.is_some() {
            testing::pause(QUEUE_AFTER_ADMIT);
        }
        let after_release = released.contains(&session_id);
        let effects = boxed(|| self.with_context(&session_id, &ctx, effects, after_release)).await;
        if let Err(error) = boxed(|| self.run_effects(&session_id, effects)).await {
            tracing::error!(
                event = "sessions.admit",
                subsystem = "sessions",
                outcome = "error",
                session = %session_id,
                "an admitted command's effect failed: {error}"
            );
        }
        for id in &released {
            boxed(|| self.release_queue(id)).await;
        }
        if ctx.owner == AppId::MINICODE {
            boxed(|| self.arm_usage_resumes(timers)).await;
        }
        Ok(outcome.receipt)
    }

    pub(super) async fn settle_left_running(
        &mut self,
        session_id: &str,
        cancel: Option<RecoveredCancel<'_>>,
    ) -> Result<Option<u64>, SessionError> {
        match self.load(session_id).await {
            Ok(()) => {}
            Err(SessionError::SessionNotFound(_)) => return Ok(None),
            Err(error) => return Err(error),
        }
        let processless = self
            .runtime
            .get(session_id)
            .is_none_or(|runtime| runtime.process.is_none() && runtime.kickoff.is_none());
        let left_running = self.state.sessions.get(session_id).is_some_and(|state| {
            state.run.is_none() && state.value.status == SessionStatus::Running
        });
        if !(processless && left_running) {
            return Ok(None);
        }
        let Some(current) = self.state.sessions.get(session_id) else {
            return Ok(None);
        };
        if let Some(run_id) = cancel.as_ref().and_then(|cancel| cancel.run_id)
            && current.value.run_id.as_deref() != Some(run_id)
        {
            return Err(SessionError::StaleRun);
        }
        let mut state = current.clone();
        let key = session_id.to_owned();
        let steers = SessionStore::read(&self.store, move |conn| {
            SessionStore::steer_envelopes(conn, &key)
        })
        .await?;
        let (stopped, changed, _) = decide::interrupt_recovered(&state.value, None, steers, true);
        state.value = stopped;
        let settled = SaveEvent::Settled {
            error: None,
            cancelled: true,
        };
        let now = self.clock.now_ms();
        let projections = effects::Projections {
            settled: Arc::clone(&self.settled),
            wakes_again: false,
            stopping: false,
            banner_held: false,
            background_running: false,
            retiring: false,
        };
        let receipt = cancel.map(|cancel| {
            let receipt = CommandReceipt {
                command_id: cancel.command_id.0.clone(),
                session_id: session_id.to_owned(),
                revision: state.saved.revision + 1,
            };
            let also: effects::AlsoWrite = Box::new(move |tx| {
                receipts::record(tx, &cancel.command_id, &cancel.signature, &receipt, now)?;
                Ok(Vec::new())
            });
            also
        });
        effects::persist_and(
            &self.store,
            &mut state,
            &changed,
            &settled,
            now,
            projections,
            &self.agents,
            receipt.map(effects::ExtraWrite::After),
        )
        .await?;
        effects::publish(&self.events, &state);
        let revision = state.saved.revision;
        self.state.sessions.insert(session_id.to_owned(), state);
        tracing::info!(
            event = "turn.settled",
            outcome = "stopped",
            session_id,
            reason = "left_running",
        );
        Ok(Some(revision))
    }

    pub(super) async fn receipt(
        &self,
        command_id: &CommandId,
        signature: &str,
    ) -> Result<Option<CommandReceipt>, SessionError> {
        let (command_id, signature) = (command_id.clone(), signature.to_owned());
        let found = self
            .store
            .read(move |conn| {
                let tx = conn.unchecked_transaction()?;
                Ok(receipts::lookup(&tx, &command_id, &signature))
            })
            .await?;
        Ok(found?)
    }

    async fn commit(
        &self,
        ctx: &CommandContext,
        signature: String,
        outcome: &decide::AdmitOutcome,
        clear_unknown_reset_auto_guard: bool,
        clear_fork_source: bool,
        releases: pause_tree::Releases,
    ) -> Result<Committed, SessionError> {
        let previous = self
            .state
            .sessions
            .get(&outcome.receipt.session_id)
            .map(|state| state.saved.clone());
        let next = outcome.next.clone();
        let changed = outcome.changed.clone();
        let receipt = outcome.receipt.clone();
        let checks_reservation = outcome.checks_reservation;
        let uploads = outcome.uploads.clone();
        let fork_source = outcome.fork_source.clone();
        let requeue = outcome.effects.iter().find_map(|effect| match effect {
            Effect::StartRun { requeue, .. } => Some(requeue.clone()),
            _ => None,
        });
        let pending_edit = outcome.effects.iter().find_map(|effect| match effect {
            Effect::Rewind { pending, .. } => Some(pending.clone()),
            _ => None,
        });
        let steers: Vec<QueuedMessage> = outcome
            .effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Steer(request) => Some(request.message.clone()),
                _ => None,
            })
            .collect();
        let discarded: Vec<String> = outcome
            .effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::QueueDiscarded { queue_id } => Some(queue_id.clone()),
                _ => None,
            })
            .collect();
        let settled = Arc::clone(&self.settled);
        let user_stop = outcome.effects.contains(&Effect::Interrupt);
        let stop_request = ctx.stop_request.clone();
        let blobs = Arc::clone(&self.blobs);
        let command_id = ctx.command_id.clone();
        let now = self.clock.now_ms();
        let agents = self.agents.clone();
        let creation = ctx.creation.clone();
        let batches = ctx.report_batches.clone();
        let facts = outcome.facts.clone();
        let held = ctx.sending_id.is_some();
        let mut committed = SessionStore::write(&self.store, move |tx| {
            if !held && let Some(receipt) = receipts::lookup(tx, &command_id, &signature)? {
                return Ok(Committed::Replayed(receipt));
            }
            if checks_reservation {
                assert_not_reserved(tx)?;
            }
            if idle_compaction::command_is_maintenance(&command_id.0) {
                if let Some(agents) = &agents
                    && !agents.subtree_settled(tx, &next.session.id)?
                {
                    return Err(BackendError::new(
                        ErrorCode::Busy,
                        "descendant work or reports remain",
                    )
                    .into());
                }
                idle_compaction::claim(tx, &next.session.id, &command_id.0, now)?;
            }
            if !uploads.is_empty() {
                let owner = BlobOwner::Session(SessionId(next.session.id.clone()));
                blobs.bind(tx, &uploads, &owner, Some(next.app))?;
            }
            if user_stop
                && let (Some(ledger), Some(previous), Some(request)) =
                    (&agents, &previous, &stop_request)
            {
                ledger.stopped(tx, previous, &next, request)?;
            }
            SessionStore::save(
                tx,
                &next,
                previous.as_ref(),
                &changed,
                &SaveEvent::Changed,
                agents.as_deref(),
            )?;
            if let Some(source) = &fork_source {
                SessionStore::set_fork_source(tx, &next.session.id, Some(source))?;
            } else if clear_fork_source {
                SessionStore::set_fork_source(tx, &next.session.id, None)?;
            }
            pause_tree::save_releases(tx, &releases)?;
            if clear_unknown_reset_auto_guard && crate::store::keeps_unknown_reset_auto_guard(&next)
            {
                SessionStore::set_unknown_reset_auto_guard(tx, &next.session.id, false)?;
            }
            SessionStore::record_unarchive(tx, &next, previous.as_ref(), now)?;
            for fact in &facts {
                if let ActionDetail::Configure { changes, .. } = &fact.action {
                    let change = LastUserChange {
                        changes: changes.clone(),
                        at: now,
                    };
                    SessionStore::set_last_user_change(tx, &fact.subject, &change)?;
                }
            }
            let mut notices = Vec::new();
            if let Some(agents) = &agents {
                if let Some(creation) = &creation {
                    if SessionStore::app(tx, &creation.creator_id)? != Some(next.app) {
                        return Err(SessionError::SessionNotFound(creation.creator_id.clone()));
                    }
                    agents.created(tx, &creation.row(&next.session.id))?;
                }
                if !batches.is_empty() {
                    agents.accepted(tx, &batches)?;
                }
                for fact in &facts {
                    notices.extend(agents.action_committed(tx, fact)?);
                }
            }
            if user_stop && let Some(run_id) = &next.run_id {
                SessionStore::request_user_stop(tx, &next.session.id, run_id)?;
            }
            for message in &steers {
                SessionStore::save_steer_envelope(tx, &next.session.id, message)?;
            }
            if let Some(requeue) = &requeue {
                SessionStore::set_turn_requeue(tx, &next.session.id, requeue.as_deref())?;
                SessionStore::set_pending_edit(tx, &next.session.id, pending_edit.as_deref())?;
            }
            if !held {
                receipts::record(tx, &command_id, &signature, &receipt, now)?;
            }
            let mut after = Vec::new();
            for queue_id in &discarded {
                for projection in settled.iter() {
                    after.extend(projection.queue_discarded(
                        tx,
                        &next.session.id,
                        queue_id,
                        now,
                    )?);
                }
            }
            testing::pause(ADMIT_BEFORE_COMMIT);
            Ok(Committed::Admitted(notices, after))
        })
        .await?;
        if let Committed::Admitted(notices, after) = &mut committed {
            agents::noticed(notices);
            for run in after.drain(..) {
                run();
            }
        }
        Ok(committed)
    }

    fn check_reset(&self, command: &mut ParsedCommand) {
        let ParsedCommand::Reset(reset) = command else {
            return;
        };
        let id = reset.params.session_id.as_str();
        let Some(state) = self.state.sessions.get(id) else {
            return;
        };
        let session = &state.value.session;
        reset.busy = if state.run.is_some()
            || state.value.status == SessionStatus::Running
            || session.busy
        {
            Some("a running turn")
        } else if self.wake_held(id) {
            Some("a turn the harness started")
        } else if !session.queued_messages.is_empty() {
            Some("queued messages")
        } else if !session.sending.is_empty() {
            Some("a send in its undo window")
        } else if session
            .usage_limit
            .as_ref()
            .is_some_and(|limit| limit.resume_at_reset)
            || self.rotations.saved.contains_key(id)
        {
            Some("a pending automatic continuation")
        } else if self.background_work(id) > 0 {
            Some("background work")
        } else if state.native_agents > 0 || running_subagents(session, false) > 0 {
            Some("its own subagents running")
        } else if self.state.awaiting_wake.contains(id) {
            Some("waiting for its subagents to wake it")
        } else {
            None
        };
    }

    fn check_fork(&self, command: &mut ParsedCommand) {
        let ParsedCommand::Fork(fork) = command else {
            return;
        };
        let id = fork.params.session_id.as_str();
        let Some(state) = self.state.sessions.get(id) else {
            return;
        };
        fork.refusal = if self.wake_held(id) {
            Some(crate::command::ForkRefusal::Running)
        } else {
            decide::state_refusal(state)
        };
    }
}
