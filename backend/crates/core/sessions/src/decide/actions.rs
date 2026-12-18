use super::*;

pub(crate) fn stopper(ctx: &CommandContext) -> Actor {
    match &ctx.grant {
        Some(grant) => Actor::agent(&grant.session_id),
        None if ctx.user_origin => Actor::user(),
        None => Actor::daemon(),
    }
}

pub(crate) fn stamp_stopped_by(
    session: &mut Session,
    current: &SessionState,
    actor: Actor,
) -> Option<String> {
    let run_id = current.run.as_ref().map(|run| run.id.as_str())?;
    let index = recorded_turn_block(&session.blocks, run_id)?;
    let Block::User(user) = Arc::make_mut(&mut session.blocks[index]) else {
        return None;
    };
    let turn = user.turn.as_mut()?;
    if turn.stopped_by.is_some() {
        return None;
    }
    turn.stopped_by = Some(Box::new(actor));
    Some(user.id.clone())
}

pub(super) fn record_action(
    state: &CoreState,
    cmd: &ParsedCommand,
    ctx: &CommandContext,
    next: &HostSession,
) -> Option<ActionFact> {
    if !ctx.user_origin || ctx.grant.is_some() {
        return None;
    }
    let before = &state.sessions.get(&next.session.id)?.value.session;
    let action = match cmd {
        ParsedCommand::Configure(_) => {
            let changes = setting_changes(before, &next.session);
            if changes.is_empty() {
                return None;
            }
            let boundary =
                last_turn_block(&before.blocks).map(|at| before.blocks[at].id().to_owned());
            ActionDetail::Configure { changes, boundary }
        }
        ParsedCommand::QueueRemove(remove) => {
            let removed = before
                .queued_messages
                .iter()
                .find(|queued| queued.id == remove.queue_id)?;
            let messages: Vec<AgentMessage> = removed
                .agent_messages
                .iter()
                .filter(|message| {
                    matches!(
                        message.kind,
                        AgentMessageKind::Task | AgentMessageKind::Message
                    )
                })
                .cloned()
                .collect();
            if messages.is_empty() {
                return None;
            }
            ActionDetail::Discard {
                messages,
                uncertain: before.uncertain_queue_ids.contains(&removed.id),
            }
        }
        ParsedCommand::EditLastTurn(_) => {
            let kept: HashSet<&str> = next.session.blocks.iter().map(|block| block.id()).collect();
            let messages: Vec<AgentMessage> = before
                .blocks
                .iter()
                .filter(|block| !kept.contains(block.id()))
                .filter_map(|block| match &**block {
                    Block::User(user) => Some(&user.agent_messages),
                    _ => None,
                })
                .flatten()
                .filter(|message| {
                    matches!(
                        message.kind,
                        AgentMessageKind::Task | AgentMessageKind::Message
                    )
                })
                .cloned()
                .collect();
            if messages.is_empty() {
                return None;
            }
            ActionDetail::Edited { messages }
        }
        ParsedCommand::QueueResume(_) => {
            let exchange_id = next
                .session
                .blocks
                .iter()
                .rev()
                .find(|block| block.id() == ctx.command_id.0)
                .and_then(|block| match &**block {
                    Block::User(user) => user.turn.as_ref()?.provenance.as_ref(),
                    _ => None,
                })
                .map(|provenance| provenance.exchange_id.clone())?;
            ActionDetail::Resume { exchange_id }
        }
        ParsedCommand::Reset(_) => ActionDetail::Reset,
        _ => return None,
    };
    Some(ActionFact {
        subject: next.session.id.clone(),
        actor: Actor::user(),
        operation: ctx.command_id.0.clone(),
        action,
    })
}

pub(super) fn setting_changes(before: &Session, after: &Session) -> Vec<SettingChange> {
    let mut changes = Vec::new();
    let mut change = |kind, key: Option<&str>, from: Option<&str>, to: Option<&str>| {
        if from != to {
            changes.push(SettingChange {
                kind,
                key: key.map(str::to_owned),
                from: from.map(str::to_owned),
                to: to.map(str::to_owned),
            });
        }
    };
    change(
        SettingKind::Harness,
        None,
        Some(before.harness.as_str()),
        Some(after.harness.as_str()),
    );
    change(
        SettingKind::Model,
        None,
        Some(&before.model),
        Some(&after.model),
    );
    let mode = |mode: RuntimeMode| {
        serde_json::to_value(mode)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
    };
    change(
        SettingKind::RuntimeMode,
        None,
        mode(before.runtime_mode).as_deref(),
        mode(after.runtime_mode).as_deref(),
    );
    let keys: BTreeSet<&String> = before
        .model_settings
        .keys()
        .chain(after.model_settings.keys())
        .collect();
    for key in keys {
        change(
            SettingKind::ModelSetting,
            Some(key),
            before.model_settings.get(key).map(String::as_str),
            after.model_settings.get(key).map(String::as_str),
        );
    }
    changes
}

