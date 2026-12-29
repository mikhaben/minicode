use super::*;

pub(crate) fn settle(
    state: &CoreState,
    session_id: &str,
    outcome: &TurnOutcome,
    now: i64,
) -> Decision {
    let Some(current) = state.sessions.get(session_id) else {
        return Decision::default();
    };
    let Some(run) = &current.run else {
        return Decision::default();
    };
    let mut next = current.clone();
    let mut changed = stop_streaming(&mut next.value.session, now);
    changed.fields = true;
    let cancelled = run.cancelled || *outcome == TurnOutcome::Cancelled;
    let stopped = run.cancelled;
    let interrupted = state.closing && !stopped;
    let failing = matches!(
        outcome,
        TurnOutcome::Failed { .. } | TurnOutcome::FailedBy { .. }
    ) || run.failure.is_some();
    let open_tools_end = if cancelled || interrupted || run.storage_failed {
        Some("cancelled")
    } else if failing {
        Some("failed")
    } else {
        None
    };
    if let Some(status) = open_tools_end
        && let Some(from) = recorded_turn_block(&next.value.session.blocks, &run.id)
    {
        changed.merge(end_open_tools(&mut next.value.session, from, status, false));
    }
    if interrupted
        && !run.storage_failed
        && let Some(message) = run.requeue.clone()
        && let Some(withdrawn) = withdraw(&mut next.value, &run.id, message)
    {
        let (withdrawn, save) = withdrawn.into_parts();
        changed.merge(withdrawn);
        next.pending.merge(changed);
        next.run = None;
        let effects = vec![Effect::ReleaseLease, save, Effect::Publish, Effect::Park];
        return Decision {
            next: Some(next),
            effects,
        };
    }
    if ((cancelled && !run.forced && !interrupted) || outcome.auth_required())
        && let Some(limit) = next.value.session.usage_limit.as_mut()
        && limit.resume_at_reset
    {
        limit.resume_at_reset = false;
    }
    next.unknown_reset_auto_guard &= crate::store::keeps_unknown_reset_auto_guard(&next.value);
    if run.forced
        && run.resumes_at_reset
        && next.value.session.usage_limit.is_none()
        && let Some(head) = next.value.session.queued_messages.first()
    {
        next.resume_carried_to = Some(queue::drain_command_id(session_id, &head.id).0);
    }
    let auth_required = outcome.auth_required();
    let limited = next
        .value
        .session
        .usage_limit
        .as_ref()
        .is_some_and(|limit| limit.account_block.is_none())
        && !auth_required;
    let failed = match outcome {
        TurnOutcome::Failed { message, .. } | TurnOutcome::FailedBy { message, .. } => {
            Some(message)
        }
        TurnOutcome::Completed | TurnOutcome::Cancelled => None,
    }
    .filter(|_| !limited);
    let run_failure = run.failure.as_ref().filter(|_| !limited);
    let marks = NoticeMarks {
        auth_required,
        start_timed_out: outcome.start_timed_out(),
    };
    let (status, notice) = if interrupted {
        (
            SessionStatus::Interrupted,
            Some((
                BACKEND_INTERRUPT_MESSAGE,
                NoticeKind::Interrupt,
                NoticeMarks::default(),
            )),
        )
    } else if run.storage_failed {
        (
            SessionStatus::Interrupted,
            Some((
                STORAGE_FAILED_MESSAGE,
                NoticeKind::Error,
                NoticeMarks::default(),
            )),
        )
    } else {
        let unseen = failed.filter(|message| {
            run_failure != Some(*message)
                && (auth_required || !turn_said(&next.value.session, message))
        });
        let notice = unseen
            .filter(|_| !cancelled)
            .map(|message| (message.as_str(), NoticeKind::Error, marks));
        (SessionStatus::Idle, notice)
    };
    next.value.status = status;
    if let Some((text, kind, marks)) = notice {
        let block = notice_block(text, kind, marks);
        changed.ids.push(block.id().to_owned());
        next.value.session.blocks.push(Arc::new(block));
    }
    let error = failed.or(run_failure).cloned();
    let unavailable = run.unavailable.or_else(|| outcome.unavailable());
    let unanswered = outcome.unanswered();
    let outcome = LatestTurn {
        ended_at: Some(now),
        ..ended_turn(
            &run.id,
            status == SessionStatus::Interrupted,
            cancelled,
            error.clone(),
        )
    };
    if let Some(index) = recorded_turn_block(&next.value.session.blocks, &run.id)
        && let Some(id) = record_turn(&mut next.value.session, index, outcome)
    {
        changed.ids.push(id);
    }
    if status == SessionStatus::Idle
        && !cancelled
        && let Some(reason) = unavailable
        && let Some(continued) = if unanswered {
            fallback::continue_unanswered(state, current, &mut next, &run.id, reason)
        } else {
            fallback::fall_back(state, current, &mut next, &run.id, reason)
        }
    {
        changed.merge(continued);
    }
    let stopped_by_agent =
        recorded_turn_block(&next.value.session.blocks, &run.id).is_some_and(|index| {
            matches!(
                &*next.value.session.blocks[index],
                Block::User(UserBlock {
                    turn: Some(turn),
                    ..
                }) if turn
                    .stopped_by
                    .as_deref()
                    .is_some_and(|actor| actor.kind == ActorKind::Agent)
            )
        });
    queue::turn_ended(&mut next.value.session);
    if stopped && !run.forced && !stopped_by_agent {
        queue::pause(&mut next.value.session);
    }
    let drains = (!stopped || run.forced || (run.drain_after_pause && stopped_by_agent))
        && !state.closing
        && !run.storage_failed
        && !next.value.session.queued_messages.is_empty();
    next.pending.merge(changed);
    next.run = None;
    let switched = configure::turn_harness(&next.value.session)
        .is_some_and(|harness| harness != next.value.session.harness);
    let background = next.background_work() > 0;
    let keep_warm = !state.closing
        && !run.storage_failed
        && (background
            || (!switched && (cancelled || (failed.is_none() && run_failure.is_none()))));
    let event = SaveEvent::Settled { error, cancelled };
    let mut effects = vec![
        Effect::ReleaseLease,
        Effect::Persist { event },
        Effect::Publish,
        if keep_warm {
            Effect::SchedulePark
        } else {
            Effect::Park
        },
    ];
    if drains {
        effects.push(Effect::Drain);
    }
    Decision {
        effects,
        next: Some(next),
    }
}

