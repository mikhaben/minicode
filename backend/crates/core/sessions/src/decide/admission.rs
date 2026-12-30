use super::*;

pub(crate) fn admit(
    state: &CoreState,
    cmd: &ParsedCommand,
    ctx: &CommandContext,
    now: i64,
) -> Result<AdmitOutcome, SessionError> {
    if state.closing {
        return Err(SessionError::Stopping);
    }
    if let Some(undo_ms) = cmd.undo_ms()
        && ctx.sending_id.is_none()
    {
        return sending::hold(state, cmd, ctx, undo_ms, now);
    }
    let command_id = ctx.command_id.0.as_str();
    let mut fork_blobs = Vec::new();
    let mut fork_source = None;
    let (next, changed, mut effects) = match cmd {
        ParsedCommand::Create(create) => admit_create(state, create, ctx, now)?,
        ParsedCommand::SelectWorktree(select) => admit_select(state, select, now)?,
        ParsedCommand::Fork(fork) => {
            let forked = admit_fork(state, fork, ctx, now)?;
            fork_blobs = forked.blobs;
            fork_source = forked.source;
            (forked.next, fields_changed(), vec![Effect::Publish])
        }
        ParsedCommand::Cancel(cancel) => {
            let current = match &cancel.run_id {
                Some(run_id) => running(state, &cancel.session_id, run_id)?,
                None => stoppable(state, &cancel.session_id)?,
            };
            let mut changed = current.pending.clone();
            changed.fields = true;
            let mut next = next_of(current, now);
            if let Some(id) = stamp_stopped_by(&mut next.session, current, stopper(ctx)) {
                changed.ids.push(id);
            }
            (next, changed, vec![Effect::Interrupt, Effect::Publish])
        }
        command => {
            let id = command.session_id().unwrap_or_default();
            let current = loaded(state, id)?;
            let mut next = next_of(current, now);
            let mut changed = current.pending.clone();
            if let Some(queued) = &ctx.queued_message_id {
                dequeue_queued_message(&mut next.session, queued);
                for id in &ctx.queued_report_ids {
                    dequeue_queued_message(&mut next.session, id);
                }
                changed.fields = true;
            }
            if let Some(held) = &ctx.sending_id {
                next.session.sending.retain(|message| message.id != *held);
                changed.fields = true;
            }
            let (made, then) = admit_to(state, current, &mut next, command, ctx, now)?;
            changed.merge(made);
            if next.archived && brings_back(command, &then) {
                next.archived = false;
                next.archived_at = None;
                next.archived_by = None;
                changed.fields = true;
            }
            let mut effects = vec![Effect::Publish];
            effects.extend(then);
            (next, changed, effects)
        }
    };
    let mut next = next;
    crate::core::queue::tidy(&mut next.session);
    crate::core::sending::keep_created_only_while_alone(&mut next.session);
    let mut facts = record_inputs(state, cmd, ctx, &mut next);
    facts.extend(record_safe_steers(ctx, &next, &effects));
    stamp_queued_actors(state, ctx, &mut next, &mut effects);
    facts.extend(record_action(state, cmd, ctx, &next));
    let receipt = CommandReceipt {
        command_id: command_id.to_owned(),
        session_id: next.session.id.clone(),
        revision: next.revision,
    };
    let checks_reservation = matches!(cmd, ParsedCommand::Create(_) | ParsedCommand::Fork(_))
        || matches!(cmd, ParsedCommand::SelectWorktree(select)
            if select.params.session_id != next.session.id)
        || effects.iter().any(|effect| {
            matches!(
                effect,
                Effect::StartRun { .. } | Effect::Steer(_) | Effect::SafeInput { .. }
            )
        });
    let mut uploads = cmd
        .attachments()
        .iter()
        .filter_map(|file| file.blob_id.as_deref())
        .map(|blob| BlobId::parse(blob).map_err(|_| SessionError::AttachmentNotFound(blob.into())))
        .collect::<Result<Vec<_>, _>>()?;
    uploads.extend(fork_blobs);
    Ok(AdmitOutcome {
        next,
        changed,
        receipt,
        effects,
        checks_reservation,
        uploads,
        fork_source,
        facts,
    })
}