pub(super) fn record_inputs(
    state: &CoreState,
    cmd: &ParsedCommand,
    ctx: &CommandContext,
    next: &mut HostSession,
) -> Vec<ActionFact> {
    let mut facts = Vec::new();
    let ids = [
        ctx.steer_block_id.as_deref(),
        Some(ctx.command_id.0.as_str()),
    ];
    for id in ids.into_iter().flatten() {
        let Some(index) = next
            .session
            .blocks
            .iter()
            .rposition(|block| block.id() == id)
        else {
            continue;
        };
        let Block::User(user) = &*next.session.blocks[index] else {
            continue;
        };
        if user.draft || user.actor.is_some() {
            continue;
        }
        let actor = provenance::input_actor(&next.session, user, ctx);
        let continues = if matches!(cmd, ParsedCommand::QueueResume(_))
            || (!ctx.user_origin && user.text == CONTINUE_PROMPT)
            || (user.wake.is_some() && state.awaiting_wake.contains(&next.session.id))
        {
            Continues::Previous
        } else {
            Continues::No
        };
        let provenance = user
            .turn
            .as_ref()
            .filter(|turn| turn.provenance.is_none())
            .map(|_| provenance::turn_provenance(&next.session, index, actor.clone(), continues));
        let Block::User(user) = Arc::make_mut(&mut next.session.blocks[index]) else {
            continue;
        };
        user.actor = Some(Box::new(actor.clone()));
        let started_at = user.started_at;
        let mut exchange = None;
        if let (Some(turn), Some(provenance)) = (user.turn.as_mut(), provenance) {
            exchange = Some(provenance.exchange_id.clone());
            turn.provenance = Some(Box::new(provenance));
            turn.started_at = turn.started_at.or(started_at);
        }
        if !actor.is_user()
            || user.compaction.is_some()
            || matches!(cmd, ParsedCommand::QueueResume(_))
        {
            continue;
        }
        let steered = user.turn.is_none();
        let text = user.text.clone();
        let exchange = exchange.or_else(|| {
            let running = last_turn_block(&next.session.blocks[..index])?;
            let Block::User(turn) = &*next.session.blocks[running] else {
                return None;
            };
            Some(
                turn.turn
                    .as_ref()
                    .and_then(|record| record.provenance.as_ref())
                    .map_or_else(
                        || turn.id.clone(),
                        |provenance| provenance.exchange_id.clone(),
                    ),
            )
        });
        if let Some(exchange_id) = exchange {
            facts.push(ActionFact {
                subject: next.session.id.clone(),
                actor,
                operation: id.to_owned(),
                action: ActionDetail::Message {
                    text,
                    exchange_id,
                    steered,
                },
            });
        }
    }
    facts
}

fn queued_actor(session: &Session, message: &QueuedMessage, ctx: &CommandContext) -> Actor {
    if let Some(actor) = &message.actor {
        return (**actor).clone();
    }
    let sent = UserBlock {
        agent_messages: message.agent_messages.clone(),
        ..UserBlock::default()
    };
    provenance::input_actor(session, &sent, ctx)
}

pub(super) fn stamp_queued_actors(
    state: &CoreState,
    ctx: &CommandContext,
    next: &mut HostSession,
    effects: &mut [Effect],
) {
    let known: HashSet<String> = state
        .sessions
        .get(&next.session.id)
        .map(|current| {
            current
                .value
                .session
                .queued_messages
                .iter()
                .map(|message| message.id.clone())
                .collect()
        })
        .unwrap_or_default();
    let block_actor = |session: &Session, id: &str| {
        session
            .blocks
            .iter()
            .rev()
            .find_map(|block| match &**block {
                Block::User(user) if user.id == id => user.actor.clone(),
                _ => None,
            })
    };
    let session = next.session.clone();
    for message in &mut next.session.queued_messages {
        if message.actor.is_none() && !known.contains(&message.id) {
            let actor = block_actor(&session, &message.id)
                .unwrap_or_else(|| Box::new(queued_actor(&session, message, ctx)));
            message.actor = Some(actor);
        }
    }
    for effect in effects {
        let message = match effect {
            Effect::StartRun {
                requeue: Some(message),
                ..
            } => &mut **message,
            Effect::Steer(request) => &mut request.message,
            _ => continue,
        };
        if message.actor.is_none() {
            let actor = block_actor(&session, &message.id)
                .unwrap_or_else(|| Box::new(queued_actor(&session, message, ctx)));
            message.actor = Some(actor);
        }
    }
}

pub(super) fn record_safe_steers(
    ctx: &CommandContext,
    next: &HostSession,
    effects: &[Effect],
) -> Vec<ActionFact> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::SafeInput { queue_id, block_id } => Some((queue_id, block_id)),
            _ => None,
        })
        .filter_map(|(queue_id, block_id)| {
            let message = next
                .session
                .queued_messages
                .iter()
                .find(|message| message.id == *queue_id)?;
            let actor = queued_actor(&next.session, message, ctx);
            user_steer_fact(&next.session, actor, &message.text, block_id)
        })
        .collect()
}

pub(crate) fn user_steer_fact(
    session: &Session,
    actor: Actor,
    text: &str,
    operation: &str,
) -> Option<ActionFact> {
    if !actor.is_user() {
        return None;
    }
    let running = last_turn_block(&session.blocks)?;
    let Block::User(turn) = &*session.blocks[running] else {
        return None;
    };
    let exchange_id = turn
        .turn
        .as_ref()
        .and_then(|record| record.provenance.as_ref())
        .map_or_else(
            || turn.id.clone(),
            |provenance| provenance.exchange_id.clone(),
        );
    Some(ActionFact {
        subject: session.id.clone(),
        actor,
        operation: operation.to_owned(),
        action: ActionDetail::Message {
            text: text.to_owned(),
            exchange_id,
            steered: true,
        },
    })
}
