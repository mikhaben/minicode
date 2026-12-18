use super::*;

pub(super) fn new_run(
    automation: &Automation,
    trigger: AutomationRunTrigger,
    at: i64,
    now: i64,
    prompt: String,
) -> AutomationRun {
    AutomationRun {
        id: Uuid::new_v4().to_string(),
        automation_id: automation.definition.id.clone(),
        trigger,
        scheduled_for: at,
        created_at: now,
        started_at: None,
        completed_at: None,
        status: AutomationRunStatus::Pending,
        environment_id: None,
        session_id: None,
        error: None,
        event_key: None,
        event_kind: None,
        event: None,
        prompt: Some(prompt),
        linked_work_item: None,
        admitted_target: None,
        queued_as: None,
        missed: None,
        fallbacks: Vec::new(),
        path: None,
        message_id: None,
        session: None,
    }
}

pub(super) fn add_run(
    tx: &Transaction<'_>,
    automation: &mut Automation,
    run: &AutomationRun,
) -> Result<(), BackendError> {
    write_run(tx, run)?;
    summarize(tx, automation)?;
    trim_history(tx, &automation.definition.id, run.created_at)
}

pub(crate) fn manual(
    tx: &Transaction<'_>,
    id: &str,
    app: AppId,
    now: i64,
    reach: &Reach,
) -> Result<AutomationRun, BackendError> {
    let mut automation = get_owned(tx, id, app)?;
    let prompt = automation.definition.prompt.clone();
    let run = AutomationRun {
        admitted_target: reach.admitted_target(&automation.definition),
        ..new_run(&automation, AutomationRunTrigger::Manual, now, now, prompt)
    };
    add_run(tx, &mut automation, &run)?;
    Ok(run)
}

pub(crate) fn claim_due(
    tx: &Transaction<'_>,
    id: &str,
    expected: i64,
    due: &DueOccurrences,
    now: i64,
    zone: &TimeZone,
) -> Result<Option<AutomationRun>, BackendError> {
    let latest = due.latest;
    if latest < expected || due.next <= latest {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            "The following automation occurrence must advance the schedule.",
        ));
    }
    let mut automation = get(tx, id)?;
    if !automation_triggers(&automation.definition)
        .iter()
        .any(|trigger| trigger.kind == AutomationTriggerKind::Time)
    {
        return Ok(None);
    }
    let claimed = tx
        .prepare_cached(
            "UPDATE automations SET next_run_at = ?1 WHERE id = ?2 AND enabled = 1 \
             AND next_run_at = ?3 AND next_run_at <= ?4",
        )
        .map_err(sql)?
        .execute(params![due.next, id, expected, now])
        .map_err(sql)?;
    if claimed == 0 {
        return Ok(None);
    }
    automation.next_run_at = Some(due.next);
    if active_for_limits(tx, id, None)? > 0 {
        let count = due.earlier.saturating_add(1);
        let missed = MissedRuns {
            count: count.min(MISSED_RUN_COUNT_MAX),
            capped: due.capped || count > MISSED_RUN_COUNT_MAX,
            first: expected,
            last: latest,
        };
        let newest = runs(tx, id, Some(1))?.into_iter().next();
        let skipped = if let Some(mut newest) = newest
            && newest.status == AutomationRunStatus::Skipped
            && newest.error.as_deref() == Some(PREVIOUS_RUN_ACTIVE)
            && let Some(previous) = newest.missed
        {
            let count = previous.count.saturating_add(missed.count);
            newest.missed = Some(MissedRuns {
                count: count.min(MISSED_RUN_COUNT_MAX),
                capped: previous.capped || missed.capped || count > MISSED_RUN_COUNT_MAX,
                first: previous.first,
                last: latest,
            });
            newest.completed_at = Some(now);
            newest
        } else {
            AutomationRun {
                status: AutomationRunStatus::Skipped,
                completed_at: Some(now),
                error: Some(PREVIOUS_RUN_ACTIVE.to_owned()),
                missed: Some(missed),
                ..new_run(
                    &automation,
                    AutomationRunTrigger::Scheduled,
                    expected,
                    now,
                    automation.definition.prompt.clone(),
                )
            }
        };
        add_run(tx, &mut automation, &skipped)?;
        return Ok(Some(skipped));
    }
    let grace = automation
        .definition
        .missed_run_grace_minutes
        .saturating_mul(MINUTE_MS)
        .saturating_add(MISSED_RUN_SLACK_MS);
    let late = now.saturating_sub(latest) > grace;
    let missed = MissedRuns {
        count: due.earlier + u64::from(late),
        capped: due.capped,
        first: expected,
        last: if late {
            latest
        } else {
            due.previous.unwrap_or(expected)
        },
    };
    let prompt = automation.definition.prompt.clone();
    let mut written = None;
    if missed.count > 0 {
        let skipped = AutomationRun {
            status: AutomationRunStatus::Skipped,
            created_at: now - 1,
            completed_at: Some(now),
            error: Some(missed_runs_message(&missed, !late, zone)),
            missed: Some(missed),
            ..new_run(
                &automation,
                AutomationRunTrigger::Scheduled,
                expected,
                now,
                prompt.clone(),
            )
        };
        write_run(tx, &skipped)?;
        summarize(tx, &mut automation)?;
        written = Some(skipped);
    }
    if !late {
        let run = new_run(
            &automation,
            AutomationRunTrigger::Scheduled,
            latest,
            now,
            prompt,
        );
        write_run(tx, &run)?;
        summarize(tx, &mut automation)?;
        written = Some(run);
    }
    trim_history(tx, id, now)?;
    Ok(written)
}