pub(crate) fn interrupt_recovered(
    value: &HostSession,
    requeue: Option<QueuedMessage>,
    steers: HashMap<String, QueuedMessage>,
    stopped: bool,
) -> (HostSession, ChangedBlocks, Option<Effect>) {
    let mut next = value.clone();
    let mut changed = stop_streaming(&mut next.session, value.updated_at);
    if !next.session.background_tasks.is_empty() {
        next.session.background_tasks.clear();
        next.session.background_agents = 0;
        changed.fields = true;
    }
    if let Some(from) = value
        .run_id
        .as_deref()
        .and_then(|run_id| recorded_turn_block(&next.session.blocks, run_id))
    {
        changed.merge(end_open_tools(&mut next.session, from, "cancelled", true));
    }
    if let Some(run_id) = &value.run_id {
        changed.merge(requeue_unsent_steers(&mut next.session, run_id, &steers));
        if !stopped
            && let Some(message) = requeue
            && let Some(withdrawn) = withdraw(&mut next, run_id, message)
        {
            let (withdrawn, save) = withdrawn.into_parts();
            changed.merge(withdrawn);
            return (next, changed, Some(save));
        }
    }
    queue::turn_ended(&mut next.session);
    changed.fields = true;
    next.status = if stopped {
        SessionStatus::Idle
    } else {
        SessionStatus::Interrupted
    };
    if let Some(run_id) = &value.run_id
        && let Some(index) = recorded_turn_block(&next.session.blocks, run_id)
        && let Some(id) = record_turn(
            &mut next.session,
            index,
            LatestTurn {
                ended_at: Some(value.updated_at),
                ..ended_turn(run_id, !stopped, stopped, None)
            },
        )
    {
        changed.ids.push(id);
    }
    if stopped {
        if let Some(limit) = next.session.usage_limit.as_mut() {
            limit.resume_at_reset = false;
        }
        let stopped_by_agent = value.app == AppId::MINICODE
            && last_turn_block(&next.session.blocks).is_some_and(|index| {
                let Block::User(input) = &*next.session.blocks[index] else {
                    return false;
                };
                input
                    .turn
                    .as_ref()
                    .and_then(|turn| turn.stopped_by.as_deref())
                    .is_some_and(|actor| actor.kind == ActorKind::Agent)
            });
        if !stopped_by_agent {
            queue::pause(&mut next.session);
        }
        return (next, changed, None);
    }
    let notice = notice_block(
        BACKEND_INTERRUPT_MESSAGE,
        NoticeKind::Interrupt,
        NoticeMarks::default(),
    );
    changed.ids.push(notice.id().to_owned());
    next.session.blocks.push(Arc::new(notice));
    (next, changed, None)
}