fn brings_back(command: &ParsedCommand, effects: &[Effect]) -> bool {
    matches!(
        command,
        ParsedCommand::Send(_)
            | ParsedCommand::Steer(_)
            | ParsedCommand::Queue(_)
            | ParsedCommand::EditLastTurn(_)
    ) || effects.iter().any(|effect| {
        matches!(
            effect,
            Effect::StartRun { .. } | Effect::Steer(_) | Effect::SafeInput { .. }
        )
    })
}

fn admit_to(
    state: &CoreState,
    current: &SessionState,
    next: &mut HostSession,
    command: &ParsedCommand,
    ctx: &CommandContext,
    now: i64,
) -> Result<(ChangedBlocks, Vec<Effect>), SessionError> {
    if matches!(
        command,
        ParsedCommand::Send(_)
            | ParsedCommand::Steer(_)
            | ParsedCommand::Queue(_)
            | ParsedCommand::EditLastTurn(_)
    ) && current
        .value
        .attributes
        .get("module:remote-agents")
        .and_then(|attrs| attrs.get("checkout_released"))
        == Some(&minicode_protocol::sessions::AttrValue::Bool(true))
    {
        return Err(SessionError::Wire(
            BackendError::new(
                ErrorCode::Conflict,
                "This remote child's worktree was released and reused by another session; its \
                 history stays readable, but it cannot start new turns.",
            )
            .with_reason("checkout_released"),
        ));
    }
    let command_id = ctx.command_id.0.as_str();
    match command {
        ParsedCommand::Send(send) => {
            let turn = Turn {
                agent_messages: &ctx.messages,
                wake: ctx.wake.clone(),
                ..intents::sent(state, &current.value.session, send)?
            };
            if ctx.user_origin && !send.refresh_title && intents::compacting_turn(next) {
                return queue::queue(
                    next,
                    &minicode_protocol::sessions::SessionQueueParams {
                        app: send.app,
                        session_id: send.session_id.clone(),
                        text: send.text.clone(),
                        attachments: turn.attachments.to_vec(),
                        presentation: send.presentation.clone(),
                        follow_up: send.follow_up,
                        undo_ms: None,
                    },
                    ctx,
                );
            }
            let continues = !ctx.user_origin && send.text == CONTINUE_PROMPT;
            let requeue = (!continues && ctx.wake.is_none()).then(|| QueuedMessage {
                agent_messages: ctx.messages.clone(),
                ..queued_form(
                    command_id,
                    &send.text,
                    turn.attachments,
                    send.presentation.as_ref(),
                    send.follow_up,
                )
            });
            let mut started = start_turn(state, Some(current), next, turn, command_id, now)?;
            started.requeue = requeue;
            if send.refresh_title && started.title_from.is_none() {
                started.title_from = Some(send.text.clone());
            }
            Ok(started.submitted())
        }
        ParsedCommand::Compact(_) => intents::compact(state, current, next, command_id, now),
        ParsedCommand::EditLastTurn(edit) => {
            intents::edit_last_turn(state, current, next, edit, command_id, now)
        }
        ParsedCommand::Approve(approve) => {
            let current = running(state, &approve.session_id, &approve.run_id)?;
            if !awaits_approval(&current.value.session.blocks, &approve.request_id.0) {
                return Err(SessionError::AlreadyResolved);
            }
            let changed = apply_harness_event(
                &mut next.session,
                &HarnessEvent::ApprovalResolved {
                    request_id: approve.request_id.clone(),
                    decision: approve.decision,
                },
            );
            let decision = match approve.decision {
                ApprovalDecision::Allow => PermissionDecision::Allow,
                _ => PermissionDecision::Deny { message: None },
            };
            let respond = Effect::Respond {
                request: approve.request_id.clone(),
                reply: InteractionReply::Approval(decision),
                record: None,
            };
            Ok((changed, vec![respond]))
        }
        ParsedCommand::Answer(answer) => {
            let current = running(state, &answer.session_id, &answer.run_id)?;
            let asked = current.value.session.pending_question.as_ref();
            let Some(asked) = asked.filter(|question| question.request_id == answer.request_id)
            else {
                return Err(SessionError::AlreadyResolved);
            };
            let reply = checked_reply(state, &asked.questions, &answer.reply)?;
            let record = question_answer_record(
                next.app,
                command_id,
                asked.title.as_deref(),
                None,
                &asked.questions,
                &answer.reply,
                now,
            );
            next.session.pending_question = None;
            let respond = Effect::Respond {
                request: answer.request_id.clone(),
                reply: InteractionReply::Answer(reply),
                record,
            };
            Ok((fields_changed(), vec![respond]))
        }
        ParsedCommand::NativeStop(stop) => {
            let call = native::admit_call(
                &mut next.session,
                &stop.agent_id,
                &stop.execution_id,
                NativeAction::Stop,
                &native_policy(state, current),
                ctx,
                now,
            )?;
            Ok((fields_changed(), vec![Effect::Native(Box::new(call))]))
        }
        ParsedCommand::NativeMessage(message) => {
            let action =
                native::message_action(message.intent, &message.text).ok_or_else(|| {
                    SessionError::InvalidCommand(
                        "a native message's intent is steer or start".into(),
                    )
                })?;
            let call = native::admit_call(
                &mut next.session,
                &message.agent_id,
                &message.execution_id,
                action,
                &native_policy(state, current),
                ctx,
                now,
            )?;
            Ok((fields_changed(), vec![Effect::Native(Box::new(call))]))
        }
        ParsedCommand::NativeApprove(approve) => {
            native::admit_reply(
                &mut next.session,
                &approve.agent_id,
                &approve.execution_id,
                &approve.request_id,
                NativeInteractionKind::Approval,
                ctx,
                now,
            )?;
            let decision = match approve.decision {
                ApprovalDecision::Allow => PermissionDecision::Allow,
                _ => PermissionDecision::Deny { message: None },
            };
            let respond = Effect::NativeRespond {
                operation: ctx.command_id.0.clone(),
                request: approve.request_id.clone(),
                reply: InteractionReply::Approval(decision),
                record: None,
            };
            Ok((fields_changed(), vec![respond]))
        }
        ParsedCommand::NativeAnswer(answer) => {
            let asked = native::admit_reply(
                &mut next.session,
                &answer.agent_id,
                &answer.execution_id,
                &answer.request_id,
                NativeInteractionKind::Question,
                ctx,
                now,
            )?;
            let reply = checked_reply(state, &asked.questions, &answer.reply)?;
            let agent_name = next
                .session
                .native_agents
                .iter()
                .find(|agent| agent.id == answer.agent_id)
                .map(|agent| agent.name.as_str())
                .unwrap_or_default();
            let record = question_answer_record(
                next.app,
                command_id,
                Some(asked.title.as_str()),
                Some((answer.agent_id.as_str(), agent_name)),
                &asked.questions,
                &answer.reply,
                now,
            );
            let respond = Effect::NativeRespond {
                operation: ctx.command_id.0.clone(),
                request: answer.request_id.clone(),
                reply: InteractionReply::Answer(reply),
                record,
            };
            Ok((fields_changed(), vec![respond]))
        }
        ParsedCommand::Configure(configure) => configure::admit(state, current, next, configure),
        ParsedCommand::SetAgentMode(params) => {
            apply_agent_mode(current, next, params.mode)?;
            Ok((fields_changed(), Vec::new()))
        }
        ParsedCommand::AddObjective(params) => {
            check_objectives_session(next)?;
            super::super::command::validate_objectives(
                next.objectives
                    .iter()
                    .map(|objective| objective.text.as_str())
                    .chain(std::iter::once(params.text.as_str())),
            )?;
            next.objectives.push(SessionObjective {
                id: format!("obj-{command_id}"),
                text: params.text.clone(),
                created_at: now,
                updated_at: now,
            });
            Ok((fields_changed(), Vec::new()))
        }
        ParsedCommand::UpdateObjective(params) => {
            check_objectives_session(next)?;
            let position = objective_position(next, &params.objective_id)?;
            super::super::command::validate_objectives(next.objectives.iter().enumerate().map(
                |(index, objective)| {
                    if index == position {
                        params.text.as_str()
                    } else {
                        objective.text.as_str()
                    }
                },
            ))?;
            next.objectives[position].text = params.text.clone();
            next.objectives[position].updated_at = now;
            Ok((fields_changed(), Vec::new()))
        }
        ParsedCommand::RemoveObjective(params) => {
            check_objectives_session(next)?;
            let position = objective_position(next, &params.objective_id)?;
            next.objectives.remove(position);
            Ok((fields_changed(), Vec::new()))
        }
        ParsedCommand::KeepQuestionOpen(keep) => intents::keep_question_open(current, keep),
        ParsedCommand::Draft(draft) => composer::draft(next, draft, command_id),
        ParsedCommand::RemoveDraft(remove) => composer::remove_draft(next, remove),
        ParsedCommand::UsageLimitUpdate(update) => composer::usage_limit(next, update),
        ParsedCommand::Queue(queue) => {
            let (changed, effects) = queue::queue(next, queue, ctx)?;
            let replaces_agent_stop = current.value.status != SessionStatus::Running
                && last_turn_block(&current.value.session.blocks).is_some_and(|index| {
                    matches!(
                        &*current.value.session.blocks[index],
                        Block::User(UserBlock {
                            turn: Some(turn),
                            ..
                        }) if turn.state == TurnState::Stopped
                            && turn.stopped_by.as_deref().is_some_and(|actor| {
                                actor.kind == ActorKind::Agent
                                    && ctx.messages.iter().any(|message| {
                                        message.kind == AgentMessageKind::Task
                                            && !message.queue_after_turn
                                            && message.policy != Some(DeliveryPolicy::Passive)
                                            && actor.session_id.as_deref()
                                                == Some(message.from.as_str())
                                    })
                            })
                    )
                });
            if replaces_agent_stop
                && next.session.queued_messages.len() > 1
                && let Some(position) = next
                    .session
                    .queued_messages
                    .iter()
                    .position(|queued| !queued.agent_messages.is_empty())
                && let Some(inserted) = next.session.queued_messages.pop()
            {
                next.session.queued_messages.insert(position, inserted);
            }
            Ok((changed, effects))
        }
        ParsedCommand::QueueUpdate(update) => queue::update(state, next, update, ctx),
        ParsedCommand::QueueMove(params) => queue::move_message(state, next, params),
        ParsedCommand::QueueRemove(entry) => queue::remove(state, next, entry, ctx),
        ParsedCommand::QueueHold(entry) => queue::hold(state, next, entry, ctx),
        ParsedCommand::QueueRelease(entry) => queue::release(state, next, entry, ctx),
        ParsedCommand::QueueResume(_) => queue::resume(state, current, next, command_id, now),
        ParsedCommand::QueueSteer(entry) => steer::queued(state, next, entry, ctx),
        ParsedCommand::QueueForceSteer(entry) => steer::forced(state, current, next, entry, ctx),
        ParsedCommand::Steer(params) => steer::admit(state, next, params, ctx),
        ParsedCommand::UndoSend(undo) => sending::undo(&current.value, next, undo),
        ParsedCommand::Reset(reset) => admit_reset(next, reset, ctx),
        ParsedCommand::Create(_)
        | ParsedCommand::Cancel(_)
        | ParsedCommand::SelectWorktree(_)
        | ParsedCommand::Fork(_) => Err(SessionError::InvalidCommand(format!(
            "{} is admitted on its own path",
            command.method()
        ))),
    }
}