#[derive(Debug, Clone)]
pub(crate) struct EventClaim {
    pub key: String,
    pub source: AutomationTriggerKind,
    pub event: String,
    pub at: i64,
    pub prompt: String,
    pub linked_work_item: Option<LinkedWorkItem>,
}

pub(crate) fn claim_event(
    tx: &Transaction<'_>,
    id: &str,
    claim: &EventClaim,
    now: i64,
) -> Result<Option<AutomationRun>, BackendError> {
    let mut automation = get(tx, id)?;
    let matches = automation_triggers(&automation.definition)
        .iter()
        .any(|trigger| trigger.kind == claim.source && trigger.event == claim.event);
    if !automation.definition.enabled || !matches {
        return Ok(None);
    }
    let inserted = tx
        .prepare_cached(
            "INSERT OR IGNORE INTO automation_event_claims (automation_id, event_key, created_at) \
             VALUES (?1, ?2, ?3)",
        )
        .map_err(sql)?
        .execute(params![id, claim.key, now])
        .map_err(sql)?;
    if inserted == 0 {
        let row = tx
            .prepare_cached(
                "SELECT id, status, run FROM automation_runs \
                 WHERE automation_id = ?1 AND event_key = ?2 LIMIT 1",
            )
            .map_err(sql)?
            .query_row(params![id, claim.key], run_row)
            .optional()
            .map_err(sql)?;
        return row
            .map(|(id, status, run)| decode_run(&id, &status, &run))
            .transpose();
    }
    let at = if claim.at > 0 { claim.at } else { now };
    if promote_waiting(tx, id, now)? {
        automation = get(tx, id)?;
    }
    let (status, completed_at, error) = event_run_status(tx, id, now)?;
    let run = AutomationRun {
        status,
        completed_at,
        error,
        event_key: Some(claim.key.clone()),
        event_kind: Some(claim.source),
        event: Some(claim.event.clone()),
        linked_work_item: claim.linked_work_item.clone(),
        ..new_run(
            &automation,
            AutomationRunTrigger::Event,
            at,
            now,
            claim.prompt.clone(),
        )
    };
    add_run(tx, &mut automation, &run)?;
    Ok(Some(run))
}

pub(super) fn event_run_status(
    conn: &Connection,
    id: &str,
    now: i64,
) -> Result<(AutomationRunStatus, Option<i64>, Option<String>), BackendError> {
    let active = active_for_limits(conn, id, Some(AutomationRunTrigger::Event))?;
    if active < MAX_ACTIVE_EVENT_RUNS {
        return Ok((AutomationRunStatus::Pending, None, None));
    }
    let waiting: i64 = conn
        .prepare_cached(
            "SELECT count(*) FROM automation_runs WHERE automation_id = ?1 AND status = 'waiting'",
        )
        .map_err(sql)?
        .query_row([id], |row| row.get(0))
        .map_err(sql)?;
    let actual = waiting.unsigned_abs().saturating_add(1);
    if actual <= MAX_PENDING_EVENT_RUNS {
        return Ok((AutomationRunStatus::Waiting, None, None));
    }
    let limit = LimitExceeded {
        name: "max_pending_event_runs",
        limit: MAX_PENDING_EVENT_RUNS,
        actual,
    };
    Ok((
        AutomationRunStatus::Skipped,
        Some(now),
        Some(format!(
            "Too many items are waiting for this automation: {limit}"
        )),
    ))
}

pub(crate) fn claim_offered(
    tx: &Transaction<'_>,
    claims: &[(String, EventClaim)],
    now: i64,
) -> Result<Vec<AutomationRun>, BackendError> {
    let mut runs = Vec::new();
    for (id, claim) in claims {
        tx.execute_batch("SAVEPOINT automation_event_offer")
            .map_err(sql)?;
        match claim_event(tx, id, claim, now) {
            Ok(run) => runs.extend(run),
            Err(error) => {
                tx.execute_batch("ROLLBACK TO automation_event_offer")
                    .map_err(sql)?;
                tracing::warn!(error_kind = %error.cause(), event = "automations.offer", automation = %id, "cannot claim an automation event: {error}");
            }
        }
        tx.execute_batch("RELEASE automation_event_offer")
            .map_err(sql)?;
    }
    Ok(runs)
}