pub(crate) fn edit_recovered(
    value: &HostSession,
    pending: PendingEdit,
    steers: HashMap<String, QueuedMessage>,
) -> Option<(HostSession, ChangedBlocks)> {
    recorded_turn_block(&value.session.blocks, &pending.run_id)?;
    let (mut next, mut changed) = if value.status == SessionStatus::Running {
        let (next, changed, _) = interrupt_recovered(value, None, steers, false);
        (next, changed)
    } else {
        (value.clone(), fields_changed())
    };
    let (text, kind) = if pending.stage == EditStage::Submitting {
        (EDIT_UNCERTAIN_MESSAGE, NoticeKind::Error)
    } else {
        let session = &mut next.session;
        let turn = recorded_turn_block(&session.blocks, &pending.run_id)?;
        let actor = match &*session.blocks[turn] {
            Block::User(user) => user.actor.clone(),
            _ => None,
        };
        session.blocks.truncate(turn);
        changed
            .ids
            .extend(pending.tail.iter().map(|block| block.id().to_owned()));
        session.blocks.extend(pending.tail);
        session.queued_messages.insert(
            0,
            QueuedMessage {
                actor,
                ..pending.message
            },
        );
        queue::pause_for_edit(session);
        next.run_id = latest_run(session);
        next.status = SessionStatus::Idle;
        (EDIT_LOST_MESSAGE, NoticeKind::Error)
    };
    let notice = notice_block(text, kind, NoticeMarks::default());
    changed.ids.push(notice.id().to_owned());
    next.session.blocks.push(Arc::new(notice));
    Some((next, changed))
}

pub(crate) fn held_edit_recovered(value: &HostSession) -> Option<(HostSession, ChangedBlocks)> {
    let held = |message: &SendingMessage| {
        message.method == SendingMethod::EditLastTurn && message.refused.is_none()
    };
    if !value.session.sending.iter().any(held) {
        return None;
    }
    let mut next = value.clone();
    let session = &mut next.session;
    let (edits, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut session.sending)
        .into_iter()
        .partition(held);
    session.sending = rest;
    let mut queue: Vec<QueuedMessage> = edits
        .into_iter()
        .map(|edit| QueuedMessage {
            id: edit.id,
            text: edit.text,
            attachments: edit.attachments,
            note_card: edit
                .presentation
                .as_ref()
                .and_then(|shown| shown.note_card.clone()),
            ci_context: edit.presentation.and_then(|shown| shown.ci_context),
            follow_up: None,
            ..QueuedMessage::default()
        })
        .collect();
    queue.append(&mut session.queued_messages);
    session.queued_messages = queue;
    queue::pause_for_edit(session);
    let notice = notice_block(EDIT_LOST_MESSAGE, NoticeKind::Error, NoticeMarks::default());
    let changed = ChangedBlocks {
        ids: vec![notice.id().to_owned()],
        ..fields_changed()
    };
    session.blocks.push(Arc::new(notice));
    Some((next, changed))
}

pub(crate) const MAX_AUTO_CONTINUES: usize = 3;

pub(crate) const AUTO_CONTINUE_FRESH_MS: i64 = 12 * 60 * 60 * 1000;

fn withdraw(value: &mut HostSession, run_id: &str, message: QueuedMessage) -> Option<Withdrawn> {
    let session = &mut value.session;
    let index = recorded_turn_block(&session.blocks, run_id)?;
    let Block::User(UserBlock {
        turn: Some(turn), ..
    }) = &*session.blocks[index]
    else {
        return None;
    };
    if turn.dispatched_at.is_some() {
        return None;
    }
    session.blocks.remove(index);
    let anchor = message.id.clone();
    session.queued_messages.insert(0, message);
    session.queue_status = session.queue_status.or(Some(QueueStatus::Active));
    value.run_id = latest_run(session);
    value.status = SessionStatus::Idle;
    Some(Withdrawn {
        changed: fields_changed(),
        anchor,
    })
}

fn latest_run(session: &Session) -> Option<String> {
    session
        .blocks
        .iter()
        .rev()
        .find_map(|block| match &**block {
            Block::User(UserBlock {
                turn: Some(turn), ..
            }) => Some(turn.run_id.clone()),
            _ => None,
        })
}

pub(crate) struct Withdrawn {
    changed: ChangedBlocks,
    anchor: String,
}

impl Withdrawn {
    pub(crate) fn into_parts(self) -> (ChangedBlocks, Effect) {
        let save = Effect::PersistRequeued {
            anchor: self.anchor,
        };
        (self.changed, save)
    }
}

