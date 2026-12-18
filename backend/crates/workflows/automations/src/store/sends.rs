use super::*;

pub(crate) fn hold_target(
    tx: &Transaction<'_>,
    id: &str,
    session_id: &str,
    anchor: &CommandId,
    now: i64,
) -> Result<bool, BackendError> {
    let held = transition(
        tx,
        id,
        &[AutomationRunStatus::Running],
        AutomationRunStatus::Running,
        Some(session_id),
        None,
        now,
    )?;
    Ok(held.is_some() && record_send(tx, id, session_id, anchor)?)
}

pub(crate) fn held_sends(
    tx: &Transaction<'_>,
    session_id: &str,
) -> Result<Vec<(String, String)>, BackendError> {
    tx.prepare_cached(
        "SELECT id, send_command_id FROM automation_runs \
         WHERE status = 'running' AND session_id = ?1 AND send_command_id IS NOT NULL \
         AND json_valid(run) \
         AND CASE WHEN json_valid(run) THEN json_extract(run, '$.environmentId') END IS NULL",
    )
    .map_err(sql)?
    .query_map([session_id], |row| Ok((row.get(0)?, row.get(1)?)))
    .map_err(sql)?
    .collect::<Result<_, _>>()
    .map_err(sql)
}

pub(super) fn end_sent(
    tx: &Transaction<'_>,
    session_id: &str,
    message_id: &str,
    status: AutomationRunStatus,
    error: Option<&str>,
    now: i64,
) -> Result<Vec<String>, BackendError> {
    let mut changed = Vec::new();
    for (id, anchor) in held_sends(tx, session_id)? {
        let run = run(tx, &id)?;
        if anchor != message_id
            && waiting_id(&run, session_id, &anchor)?.as_deref() != Some(message_id)
        {
            continue;
        }
        if let Some(ended) = transition(
            tx,
            &id,
            &[AutomationRunStatus::Running],
            status,
            None,
            error,
            now,
        )? {
            changed.push(ended.automation_id);
        }
    }
    Ok(changed)
}

pub(crate) fn steer_delivered(
    tx: &Transaction<'_>,
    session_id: &str,
    message_id: &str,
    now: i64,
) -> Result<Vec<String>, BackendError> {
    end_sent(
        tx,
        session_id,
        message_id,
        AutomationRunStatus::Succeeded,
        None,
        now,
    )
}

pub(crate) fn steer_lost(
    tx: &Transaction<'_>,
    session_id: &str,
    message_id: &str,
    now: i64,
) -> Result<Vec<String>, BackendError> {
    end_sent(
        tx,
        session_id,
        message_id,
        AutomationRunStatus::Failed,
        Some(STEER_UNCERTAIN),
        now,
    )
}

pub(crate) fn queue_discarded(
    tx: &Transaction<'_>,
    session_id: &str,
    queue_id: &str,
    now: i64,
) -> Result<Vec<String>, BackendError> {
    end_sent(
        tx,
        session_id,
        queue_id,
        AutomationRunStatus::Cancelled,
        Some(QUEUED_MESSAGE_REMOVED),
        now,
    )
}

pub(crate) fn fail_dropped_targets(
    tx: &Transaction<'_>,
    session_id: &str,
    queued: &[&str],
    now: i64,
) -> Result<Vec<String>, BackendError> {
    let mut changed = Vec::new();
    for (id, anchor) in held_sends(tx, session_id)? {
        if queued.contains(&anchor.as_str()) {
            requeued(tx, session_id, &anchor)?;
            continue;
        }
        let run = run(tx, &id)?;
        if !matches!(
            locate(tx, &run, session_id, &anchor, queued)?,
            Some(TargetMessage::Removed)
        ) {
            continue;
        }
        if let Some(failed) = transition(
            tx,
            &id,
            &[AutomationRunStatus::Running],
            AutomationRunStatus::Failed,
            None,
            Some(QUEUED_MESSAGE_REMOVED),
            now,
        )? {
            changed.push(failed.automation_id);
        }
    }
    Ok(changed)
}