fn admit_select(
    state: &CoreState,
    select: &SelectWorktree,
    now: i64,
) -> Result<(HostSession, ChangedBlocks, Vec<Effect>), SessionError> {
    let params = &select.params;
    let current = loaded(state, &params.session_id)?;
    let Some(resolved) = &select.resolved else {
        return Err(SessionError::Wire(BackendError::new(
            ErrorCode::Internal,
            "the selection's worktree was not read before it was decided",
        )));
    };
    let (project, value) = (&resolved.project, &current.value);
    if value.project_id != project.id || resolved.switching {
        return Err(selection_busy(
            "session_changed",
            "The session changed; try selecting the working copy again",
        ));
    }
    let queued = !value.session.worktree_removed && !value.session.queued_messages.is_empty();
    if value.status == SessionStatus::Running
        || value.session.busy
        || queued
        || resolved.children_running
    {
        return Err(selection_busy(
            "session_busy",
            "Wait for this session and the sessions it started; clear queued messages before \
             changing working copies",
        ));
    }
    let mut source = value.session.clone();
    source.worktree_cwd = value
        .session
        .worktree_cwd
        .clone()
        .or_else(|| (value.session.cwd != project.cwd).then(|| value.session.cwd.clone()));
    source.cwd.clone_from(&project.cwd);
    let tree = resolved.tree.as_ref();
    if let Some(auto) = &params.auto_worktree_branch
        && (tree.and_then(|tree| tree.branch.as_deref()) != Some(auto.as_str())
            || has_sent_message(&source))
    {
        return Err(selection_refused(
            "auto_worktree_branch_mismatch",
            "Automatic worktree preparation requires its registered branch and an unstarted \
             conversation",
        ));
    }
    let draft_workspace = is_blank_session(&source)
        || (source.workspace_mode.is_some() && source.worktree_cwd.is_none() && !source.busy);
    if tree.is_none() && params.mode == Some(WorkspaceMode::Worktree) && !draft_workspace {
        return Err(selection_refused(
            "workspace_mode_fixed",
            "The conversation's workspace mode is fixed; select another working copy for a new \
             conversation",
        ));
    }
    let fresh_id = SessionId::new().0;
    let mut session = match tree {
        Some(tree) if params.auto_worktree_branch.is_some() => {
            let mut prepared = source.clone();
            prepared.worktree_cwd = Some(tree.path.clone());
            prepared.branch.clone_from(&tree.branch);
            prepared.provider_session_id = None;
            prepared.provider_transcript = None;
            prepared.context = None;
            prepared
        }
        Some(tree) => session_in_worktree(&source, tree, fresh_id),
        None if draft_workspace => source.clone(),
        None => fresh_session(&source, fresh_id, &project.cwd),
    };
    if tree.is_some() {
        session.workspace_mode = None;
        session.worktree_base = None;
    } else {
        let worktree = params.mode == Some(WorkspaceMode::Worktree);
        session.workspace_mode = worktree.then_some(WorkspaceMode::Worktree);
        session.worktree_base = worktree.then(|| {
            params
                .base
                .clone()
                .or_else(|| source.worktree_base.clone())
                .unwrap_or_else(|| "HEAD".to_owned())
        });
        session.worktree_cwd.clone_from(&source.worktree_cwd);
        session.branch = None;
    }
    session.cwd = session
        .worktree_cwd
        .clone()
        .unwrap_or_else(|| project.cwd.clone());
    let auto = tree.and(params.auto_worktree_branch.clone());
    if session.id == value.session.id {
        let moved = session.cwd != value.session.cwd;
        let mut next = next_of(current, now);
        next.status = SessionStatus::Idle;
        if tree.is_some() {
            next.auto_worktree_branch = auto;
        }
        next.session = session;
        let mut changed = current.pending.clone();
        changed.fields = true;
        let mut effects = vec![Effect::Publish];
        if moved {
            effects.push(Effect::Forget);
        }
        return Ok((next, changed, effects));
    }
    let next = HostSession {
        project_id: project.id.clone(),
        app: value.app,
        attributes: Attributes::new(),
        revision: 1,
        run_id: None,
        status: SessionStatus::Idle,
        agent_mode: Some(AgentModeSetting::Orchestrate),
        objectives: Vec::new(),
        created_at: now,
        updated_at: now,
        archived: false,
        archived_at: None,
        archived_by: None,
        seen_at: None,
        checkpoint: None,
        auto_worktree_branch: auto,
        session,
    };
    Ok((next, fields_changed(), vec![Effect::Publish]))
}