pub(crate) fn withdraw_rejected(
    state: &CoreState,
    session_id: &str,
    run_id: &str,
    message: QueuedMessage,
) -> Decision {
    let Some(current) = state.sessions.get(session_id) else {
        return Decision::default();
    };
    let value = &current.value;
    let blocks = &value.session.blocks;
    let untouched = current.run.is_none()
        && value.status == SessionStatus::Interrupted
        && value.run_id.as_deref() == Some(run_id);
    let Some(index) = recorded_turn_block(blocks, run_id).filter(|index| {
        untouched && *index + 2 == blocks.len() && is_interrupt_notice(&blocks[index + 1])
    }) else {
        return Decision::default();
    };
    let mut next = current.clone();
    let session = &mut next.value.session;
    session.blocks.truncate(index + 1);
    if let Block::User(UserBlock {
        turn: Some(turn), ..
    }) = Arc::make_mut(&mut session.blocks[index])
    {
        turn.dispatched_at = None;
    }
    let Some(withdrawn) = withdraw(&mut next.value, run_id, message) else {
        return Decision::default();
    };
    let (withdrawn, save) = withdrawn.into_parts();
    next.pending.merge(withdrawn);
    Decision {
        next: Some(next),
        effects: vec![save, Effect::Publish],
    }
}

fn requeue_unsent_steers(
    session: &mut Session,
    run_id: &str,
    envelopes: &HashMap<String, QueuedMessage>,
) -> ChangedBlocks {
    let Some(turn) = recorded_turn_block(&session.blocks, run_id) else {
        return ChangedBlocks::default();
    };
    let unsent: Vec<QueuedMessage> = session.blocks[turn + 1..]
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user)
                if !user.draft
                    && user.turn.is_none()
                    && user.started_at.is_none()
                    && user.dispatched_at.is_none() =>
            {
                if let Some(message) = envelopes.get(&user.id) {
                    return Some(message.clone());
                }
                if user.note_card.is_some() {
                    return None;
                }
                Some(QueuedMessage {
                    id: user.id.clone(),
                    text: user.text.clone(),
                    attachments: user.attachments.clone(),
                    ci_context: user.ci_context.clone(),
                    agent_messages: user.agent_messages.clone(),
                    actor: user.actor.clone(),
                    ..QueuedMessage::default()
                })
            }
            _ => None,
        })
        .collect();
    if unsent.is_empty() {
        return ChangedBlocks::default();
    }
    steer::requeue(session, unsent)
}

pub(crate) fn can_auto_continue(value: &HostSession, now: i64) -> bool {
    if value.archived || crate::core::idle_compaction::maintenance(value) {
        return false;
    }
    let blocks = &value.session.blocks;
    let Some(notice) = blocks.len().checked_sub(1) else {
        return false;
    };
    let Some(turn) = turn_before(blocks, notice).filter(|_| is_interrupt_notice(&blocks[notice]))
    else {
        return false;
    };
    let fresh = matches!(&*blocks[turn], Block::User(UserBlock { started_at: Some(started), .. })
        if now - started < AUTO_CONTINUE_FRESH_MS);
    value.status == SessionStatus::Interrupted
        && resumable(&value.session).is_some()
        && value.session.cwd != "~"
        && fresh
        && interrupted_continues(&value.session, turn) < MAX_AUTO_CONTINUES
}

fn interrupted_continues(session: &Session, mut turn: usize) -> usize {
    let blocks = &session.blocks;
    let mut count = 0;
    while let Some(notice) = turn.checked_sub(1)
        && is_interrupt_notice(&blocks[notice])
        && blocks[turn].id() == continue_command_id(&session.id, blocks[notice].id())
    {
        count += 1;
        let Some(earlier) = turn_before(blocks, notice) else {
            break;
        };
        turn = earlier;
    }
    count
}

pub(crate) fn is_interrupt_notice(block: &Block) -> bool {
    matches!(block, Block::System(SystemBlock { text, .. }) if text == BACKEND_INTERRUPT_MESSAGE)
}

fn turn_before(blocks: &[Arc<Block>], at: usize) -> Option<usize> {
    last_turn_block(&blocks[..at])
}

pub(crate) fn resumable(session: &Session) -> Option<&String> {
    session
        .provider_session_id
        .as_ref()
        .filter(|_| !session.worktree_removed)
}

pub(super) fn turn_config(models: &ModelOverlay, session: &Session) -> TurnConfig {
    TurnConfig {
        model: Some(native_model_id(models, &session.model)).filter(|native| !native.is_empty()),
        model_settings: session.model_settings.clone(),
        runtime_mode: session.runtime_mode,
    }
}

pub(crate) fn open_config(models: &ModelOverlay, session: &Session) -> TurnConfig {
    turn_config(models, session)
}

pub(crate) fn continue_command_id(session_id: &str, notice_block_id: &str) -> String {
    hex::encode(Sha256::digest(format!(
        "continue:{session_id}:{notice_block_id}"
    )))
}
