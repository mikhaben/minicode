use super::*;

pub(crate) fn reconcile_local_run(
    tx: &Transaction<'_>,
    expected: &AutomationRun,
    session_exists: Option<bool>,
    now: i64,
) -> Result<bool, BackendError> {
    if session_exists != Some(false)
        || expected.environment_id.is_some()
        || expected.session_id.is_none()
    {
        return Ok(false);
    }
    let current = match run(tx, &expected.id) {
        Ok(run) => run,
        Err(error) if error.code == ErrorCode::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if current.status != AutomationRunStatus::Running
        || current.environment_id.is_some()
        || current.session_id != expected.session_id
    {
        return Ok(false);
    }
    Ok(transition(
        tx,
        &expected.id,
        &[AutomationRunStatus::Running],
        AutomationRunStatus::Cancelled,
        None,
        Some("The run's session was deleted."),
        now,
    )?
    .is_some())
}

pub(crate) fn recover(tx: &Transaction<'_>, now: i64) -> Result<Vec<String>, BackendError> {
    super::super::followups::delete_orphaned_run_sessions(tx, now)?;
    let mut changed = Vec::new();
    for run in unfinished(tx)? {
        if run.status == AutomationRunStatus::Running && run.environment_id.is_none() {
            let (status, error) = match queued_target(tx, &run)? {
                None | Some(TargetMessage::Unsent) => (None, None),
                Some(TargetMessage::Queued) => {
                    confirm_queued(tx, &run.id, &LaunchIds::of(&run)?.send)?;
                    continue;
                }
                Some(TargetMessage::Turn { state, error }) => match run_status_of(state) {
                    Some(status) => (Some(status), error),
                    None if matches!(state, TurnState::Submitted | TurnState::Running) => continue,
                    None => (None, None),
                },
                Some(TargetMessage::Delivered) => (Some(AutomationRunStatus::Succeeded), None),
                Some(TargetMessage::Removed) => (
                    Some(AutomationRunStatus::Failed),
                    Some(QUEUED_MESSAGE_REMOVED.to_owned()),
                ),
            };
            if let Some(status) = status {
                if let Some(ended) = transition(
                    tx,
                    &run.id,
                    &[AutomationRunStatus::Running],
                    status,
                    None,
                    error.as_deref(),
                    now,
                )? {
                    changed.push(ended.automation_id);
                }
                continue;
            }
        }
        if run.status == AutomationRunStatus::Running && run.environment_id.is_some() {
            let observable: bool = tx
                .query_row(
                    "SELECT session_id IS NOT NULL AND send_command_id IS NOT NULL \
                     FROM automation_runs WHERE id = ?1",
                    [&run.id],
                    |row| row.get(0),
                )
                .map_err(sql)?;
            if observable {
                continue;
            }
        }
        let ended = match run.status {
            AutomationRunStatus::Running => transition(
                tx,
                &run.id,
                &[AutomationRunStatus::Running],
                AutomationRunStatus::Interrupted,
                None,
                Some(INTERRUPTED_BY_RESTART),
                now,
            )?,
            AutomationRunStatus::Pending => match cancel_if_off(tx, &run, now)? {
                Some(cancelled) => Some(cancelled),
                None if run.trigger == AutomationRunTrigger::Scheduled => {
                    skip_if_late(tx, &run, now)?
                }
                None if run.trigger == AutomationRunTrigger::Event
                    && run
                        .prompt
                        .as_deref()
                        .is_none_or(|prompt| prompt.trim().is_empty()) =>
                {
                    transition(
                        tx,
                        &run.id,
                        &[AutomationRunStatus::Pending],
                        AutomationRunStatus::Failed,
                        None,
                        Some(EVENT_PROMPT_LOST),
                        now,
                    )?
                }
                None => None,
            },
            _ => None,
        };
        if let Some(ended) = ended {
            changed.push(ended.automation_id);
        }
    }
    promote_all_waiting(tx, now)?;
    Ok(changed)
}

pub(super) enum TargetMessage {
    Queued,
    Delivered,
    Turn {
        state: TurnState,
        error: Option<String>,
    },
    Removed,
    Unsent,
}

pub(super) fn queued_target(
    tx: &Transaction<'_>,
    run: &AutomationRun,
) -> Result<Option<TargetMessage>, BackendError> {
    let anchor: Option<String> = tx
        .query_row(
            "SELECT send_command_id FROM automation_runs WHERE id = ?1",
            [&run.id],
            |row| row.get(0),
        )
        .map_err(sql)?;
    let (Some(session_id), Some(anchor)) = (&run.session_id, anchor) else {
        return Ok(None);
    };
    if run.queued_as.is_none() && !first_turn(run, session_id, &anchor)? {
        return Ok(None);
    }
    let Some(queued) = sessions_tx::queued_ids(tx, session_id)? else {
        return Ok(None);
    };
    let queued: Vec<&str> = queued.iter().map(String::as_str).collect();
    if queued.contains(&anchor.as_str()) {
        requeued(tx, session_id, &anchor)?;
        return Ok(Some(TargetMessage::Queued));
    }
    locate(tx, run, session_id, &anchor, &queued)
}

pub(super) fn first_turn(
    run: &AutomationRun,
    session_id: &str,
    anchor: &str,
) -> Result<bool, BackendError> {
    Ok(queued_turn_anchor(session_id, &LaunchIds::of(run)?.send.0) == anchor)
}

pub(super) fn waiting_id(
    run: &AutomationRun,
    session_id: &str,
    anchor: &str,
) -> Result<Option<String>, BackendError> {
    Ok(match &run.queued_as {
        Some(waiting) => Some(waiting.clone()),
        None if first_turn(run, session_id, anchor)? => Some(LaunchIds::of(run)?.send.0),
        None => None,
    })
}

pub(super) fn locate(
    tx: &Transaction<'_>,
    run: &AutomationRun,
    session_id: &str,
    anchor: &str,
    queued: &[&str],
) -> Result<Option<TargetMessage>, BackendError> {
    let Some(waiting) = waiting_id(run, session_id, anchor)? else {
        return Ok(None);
    };
    if queued.contains(&waiting.as_str()) {
        return Ok(Some(TargetMessage::Queued));
    }
    for block_id in [anchor, waiting.as_str()] {
        if let Some(Block::User(user)) = sessions_tx::block(tx, session_id, block_id)? {
            return Ok(Some(match user.turn {
                Some(turn) => TargetMessage::Turn {
                    state: turn.state,
                    error: turn.error,
                },
                None if user.accepted_at.is_some() => TargetMessage::Delivered,
                None => TargetMessage::Unsent,
            }));
        }
    }
    Ok(Some(if run.queued_as.is_some() {
        TargetMessage::Removed
    } else {
        TargetMessage::Unsent
    }))
}

pub(crate) fn cancel_if_off(
    tx: &Transaction<'_>,
    run: &AutomationRun,
    now: i64,
) -> Result<Option<AutomationRun>, BackendError> {
    if run.trigger == AutomationRunTrigger::Manual
        || get(tx, &run.automation_id)?.definition.enabled
    {
        return Ok(None);
    }
    transition(
        tx,
        &run.id,
        &[AutomationRunStatus::Pending],
        AutomationRunStatus::Cancelled,
        None,
        Some(TURNED_OFF),
        now,
    )
}

pub(crate) fn skip_if_late(
    tx: &Transaction<'_>,
    run: &AutomationRun,
    now: i64,
) -> Result<Option<AutomationRun>, BackendError> {
    if run.trigger != AutomationRunTrigger::Scheduled || run.status != AutomationRunStatus::Pending
    {
        return Ok(None);
    }
    let grace = get(tx, &run.automation_id)?
        .definition
        .missed_run_grace_minutes
        .saturating_mul(MINUTE_MS)
        .saturating_add(MISSED_RUN_SLACK_MS);
    if now.saturating_sub(run.scheduled_for) <= grace {
        return Ok(None);
    }
    let missed = MissedRuns {
        count: 1,
        capped: false,
        first: run.scheduled_for,
        last: run.scheduled_for,
    };
    let message = missed_runs_message(&missed, false, &TimeZone::UTC);
    let Some(mut skipped) = transition(
        tx,
        &run.id,
        &[AutomationRunStatus::Pending],
        AutomationRunStatus::Skipped,
        None,
        Some(&message),
        now,
    )?
    else {
        return Ok(None);
    };
    skipped.missed = Some(missed);
    let json = encode(&skipped.id, &skipped)?;
    tx.prepare_cached("UPDATE automation_runs SET run = ?2 WHERE id = ?1")
        .map_err(sql)?
        .execute(params![skipped.id, json])
        .map_err(sql)?;
    Ok(Some(skipped))
}