fn check_objectives_session(value: &HostSession) -> Result<(), SessionError> {
    if value.session.inbox_ask.is_some() {
        return Err(SessionError::Wire(
            BackendError::new(ErrorCode::BadRequest, "Ask sessions cannot have objectives")
                .with_reason("ask_session"),
        ));
    }
    Ok(())
}

fn objective_position(value: &HostSession, id: &str) -> Result<usize, SessionError> {
    value
        .objectives
        .iter()
        .position(|objective| objective.id == id)
        .ok_or_else(|| {
            SessionError::Wire(
                BackendError::new(
                    ErrorCode::NotFound,
                    format!("objective {id} is not on this session"),
                )
                .with_reason("objective_not_found"),
            )
        })
}

fn admit_reset(
    next: &mut HostSession,
    reset: &ResetSession,
    ctx: &CommandContext,
) -> Result<(ChangedBlocks, Vec<Effect>), SessionError> {
    if !ctx.user_origin || ctx.grant.is_some() {
        return Err(SessionError::Wire(
            BackendError::new(ErrorCode::Forbidden, "Only the user resets a session")
                .with_reason("user_only"),
        ));
    }
    if let Some(busy) = reset.busy {
        return Err(selection_busy(
            "session_busy",
            &format!("The session is busy with {busy}; reset it once it is idle"),
        ));
    }
    let notice = notice_block(
        "The conversation was reset. Later turns start a new conversation without what came \
         before.",
        NoticeKind::Reset,
        NoticeMarks::default(),
    );
    let changed = ChangedBlocks {
        ids: vec![notice.id().to_owned()],
        fields: true,
    };
    next.session.blocks.push(Arc::new(notice));
    next.session.provider_session_id = None;
    next.session.provider_transcript = None;
    next.session.handoff = None;
    Ok((changed, vec![Effect::Retire]))
}