pub(crate) fn confirm_queued(
    tx: &Transaction<'_>,
    id: &str,
    queue_id: &CommandId,
) -> Result<(), BackendError> {
    let mut run = super::run(tx, id)?;
    if run.status != AutomationRunStatus::Running || run.queued_as.is_some() {
        return Ok(());
    }
    run.queued_as = Some(queue_id.0.clone());
    write_run(tx, &run)
}

pub(crate) fn requeued(
    tx: &Transaction<'_>,
    session_id: &str,
    anchor: &str,
) -> Result<(), BackendError> {
    let ids: Vec<String> = tx
        .prepare_cached(
            "SELECT id FROM automation_runs \
             WHERE session_id = ?1 AND send_command_id = ?2 \
             AND status = 'running' AND json_valid(run) \
             AND CASE WHEN json_valid(run) THEN json_extract(run, '$.environmentId') END IS NULL",
        )
        .map_err(sql)?
        .query_map([session_id, anchor], |row| row.get(0))
        .map_err(sql)?
        .collect::<Result<_, _>>()
        .map_err(sql)?;
    for id in ids {
        let mut run = run(tx, &id)?;
        if run.queued_as.is_none() && !first_turn(&run, session_id, anchor)? {
            continue;
        }
        run.queued_as = Some(anchor.to_owned());
        write_run(tx, &run)?;
        let next = CommandId(queued_turn_anchor(session_id, anchor));
        record_send(tx, &id, session_id, &next)?;
    }
    Ok(())
}

pub(crate) fn record_send(
    tx: &Transaction<'_>,
    id: &str,
    session_id: &str,
    send_command_id: &CommandId,
) -> Result<bool, BackendError> {
    let recorded = tx
        .prepare_cached(
            "UPDATE automation_runs SET send_command_id = ?3 \
             WHERE id = ?1 AND status = 'running' AND session_id = ?2",
        )
        .map_err(sql)?
        .execute(params![id, session_id, send_command_id.0])
        .map_err(sql)?;
    Ok(recorded > 0)
}

pub(crate) struct TurnEnd<'a> {
    pub state: TurnState,
    pub error: Option<&'a str>,
    pub stopping: bool,
}

pub(crate) fn settle_turn(
    tx: &Transaction<'_>,
    environment_id: Option<&str>,
    session_id: &str,
    anchor: &str,
    end: TurnEnd<'_>,
    now: i64,
) -> Result<Vec<String>, BackendError> {
    let TurnEnd {
        state,
        error,
        stopping,
    } = end;
    let Some(status) = run_status_of(state) else {
        return Ok(Vec::new());
    };
    let ids = sent_runs(tx, environment_id, session_id, anchor)?;
    let mut changed = Vec::new();
    for id in ids {
        if stopping && state == TurnState::Interrupted {
            let run = run(tx, &id)?;
            if run.queued_as.is_some() || first_turn(&run, session_id, anchor)? {
                continue;
            }
        }
        if let Some(run) = transition(
            tx,
            &id,
            &[AutomationRunStatus::Running],
            status,
            Some(session_id),
            error,
            now,
        )? {
            super::super::followups::settled(tx, &run, environment_id, session_id)?;
            changed.push(run.automation_id);
        }
    }
    Ok(changed)
}

pub(crate) fn continue_runs(
    tx: &Transaction<'_>,
    environment_id: Option<&str>,
    session_id: &str,
    anchor: &str,
    fallback: &TurnFallback,
    queue_id: &str,
) -> Result<Vec<String>, BackendError> {
    let mut changed = Vec::new();
    for id in sent_runs(tx, environment_id, session_id, anchor)? {
        let mut run = run(tx, &id)?;
        run.fallbacks.push(fallback.clone());
        run.queued_as = Some(queue_id.to_owned());
        write_run(tx, &run)?;
        let continued = CommandId(fallback.continued_as.clone());
        if record_send(tx, &id, session_id, &continued)? {
            changed.push(run.automation_id);
        }
    }
    Ok(changed)
}

