use super::*;

#[derive(Debug, Clone)]
pub(crate) struct Turn<'a> {
    pub text: &'a str,
    pub attachments: &'a [Attachment],
    pub prompt: String,
    pub note_card: Option<NoteCard>,
    pub ci_context: Option<String>,
    pub titles: bool,
    pub compaction: Option<Compaction>,
    pub agent_messages: &'a [AgentMessage],
    pub wake: Option<Wake>,
}

pub(crate) struct Started {
    pub changed: ChangedBlocks,
    pub run_id: String,
    pub input: TurnInput,
    pub title_from: Option<String>,
    pub branch_from: Option<String>,
    pub requeue: Option<QueuedMessage>,
    pub resumes_at_reset: bool,
}

pub(super) fn queued_form(
    command_id: &str,
    text: &str,
    attachments: &[Attachment],
    presentation: Option<&MessagePresentation>,
    follow_up: Option<FollowUpBehavior>,
) -> QueuedMessage {
    QueuedMessage {
        id: command_id.to_owned(),
        text: text.to_owned(),
        attachments: attachments.to_vec(),
        note_card: presentation.and_then(|shown| shown.note_card.clone()),
        ci_context: presentation.and_then(|shown| shown.ci_context.clone()),
        follow_up,
        ..QueuedMessage::default()
    }
}

impl Started {
    pub fn submitted(self) -> (ChangedBlocks, Vec<Effect>) {
        let mut effects = vec![Effect::StartRun {
            run_id: self.run_id,
            requeue: self.requeue.map(Box::new),
            resumes_at_reset: self.resumes_at_reset,
        }];
        effects.push(Effect::Submit(self.input));
        let (title, branch) = (self.title_from.is_some(), self.branch_from.is_some());
        if let Some(message) = self.title_from.or(self.branch_from) {
            effects.push(Effect::RequestNaming {
                message,
                title,
                branch,
            });
        }
        (self.changed, effects)
    }
}

pub(crate) fn start_turn(
    state: &CoreState,
    current: Option<&SessionState>,
    next: &mut HostSession,
    turn: Turn<'_>,
    command_id: &str,
    now: i64,
) -> Result<Started, SessionError> {
    let session = &next.session;
    if next.status == SessionStatus::Running {
        return Err(SessionError::AlreadyRunning);
    }
    if session.blocks.iter().any(|block| block.id() == command_id) {
        return Err(SessionError::BlockIdInUse(command_id.to_owned()));
    }
    if !state.harnesses.contains_key(&session.harness) {
        return Err(SessionError::HarnessUnavailable(session.harness));
    }
    if resume_in_use(state, session, current.is_some_and(|current| current.live)) {
        return Err(SessionError::ResumeInUse);
    }
    let attachments = turn_attachments(&state.uploads, turn.attachments)?;
    let first_turn = !has_sent_message(session);
    let product = state
        .harnesses
        .get(&session.harness)
        .map_or("", |harness| harness.display_name.as_str());
    let placeholder = can_replace_session_title(
        &session.title,
        session.harness,
        product,
        session.harness.as_str(),
    );
    let run_id = Uuid::new_v4().to_string();
    let config = turn_config(&state.models, session);
    let hands_over =
        turn.compaction.is_none() && !intents::raw_command(state, session, &turn.prompt);
    let handoff = if hands_over {
        handoff(state, session, next.agent_mode)
    } else {
        None
    };
    let mut prompt = turn.prompt;
    if turn.compaction.is_none()
        && let Some(ask) = &session.inbox_ask
    {
        prompt = inbox_ask_prompt(ask, &prompt);
    }
    let nothing_to_hand_over = hands_over && handoff.is_none() && session.handoff.is_some();
    if let Some((text, _)) = &handoff {
        prompt = with_handoff(text, &prompt);
    }
    let user = Block::User(UserBlock {
        id: command_id.to_owned(),
        text: turn.text.to_owned(),
        attachments: turn.attachments.to_vec(),
        started_at: Some(now),
        turn: Some(running_turn(&run_id)),
        turn_model: Some(turn_model(&state.models, session)),
        note_card: turn.note_card,
        ci_context: turn.ci_context,
        agent_messages: turn.agent_messages.to_vec(),
        handoff: handoff.map(|(_, record)| record),
        wake: turn.wake,
        compaction: turn.compaction,
        ..UserBlock::default()
    });
    let mut changed = fields_changed();
    let said = agent_task_body(turn.agent_messages).unwrap_or(turn.text);
    let title_from = (turn.titles && first_turn && placeholder).then(|| said.to_owned());
    let branch_from =
        (turn.titles && first_turn && next.auto_worktree_branch.is_some()).then(|| said.to_owned());
    if title_from.is_some() {
        next.session.title = title_from_prompt(said, next.session.harness, turn.attachments);
    }
    next.session.blocks.retain(|block| !is_draft(block));
    next.status = SessionStatus::Running;
    next.run_id = Some(run_id.clone());
    next.session.busy = true;
    next.session.pending_question = None;
    let resumes_at_reset = crate::core::usage_resume::resumes(next)
        || current.is_some_and(|current| current.resume_carried_to.as_deref() == Some(command_id));
    next.session.usage_limit = None;
    if nothing_to_hand_over {
        next.session.handoff = None;
    }
    next.session.blocks.push(Arc::new(user));
    changed.merge(ChangedBlocks {
        ids: vec![command_id.to_owned()],
        fields: true,
    });
    let input = TurnInput {
        run_id: run_id.clone(),
        text: prompt,
        attachments,
        config,
        instructions: Some(app_instructions(&next.session, next.app, next.agent_mode)),
        objectives: minicode_transcript::agent_app::format_objectives(
            &next
                .objectives
                .iter()
                .map(|objective| objective.text.as_str())
                .collect::<Vec<_>>(),
        ),
    };
    Ok(Started {
        changed,
        run_id,
        input,
        title_from,
        branch_from,
        requeue: None,
        resumes_at_reset,
    })
}