fn selection_busy(reason: &'static str, message: &str) -> SessionError {
    SessionError::Wire(BackendError::new(ErrorCode::Busy, message).with_reason(reason))
}

fn selection_refused(reason: &'static str, message: &str) -> SessionError {
    SessionError::Wire(BackendError::new(ErrorCode::BadRequest, message).with_reason(reason))
}

pub(crate) fn apply_agent_mode(
    current: &SessionState,
    next: &mut HostSession,
    mode: AgentModeSetting,
) -> Result<(), SessionError> {
    if AgentMode::of(Some(mode)).is_some() && current.value.session.parent_session_id.is_some() {
        return Err(SessionError::Wire(
            BackendError::new(
                ErrorCode::BadRequest,
                "A session another session started takes no agent access of its own",
            )
            .with_reason("attached_session"),
        ));
    }
    next.agent_mode = Some(mode);
    Ok(())
}

pub(super) fn admit_creation(
    state: &CoreState,
    next: &mut HostSession,
    creation: &NewCreation,
) -> Result<(), SessionError> {
    if creation.kind != CreationKind::Attached {
        return Ok(());
    }
    if creation.depth > MAX_AGENT_DEPTH {
        return Err(SessionError::Wire(
            BackendError::new(
                ErrorCode::LimitExceeded,
                format!(
                    "Attached agents nest too deep: max_agent_depth={MAX_AGENT_DEPTH}, asked for \
                     {}",
                    creation.depth
                ),
            )
            .with_reason("agent_depth"),
        ));
    }
    let live = state
        .sessions
        .values()
        .filter(|child| {
            let session = &child.value.session;
            session.parent_session_id.as_deref() == Some(creation.creator_id.as_str())
                && (child.value.status == SessionStatus::Running
                    || (session.blocks.is_empty() && !child.history_shed))
        })
        .count();
    if live >= MAX_LIVE_CHILDREN {
        return Err(SessionError::Wire(
            BackendError::new(
                ErrorCode::LimitExceeded,
                format!(
                    "Too many attached agents run at once; wait for one to finish: \
                     max_live_children={MAX_LIVE_CHILDREN}, asked for {}",
                    live + 1
                ),
            )
            .with_reason("live_children"),
        ));
    }
    next.session.parent_session_id = Some(creation.creator_id.clone());
    next.agent_mode = Some(if creation.may_orchestrate {
        AgentModeSetting::Orchestrate
    } else {
        AgentModeSetting::Off
    });
    Ok(())
}