pub(super) fn sent_runs(
    tx: &Transaction<'_>,
    environment_id: Option<&str>,
    session_id: &str,
    anchor: &str,
) -> Result<Vec<String>, BackendError> {
    tx.prepare_cached(
        "SELECT id FROM automation_runs \
         WHERE status = 'running' AND session_id = ?1 AND send_command_id = ?2 AND json_valid(run) \
         AND CASE WHEN json_valid(run) THEN json_extract(run, '$.environmentId') END IS ?3",
    )
    .map_err(sql)?
    .query_map(params![session_id, anchor, environment_id], |row| {
        row.get(0)
    })
    .map_err(sql)?
    .collect::<Result<_, _>>()
    .map_err(sql)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemoteWatch {
    pub run_id: String,
    pub environment_id: String,
    pub session_id: String,
    pub anchor: String,
    pub app: AppId,
}

pub(crate) fn remote_watches(conn: &Connection) -> Result<Vec<RemoteWatch>, BackendError> {
    let mut statement = conn
        .prepare_cached(
            "SELECT r.id, CASE WHEN json_valid(r.run) THEN json_extract(r.run, '$.environmentId') END, \
             r.session_id, r.send_command_id, a.app \
             FROM automation_runs r JOIN automations a ON a.id = r.automation_id \
             WHERE r.status = 'running' \
             AND CASE WHEN json_valid(r.run) THEN json_extract(r.run, '$.environmentId') END IS NOT NULL \
             AND r.session_id IS NOT NULL AND r.send_command_id IS NOT NULL \
             ORDER BY r.created_at, r.id",
        )
        .map_err(sql)?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .map_err(sql)?;
    let mut watches = Vec::new();
    for row in rows {
        let (run_id, environment_id, session_id, anchor, app) = row.map_err(sql)?;
        let app = app.parse().map_err(|_| {
            BackendError::new(
                ErrorCode::Internal,
                format!("run {run_id}'s automation has a malformed app {app:?}"),
            )
        })?;
        watches.push(RemoteWatch {
            run_id,
            environment_id,
            session_id,
            anchor,
            app,
        });
    }
    Ok(watches)
}

pub(crate) fn fail_watched(
    tx: &Transaction<'_>,
    watch: &RemoteWatch,
    error: &str,
    now: i64,
) -> Result<Option<String>, BackendError> {
    let watched = tx
        .prepare_cached(
            "SELECT 1 FROM automation_runs WHERE id = ?1 AND status = 'running' \
             AND session_id = ?2 AND send_command_id = ?3 \
             AND CASE WHEN json_valid(run) THEN json_extract(run, '$.environmentId') END IS ?4",
        )
        .map_err(sql)?
        .exists(params![
            watch.run_id,
            watch.session_id,
            watch.anchor,
            watch.environment_id
        ])
        .map_err(sql)?;
    if !watched {
        return Ok(None);
    }
    let failed = transition(
        tx,
        &watch.run_id,
        &[AutomationRunStatus::Running],
        AutomationRunStatus::Failed,
        Some(&watch.session_id),
        Some(error),
        now,
    )?;
    Ok(failed.map(|run| run.automation_id))
}

pub(crate) fn run_status_of(state: TurnState) -> Option<AutomationRunStatus> {
    match state {
        TurnState::Settled => Some(AutomationRunStatus::Succeeded),
        TurnState::Stopped => Some(AutomationRunStatus::Cancelled),
        TurnState::Interrupted => Some(AutomationRunStatus::Interrupted),
        TurnState::Failed => Some(AutomationRunStatus::Failed),
        TurnState::Idle | TurnState::Submitted | TurnState::Running | TurnState::Unknown => None,
    }
}