fn handoff(
    state: &CoreState,
    session: &Session,
    mode: Option<AgentModeSetting>,
) -> Option<(String, TurnHandoff)> {
    let pending = session.handoff.as_ref()?;
    let selection = select(ended_turn_messages(&session.blocks));
    if selection.messages == 0 {
        return None;
    }
    let product = state
        .harnesses
        .get(&pending.from)
        .map_or("", |harness| harness.display_name.as_str());
    let text = format_handoff(&HandoffBlock {
        session_id: &session.id,
        from: pending.from,
        product,
        model: &pending.model,
        conversation: pending.conversation.as_deref(),
        transcript: pending.transcript.as_deref(),
        cli: AgentMode::grant(mode).is_some(),
        selection: &selection,
    });
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let record = TurnHandoff {
        from: pending.from,
        model: pending.model.clone(),
        messages: count(selection.messages),
        omitted: count(selection.omitted),
        reason: pending.reason,
    };
    Some((text, record))
}

pub(crate) fn conversation_lost(state: &mut CoreState, session_id: &str) -> bool {
    let Some(current) = state.sessions.get_mut(session_id) else {
        return false;
    };
    let session = &mut current.value.session;
    let taken = since_reset(&session.blocks).iter().any(|block| {
        matches!(&**block, Block::User(UserBlock { turn: Some(turn), .. })
            if turn.accepted_at.is_some())
    });
    if session.handoff.is_some() || !taken || ended_turn_messages(&session.blocks).is_empty() {
        return false;
    }
    let Some(model) = configure::turn_model(session) else {
        return false;
    };
    session.handoff = Some(SessionHandoff {
        from: model.harness,
        model: model.id.clone(),
        conversation: None,
        transcript: session.provider_transcript.clone(),
        reason: HandoffReason::Fresh,
    });
    current.pending.fields = true;
    true
}

pub(crate) fn hand_over_fresh(
    state: &mut CoreState,
    session_id: &str,
    run_id: &str,
    input: &mut TurnInput,
) -> bool {
    let Some(current) = state.sessions.get(session_id) else {
        return false;
    };
    let session = &current.value.session;
    let Some(index) = recorded_turn_block(&session.blocks, run_id) else {
        return false;
    };
    let Block::User(user) = &*session.blocks[index] else {
        return false;
    };
    if session.handoff.is_none()
        || user.handoff.is_some()
        || user.compaction.is_some()
        || intents::raw_command(state, session, &user.text)
    {
        return false;
    }
    let Some((text, record)) = handoff(state, session, current.value.agent_mode) else {
        return false;
    };
    input.text = with_handoff(&text, &input.text);
    let mut user = user.clone();
    user.handoff = Some(record);
    let Some(current) = state.sessions.get_mut(session_id) else {
        return false;
    };
    current.value.session.blocks[index] = Arc::new(Block::User(user));
    current.pending.merge(ChangedBlocks {
        ids: vec![current.value.session.blocks[index].id().to_owned()],
        fields: false,
    });
    true
}

pub(crate) fn hand_over(state: &mut CoreState, session_id: &str, run_id: &str) -> bool {
    let Some(current) = state.sessions.get_mut(session_id) else {
        return false;
    };
    let session = &mut current.value.session;
    let carried = session.handoff.is_some()
        && recorded_turn_block(&session.blocks, run_id).is_some_and(
            |index| matches!(&*session.blocks[index], Block::User(user) if user.handoff.is_some()),
        );
    if carried {
        session.handoff = None;
        current.pending.fields = true;
    }
    carried
}