pub(crate) fn fields_changed() -> ChangedBlocks {
    ChangedBlocks {
        ids: Vec::new(),
        fields: true,
    }
}

fn admit_create(
    state: &CoreState,
    command: &CreateSession,
    ctx: &CommandContext,
    now: i64,
) -> Result<(HostSession, ChangedBlocks, Vec<Effect>), SessionError> {
    let command_id = ctx.command_id.0.as_str();
    let create = &command.params;
    let project = state
        .projects
        .get(&create.project_id)
        .ok_or_else(|| SessionError::ProjectNotFound(create.project_id.clone()))?;
    if !state.harnesses.contains_key(&create.harness) {
        return Err(SessionError::HarnessUnavailable(create.harness));
    }
    check_model(state, create.harness, &create.model)?;
    let cwd = created_cwd(project, command)?;
    let auto = create.auto_worktree_branch.clone();
    let worktree_cwd = auto.as_ref().map(|_| cwd.clone());
    let presentation = create.presentation.clone().unwrap_or_default();
    let mut next = HostSession {
        project_id: project.id.clone(),
        app: ctx.owner,
        attributes: attributes::created(ctx.owner, &create.attributes, ctx.module.as_ref())?,
        revision: 1,
        run_id: None,
        status: SessionStatus::Idle,
        agent_mode: Some(create.agent_mode.unwrap_or(AgentModeSetting::Orchestrate)),
        objectives: create.objectives.as_ref().map_or_else(Vec::new, |texts| {
            texts
                .iter()
                .enumerate()
                .map(|(index, text)| SessionObjective {
                    id: format!("obj-{command_id}-{index}"),
                    text: text.clone(),
                    created_at: now,
                    updated_at: now,
                })
                .collect()
        }),
        created_at: now,
        updated_at: now,
        archived: false,
        archived_at: None,
        archived_by: None,
        seen_at: None,
        checkpoint: None,
        auto_worktree_branch: auto.clone(),
        session: Session {
            id: SessionId::new().0,
            harness: create.harness,
            model: create.model.clone(),
            model_settings: create.model_settings.clone(),
            runtime_mode: create.runtime_mode,
            title: presentation
                .title
                .clone()
                .unwrap_or_else(|| create.harness.as_str().to_owned()),
            cwd,
            busy: false,
            background_tasks: Vec::new(),
            background_agents: 0,
            native_agents: Vec::new(),
            provider_retry: None,
            pending_agent_messages: Vec::new(),
            queued_messages: Vec::new(),
            sending: Vec::new(),
            queue_status: None,
            queue_pause: None,
            uncertain_queue_ids: Vec::new(),
            editing_queued_message_id: None,
            usage_limit: None,
            provider_session_id: None,
            provider_transcript: None,
            handoff: None,
            context: None,
            linked_work_item: presentation.linked_work_item.clone(),
            pending_question: None,
            branch: auto,
            worktree_cwd,
            workspace_mode: None,
            worktree_base: None,
            worktree_removed: false,
            automation_id: None,
            parent_session_id: None,
            inbox_ask: presentation.inbox_ask.clone(),
            blocks: Vec::new(),
            fallback_disabled: create.fallback_disabled,
            fallback_models: create.fallback_models.clone(),
        },
    };
    if !next.objectives.is_empty() {
        check_objectives_session(&next)?;
    }
    if let Some(creation) = &ctx.creation {
        admit_creation(state, &mut next, creation)?;
    }
    let mut changed = fields_changed();
    let mut effects = vec![Effect::Publish];
    if let Some(message) = &create.initial_message {
        let created = next.session.clone();
        let turn = Turn {
            agent_messages: &ctx.messages,
            ..intents::first(state, &created, message)?
        };
        let requeue = QueuedMessage {
            agent_messages: ctx.messages.clone(),
            ..queued_form(
                command_id,
                &message.text,
                turn.attachments,
                message.presentation.as_ref(),
                None,
            )
        };
        let mut started = start_turn(state, None, &mut next, turn, command_id, now)?;
        started.requeue = Some(requeue);
        let (made, then) = started.submitted();
        changed.merge(made);
        effects.extend(then);
    }
    Ok((next, changed, effects))
}

fn created_cwd(project: &HostProject, command: &CreateSession) -> Result<String, SessionError> {
    match (&command.params.worktree_cwd, &command.selected) {
        (None, _) => Ok(project.cwd.clone()),
        (Some(_), Some(selected)) if selected.project_cwd == project.cwd => {
            Ok(selected.cwd.clone())
        }
        (Some(_), Some(_)) => Err(SessionError::Wire(
            BackendError::new(
                ErrorCode::Conflict,
                "The project's folder changed while its working copy was checked. Try again.",
            )
            .with_reason("project_moved"),
        )),
        (Some(_), None) => Err(SessionError::Wire(BackendError::new(
            ErrorCode::Internal,
            "the session's working copy was not resolved before its creation",
        ))),
    }
}
