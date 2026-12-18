use jiff::Timestamp;
use jiff::tz::TimeZone;
use minicode_kernel::LogCause;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use uuid::Uuid;

use super::remote::remote_target;
use super::schedule::{
    DueOccurrences, MISSED_RUN_COUNT_MAX, MISSED_RUN_SLACK_MS, next_triggers_run_at,
    same_time_triggers, validate_trigger,
};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{CommandId, LimitExceeded};
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::automations::{
    Automation, AutomationRun, AutomationRunStatus, AutomationRunTrigger, AutomationStatus,
    AutomationTrigger, AutomationTriggerKind, AutomationUpsert, AutomationWorkspaceMode,
    MissedRuns,
};
use minicode_protocol::sessions::{
    AgentModeSetting, Block, LinkedWorkItem, TurnFallback, TurnState,
};
use minicode_protocol::{AppId, device_direct_only};
use minicode_runtime::settings::KnownIds;
use minicode_sessions::api::queued_turn_anchor;
use minicode_sessions::api::tx as sessions_tx;

const HISTORY_RUNS: i64 = 100;

const MAX_ACTIVE_EVENT_RUNS: u64 = 3;

const MAX_PENDING_EVENT_RUNS: u64 = 100;

const MAX_COMMAND_ID: u64 = 128;

const MAX_AUTOMATION_ID: usize = 80;
const MAX_AUTOMATION_NAME: u64 = 200;
const MAX_AUTOMATION_WORKTREE_CWD: u64 = 1_000;
const MAX_AUTOMATION_FOLDER_ID: u64 = 80;
const MAX_TRIGGER_EVENT: u64 = 200;
const MAX_AUTOMATION_TRIGGERS: u64 = 20;
const SESSION_TITLE_CHARS: u64 = 200;

const MAX_AUTOMATIONS: u64 = 100;

const MAX_GRACE_MINUTES: i64 = 43_200;

const MINUTE_MS: i64 = 60_000;

const INTERRUPTED_BY_RESTART: &str = "Run was interrupted by a backend restart.";

const TURNED_OFF: &str = "The automation was turned off.";

const PREVIOUS_RUN_ACTIVE: &str = "The previous run was still running.";

const EVENT_PROMPT_LOST: &str = "The Inbox event prompt was not available after restart.";

const QUEUED_MESSAGE_REMOVED: &str = "The queued automation message was removed before it ran.";
const STEER_UNCERTAIN: &str =
    "The harness can't tell whether it received the automation's message.";

pub(crate) async fn write<T, F>(store: &Store, job: F) -> Result<T, BackendError>
where
    F: FnOnce(&Transaction<'_>) -> Result<T, BackendError> + Send + 'static,
    T: Send + 'static,
{
    store.write_job(job).await.map_err(store_failed)?
}

pub(crate) async fn read<T, F>(store: &Store, query: F) -> Result<T, BackendError>
where
    F: FnOnce(&Connection) -> Result<T, BackendError> + Send + 'static,
    T: Send + 'static,
{
    store
        .read(move |conn| Ok(query(conn)))
        .await
        .map_err(store_failed)?
}

pub(crate) fn list(conn: &Connection) -> Result<Vec<Automation>, BackendError> {
    select(
        conn,
        "SELECT id, definition FROM automations ORDER BY updated_at DESC, id",
        [],
    )
}

pub(crate) fn due(conn: &Connection, now: i64) -> Result<Vec<Automation>, BackendError> {
    select(
        conn,
        "SELECT id, definition FROM automations WHERE enabled = 1 AND next_run_at <= ?1 \
         ORDER BY next_run_at, id",
        [now],
    )
}

pub(crate) fn scheduled(conn: &Connection) -> Result<Vec<Automation>, BackendError> {
    select(
        conn,
        "SELECT id, definition FROM automations WHERE enabled = 1 AND next_run_at IS NOT NULL \
         ORDER BY next_run_at, id",
        [],
    )
}

fn select(
    conn: &Connection,
    sql_text: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<Automation>, BackendError> {
    let mut statement = conn.prepare_cached(sql_text).map_err(sql)?;
    let rows = statement
        .query_map(params, |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(sql)?;
    let mut automations = Vec::new();
    for row in rows {
        let (id, definition) = row.map_err(sql)?;
        match decode(&id, "automation", &definition) {
            Ok(automation) => automations.push(automation),
            Err(error) => damaged(&id, &error),
        }
    }
    Ok(automations)
}

pub(crate) fn reanchor(
    tx: &Transaction<'_>,
    id: &str,
    expected: i64,
    next: i64,
) -> Result<bool, BackendError> {
    let Some(mut automation) = find(tx, id)? else {
        return Ok(false);
    };
    if automation.next_run_at != Some(expected) {
        return Ok(false);
    }
    automation.next_run_at = Some(next);
    let definition = encode(id, &automation)?;
    let moved = tx
        .prepare_cached(
            "UPDATE automations SET next_run_at = ?1, definition = ?2 \
             WHERE id = ?3 AND next_run_at = ?4",
        )
        .map_err(sql)?
        .execute(params![next, definition, id, expected])
        .map_err(sql)?;
    Ok(moved > 0)
}

pub(crate) fn find(conn: &Connection, id: &str) -> Result<Option<Automation>, BackendError> {
    let definition: Option<String> = conn
        .prepare_cached("SELECT definition FROM automations WHERE id = ?1")
        .map_err(sql)?
        .query_row([id], |row| row.get(0))
        .optional()
        .map_err(sql)?;
    definition
        .map(|definition| decode(id, "automation", &definition))
        .transpose()
}

pub(crate) fn get(conn: &Connection, id: &str) -> Result<Automation, BackendError> {
    find(conn, id)?.ok_or_else(|| not_found(id))
}

pub(crate) fn owned(
    conn: &Connection,
    id: &str,
    app: AppId,
) -> Result<Option<Automation>, BackendError> {
    Ok(find(conn, id)?.filter(|automation| automation.app == app))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    Any,
    CreatorOrTarget(String, Vec<String>),
}

impl Reach {
    pub fn allows(&self, definition: &AutomationUpsert) -> bool {
        match self {
            Reach::Any => true,
            Reach::CreatorOrTarget(caller, granted) => {
                definition.creator_session_id.as_deref() == Some(caller)
                    || definition.target_session_id.as_deref() == Some(caller)
                    || granted.contains(&definition.id)
            }
        }
    }

    fn admitted_target(&self, definition: &AutomationUpsert) -> Option<String> {
        match self {
            Reach::Any => None,
            Reach::CreatorOrTarget(..) => definition.target_session_id.clone(),
        }
    }
}

pub(crate) fn require_reach(
    conn: &Connection,
    id: &str,
    app: AppId,
    reach: &Reach,
) -> Result<(), BackendError> {
    match owned(conn, id, app)? {
        Some(automation) if !reach.allows(&automation.definition) => Err(not_found(id)),
        _ => Ok(()),
    }
}

fn get_owned(conn: &Connection, id: &str, app: AppId) -> Result<Automation, BackendError> {
    owned(conn, id, app)?.ok_or_else(|| not_found(id))
}

pub(crate) fn not_found(id: &str) -> BackendError {
    BackendError::new(ErrorCode::NotFound, format!("Automation {id} not found"))
        .with_reason("automation_not_found")
}

pub(crate) fn write_automation(
    tx: &Transaction<'_>,
    automation: &Automation,
) -> Result<(), BackendError> {
    let definition = encode(&automation.definition.id, automation)?;
    let enabled = automation.definition.enabled;
    tx.prepare_cached(
        "INSERT INTO automations \
         (id, definition, enabled, next_run_at, updated_at, app, target_session_id) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT (id) DO UPDATE SET \
         definition = excluded.definition, enabled = excluded.enabled, \
         next_run_at = excluded.next_run_at, updated_at = excluded.updated_at, \
         target_session_id = excluded.target_session_id",
    )
    .map_err(sql)?
    .execute(params![
        automation.definition.id,
        definition,
        enabled,
        automation.next_run_at,
        automation.updated_at,
        automation.app.as_str(),
        automation.definition.target_session_id
    ])
    .map_err(sql)?;
    Ok(())
}

pub(crate) fn delete(tx: &Transaction<'_>, id: &str, app: AppId) -> Result<bool, BackendError> {
    let deleted = tx
        .prepare_cached("DELETE FROM automations WHERE id = ?1 AND app = ?2")
        .map_err(sql)?
        .execute(params![id, app.as_str()])
        .map_err(sql)?;
    Ok(deleted > 0)
}

pub(crate) fn runs(
    conn: &Connection,
    id: &str,
    limit: Option<i64>,
) -> Result<Vec<AutomationRun>, BackendError> {
    let mut statement = conn
        .prepare_cached(
            "SELECT id, status, run FROM automation_runs WHERE automation_id = ?1 \
             ORDER BY created_at DESC, id DESC LIMIT ?2",
        )
        .map_err(sql)?;
    let rows = statement
        .query_map(params![id, limit.unwrap_or(-1)], run_row)
        .map_err(sql)?;
    decode_runs(rows)
}

pub(crate) fn run(conn: &Connection, id: &str) -> Result<AutomationRun, BackendError> {
    let row = conn
        .prepare_cached("SELECT id, status, run FROM automation_runs WHERE id = ?1")
        .map_err(sql)?
        .query_row([id], run_row)
        .optional()
        .map_err(sql)?;
    let Some((id, status, run)) = row else {
        return Err(BackendError::new(
            ErrorCode::NotFound,
            format!("Automation run {id} not found"),
        )
        .with_reason("automation_run_not_found"));
    };
    decode_run(&id, &status, &run)
}

pub(crate) fn unfinished(tx: &Transaction<'_>) -> Result<Vec<AutomationRun>, BackendError> {
    let mut statement = tx
        .prepare_cached(
            "SELECT id, status, run FROM automation_runs \
             WHERE status IN ('pending', 'running') ORDER BY created_at, id",
        )
        .map_err(sql)?;
    let rows = statement.query_map([], run_row).map_err(sql)?;
    let rows = rows.collect::<Result<Vec<_>, _>>().map_err(sql)?;
    let mut runs = Vec::new();
    for (id, status, json) in rows {
        let run = match decode_run(&id, &status, &json) {
            Ok(run) => run,
            Err(error) => {
                damaged(&id, &error);
                tx.execute(
                    "UPDATE automation_runs SET status = 'interrupted' \
                     WHERE id = ?1 AND status IN ('pending', 'running')",
                    [&id],
                )
                .map_err(sql)?;
                continue;
            }
        };
        if run.status == AutomationRunStatus::Pending {
            match find(tx, &run.automation_id) {
                Ok(Some(_)) => {}
                Ok(None) => continue,
                Err(error) if error.reason.as_deref() == Some("stored_json_invalid") => {
                    damaged(&run.automation_id, &error);
                    continue;
                }
                Err(error) => return Err(error),
            }
        }
        runs.push(run);
    }
    Ok(runs)
}

fn session_in_use(
    conn: &Connection,
    environment_id: Option<&str>,
    session_id: &str,
    run_id: &str,
) -> Result<bool, BackendError> {
    conn.prepare_cached(
        "SELECT 1 FROM automation_runs \
         WHERE status = 'running' AND session_id = ?1 AND id <> ?2 AND json_valid(run) \
         AND CASE WHEN json_valid(run) THEN json_extract(run, '$.environmentId') END IS ?3 LIMIT 1",
    )
    .map_err(sql)?
    .exists(params![session_id, run_id, environment_id])
    .map_err(sql)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reservation {
    Reserved,
    Taken,
    RunEnded,
}

pub(crate) fn reserve_session(
    tx: &Transaction<'_>,
    run_id: &str,
    session_id: &str,
    now: i64,
) -> Result<Reservation, BackendError> {
    let run = run(tx, run_id)?;
    let Some(automation) = find(tx, &run.automation_id)? else {
        return Ok(Reservation::RunEnded);
    };
    if run.environment_id.is_none()
        && minicode_sessions::api::tx::app(tx, session_id)? != Some(automation.app)
    {
        return Ok(Reservation::Taken);
    }
    if session_in_use(tx, run.environment_id.as_deref(), session_id, run_id)? {
        return Ok(Reservation::Taken);
    }
    let reserved = transition(
        tx,
        run_id,
        &[AutomationRunStatus::Running],
        AutomationRunStatus::Running,
        Some(session_id),
        None,
        now,
    )?;
    Ok(match reserved {
        Some(_) => Reservation::Reserved,
        None => Reservation::RunEnded,
    })
}

fn active_for_limits(
    conn: &Connection,
    id: &str,
    trigger: Option<AutomationRunTrigger>,
) -> Result<u64, BackendError> {
    let mut statement = conn
        .prepare_cached(
            "SELECT id, status, run, send_command_id FROM automation_runs \
             WHERE automation_id = ?1 AND status IN ('pending', 'running')",
        )
        .map_err(sql)?;
    let rows = statement
        .query_map([id], |row| {
            Ok((run_row(row)?, row.get::<_, Option<String>>(3)?))
        })
        .map_err(sql)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(sql)?;
    let mut active = 0;
    for ((id, status, json), anchor) in rows {
        let Ok(run) = decode_run(&id, &status, &json) else {
            active += 1;
            continue;
        };
        if trigger.is_none_or(|trigger| trigger == run.trigger)
            && !queued_in_archived(conn, &run, anchor.as_deref())?
        {
            active += 1;
        }
    }
    Ok(active)
}

fn promote_waiting(tx: &Transaction<'_>, id: &str, now: i64) -> Result<bool, BackendError> {
    if !find(tx, id)?.is_some_and(|automation| automation.definition.enabled) {
        return Ok(false);
    }
    let active = active_for_limits(tx, id, Some(AutomationRunTrigger::Event))?;
    let free = MAX_ACTIVE_EVENT_RUNS.saturating_sub(active);
    if free == 0 {
        return Ok(false);
    }
    let oldest: Vec<String> = tx
        .prepare_cached(
            "SELECT id FROM automation_runs WHERE automation_id = ?1 AND status = 'waiting' \
             ORDER BY created_at, rowid LIMIT ?2",
        )
        .map_err(sql)?
        .query_map(params![id, free.cast_signed()], |row| row.get(0))
        .map_err(sql)?
        .collect::<Result<_, _>>()
        .map_err(sql)?;
    for run in &oldest {
        move_waiting(tx, run, AutomationRunStatus::Pending, None, now)?;
    }
    Ok(!oldest.is_empty())
}

fn move_waiting(
    tx: &Transaction<'_>,
    id: &str,
    status: AutomationRunStatus,
    error: Option<&str>,
    now: i64,
) -> Result<(), BackendError> {
    match transition(
        tx,
        id,
        &[AutomationRunStatus::Waiting],
        status,
        None,
        error,
        now,
    ) {
        Ok(_) => Ok(()),
        Err(failure) if failure.reason.as_deref() == Some("stored_json_invalid") => {
            damaged(id, &failure);
            tx.execute(
                "UPDATE automation_runs SET status = 'interrupted' \
                 WHERE id = ?1 AND status = 'waiting'",
                [id],
            )
            .map_err(sql)?;
            Ok(())
        }
        Err(failure) => Err(failure),
    }
}

pub(crate) fn promote_all_waiting(tx: &Transaction<'_>, now: i64) -> Result<bool, BackendError> {
    let automations: Vec<String> = tx
        .prepare_cached(
            "SELECT DISTINCT automation_id FROM automation_runs WHERE status = 'waiting'",
        )
        .map_err(sql)?
        .query_map([], |row| row.get(0))
        .map_err(sql)?
        .collect::<Result<_, _>>()
        .map_err(sql)?;
    let mut moved = false;
    for id in automations {
        moved |= promote_waiting(tx, &id, now)?;
    }
    Ok(moved)
}

pub(crate) fn has_pending(conn: &Connection) -> Result<bool, BackendError> {
    conn.prepare_cached("SELECT 1 FROM automation_runs WHERE status = 'pending' LIMIT 1")
        .map_err(sql)?
        .exists([])
        .map_err(sql)
}

fn queued_in_archived(
    conn: &Connection,
    run: &AutomationRun,
    anchor: Option<&str>,
) -> Result<bool, BackendError> {
    let (AutomationRunStatus::Running, None, Some(session_id), Some(anchor)) =
        (run.status, &run.environment_id, &run.session_id, anchor)
    else {
        return Ok(false);
    };
    if !sessions_tx::summary(conn, session_id)?.is_some_and(|summary| summary.archived) {
        return Ok(false);
    }
    let Some(queued) = sessions_tx::queued_ids(conn, session_id)? else {
        return Ok(false);
    };
    let waiting = waiting_id(run, session_id, anchor)?;
    Ok(queued
        .iter()
        .any(|id| id == anchor || Some(id) == waiting.as_ref()))
}

pub(crate) fn write_run(tx: &Transaction<'_>, run: &AutomationRun) -> Result<(), BackendError> {
    let json = encode(&run.id, run)?;
    tx.prepare_cached(
        "INSERT INTO automation_runs \
         (id, automation_id, created_at, status, session_id, event_key, run) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT (id) DO UPDATE SET \
         status = excluded.status, session_id = excluded.session_id, run = excluded.run",
    )
    .map_err(sql)?
    .execute(params![
        run.id,
        run.automation_id,
        run.created_at,
        run.status.as_str(),
        run.session_id,
        run.event_key,
        json
    ])
    .map_err(sql)?;
    Ok(())
}

fn trim_history(tx: &Transaction<'_>, id: &str, now: i64) -> Result<(), BackendError> {
    const BEYOND: &str = "FROM automation_runs WHERE automation_id = ?1 \
         AND status NOT IN ('waiting', 'pending', 'running') AND id NOT IN \
         (SELECT id FROM automation_runs WHERE automation_id = ?1 \
          AND status NOT IN ('waiting', 'pending', 'running') \
          ORDER BY created_at DESC, id DESC LIMIT ?2)";
    let mut statement = tx
        .prepare_cached(&format!("SELECT id, status, run {BEYOND}"))
        .map_err(sql)?;
    let rows = statement
        .query_map(params![id, HISTORY_RUNS], run_row)
        .map_err(sql)?;
    super::followups::delete_run_sessions(tx, &decode_runs(rows)?, now)?;
    tx.prepare_cached(&format!("DELETE {BEYOND}"))
        .map_err(sql)?
        .execute(params![id, HISTORY_RUNS])
        .map_err(sql)?;
    Ok(())
}

fn summarize(tx: &Transaction<'_>, automation: &mut Automation) -> Result<(), BackendError> {
    let history = runs(tx, &automation.definition.id, None)?;
    let real = |run: &&AutomationRun| {
        run.status != AutomationRunStatus::Skipped
            || run.error.as_deref() != Some(PREVIOUS_RUN_ACTIVE)
    };
    let started = |run: &&AutomationRun| {
        !matches!(
            run.status,
            AutomationRunStatus::Waiting | AutomationRunStatus::Pending
        )
    };
    if let Some(run) = history
        .iter()
        .filter(real)
        .find(started)
        .or_else(|| history.iter().find(real))
        .or_else(|| history.first())
    {
        automation.last_run_at = Some(run.created_at);
        automation.last_run_status = Some(run.status);
        automation.last_run_error.clone_from(&run.error);
        if run.session_id.is_some() {
            automation.last_session_id.clone_from(&run.session_id);
            automation
                .last_session_environment_id
                .clone_from(&run.environment_id);
        }
    }
    write_automation(tx, automation)
}

pub(crate) fn transition(
    tx: &Transaction<'_>,
    id: &str,
    from: &[AutomationRunStatus],
    status: AutomationRunStatus,
    session_id: Option<&str>,
    error: Option<&str>,
    now: i64,
) -> Result<Option<AutomationRun>, BackendError> {
    let mut run = self::run(tx, id)?;
    if !from.contains(&run.status) {
        return Ok(None);
    }
    let previous = run.status;
    run.status = status;
    match status {
        AutomationRunStatus::Running => {
            run.started_at.get_or_insert(now);
        }
        AutomationRunStatus::Pending => {}
        _ => run.completed_at = Some(now),
    }
    if let Some(session_id) = session_id {
        run.session_id = Some(session_id.to_owned());
    }
    run.error = error
        .filter(|error| !error.trim().is_empty())
        .map(str::to_owned);
    let json = encode(&run.id, &run)?;
    let moved = tx
        .prepare_cached(
            "UPDATE automation_runs SET status = ?2, session_id = ?3, run = ?4 \
             WHERE id = ?1 AND status = ?5",
        )
        .map_err(sql)?
        .execute(params![
            id,
            status.as_str(),
            run.session_id,
            json,
            previous.as_str()
        ])
        .map_err(sql)?;
    if moved == 0 {
        return Ok(None);
    }
    let mut automation = get(tx, &run.automation_id)?;
    let paused = super::targets::noted(tx, &mut automation, &run, now)?;
    summarize(tx, &mut automation)?;
    if paused {
        cancel_waiting(tx, &run.automation_id, now)?;
    }
    trim_history(tx, &run.automation_id, now)?;
    if matches!(
        previous,
        AutomationRunStatus::Pending | AutomationRunStatus::Running
    ) && status != AutomationRunStatus::Running
    {
        promote_waiting(tx, &run.automation_id, now)?;
    }
    Ok(Some(run))
}

pub(crate) fn prepare_launch(
    tx: &Transaction<'_>,
    run: &AutomationRun,
    now: i64,
) -> Result<(Option<Automation>, AutomationRun), BackendError> {
    let automation = find(tx, &run.automation_id)?;
    let cancellation = match &automation {
        None => Some("The automation was deleted."),
        Some(automation)
            if !automation.definition.enabled && run.trigger != AutomationRunTrigger::Manual =>
        {
            Some(TURNED_OFF)
        }
        Some(_) => None,
    };
    if let Some(message) = cancellation {
        let mut cancelled = run.clone();
        cancelled.status = AutomationRunStatus::Cancelled;
        cancelled.completed_at = Some(now);
        cancelled.error = Some(message.to_owned());
        if automation.is_some()
            && let Some(saved) = transition(
                tx,
                &run.id,
                &[AutomationRunStatus::Pending, AutomationRunStatus::Running],
                AutomationRunStatus::Cancelled,
                None,
                Some(message),
                now,
            )?
        {
            cancelled = saved;
        }
        return Ok((None, cancelled));
    }
    let mut prepared = run.clone();
    if prepared.trigger != AutomationRunTrigger::Event
        && let Some(automation) = &automation
    {
        prepared.prompt = Some(automation.definition.prompt.clone());
    }
    Ok((automation, prepared))
}

pub(crate) fn freeze_environment(
    tx: &Transaction<'_>,
    id: &str,
    environment_id: &str,
) -> Result<bool, BackendError> {
    let mut run = self::run(tx, id)?;
    if run.status != AutomationRunStatus::Running {
        return Ok(false);
    }
    run.environment_id = Some(environment_id.to_owned());
    let json = encode(&run.id, &run)?;
    let frozen = tx
        .prepare_cached("UPDATE automation_runs SET run = ?2 WHERE id = ?1 AND status = 'running'")
        .map_err(sql)?
        .execute(params![id, json])
        .map_err(sql)?;
    Ok(frozen > 0)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LaunchIds {
    pub create: CommandId,
    pub configure: CommandId,
    pub send: CommandId,
    pub update: CommandId,
}

impl LaunchIds {
    pub(crate) fn of(run: &AutomationRun) -> Result<LaunchIds, BackendError> {
        Ok(LaunchIds {
            create: automation_command_id(run, "")?,
            configure: automation_command_id(run, ":configure")?,
            send: automation_command_id(run, ":send")?,
            update: automation_command_id(run, ":update")?,
        })
    }
}

pub(crate) fn automation_command_id(
    run: &AutomationRun,
    suffix: &str,
) -> Result<CommandId, BackendError> {
    let occurrence = match run.trigger {
        AutomationRunTrigger::Scheduled => iso_millis(run.scheduled_for)?,
        other => format!("{}:{}", other.as_str(), run.id),
    };
    let value = format!("automation:{}:{occurrence}{suffix}", run.automation_id);
    let actual = value.chars().count() as u64;
    if actual > MAX_COMMAND_ID {
        return Err(BackendError::limit(
            LimitExceeded {
                name: "max_command_id",
                limit: MAX_COMMAND_ID,
                actual,
            },
            "The automation's command id is too long:",
        ));
    }
    Ok(CommandId(value))
}

pub(crate) fn iso_millis(ms: i64) -> Result<String, BackendError> {
    let at = Timestamp::from_millisecond(ms).map_err(|error| out_of_range(ms, &error))?;
    let civil = TimeZone::UTC.to_datetime(at);
    let year = civil.year();
    let year = if (0..=9999).contains(&year) {
        format!("{year:04}")
    } else {
        format!("{year:+07}")
    };
    Ok(format!(
        "{year}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        civil.month(),
        civil.day(),
        civil.hour(),
        civil.minute(),
        civil.second(),
        ms.rem_euclid(1000)
    ))
}

fn missed_runs_message(missed: &MissedRuns, latest_runs: bool, zone: &TimeZone) -> String {
    let one = missed.count == 1 && !missed.capped;
    let count = if missed.capped {
        format!("more than {MISSED_RUN_COUNT_MAX}")
    } else {
        missed.count.to_string()
    };
    let range = if one {
        String::new()
    } else {
        format!(
            " (first {}, last {})",
            local_time(missed.first, zone),
            local_time(missed.last, zone)
        )
    };
    if latest_runs {
        let earlier = if one {
            "1 earlier run that was".to_owned()
        } else {
            format!("{count} earlier runs that were")
        };
        return format!("Skipped {earlier} missed; the latest one runs instead{range}.");
    }
    if one {
        "Missed the scheduled run beyond its grace period.".to_owned()
    } else {
        format!("Missed {count} runs beyond the grace period{range}.")
    }
}

fn local_time(ms: i64, zone: &TimeZone) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let Ok(at) = Timestamp::from_millisecond(ms) else {
        return ms.to_string();
    };
    let civil = zone.to_datetime(at);
    let month = MONTHS[usize::try_from(civil.month() - 1).unwrap_or(0) % 12];
    let (hour, half) = match civil.hour() {
        0 => (12, "AM"),
        hour @ 1..=11 => (hour, "AM"),
        12 => (12, "PM"),
        hour => (hour - 12, "PM"),
    };
    format!(
        "{month} {}, {}, {hour}:{:02} {half}",
        civil.day(),
        civil.year(),
        civil.minute()
    )
}

fn limit(name: &'static str, limit: u64, actual: u64) -> Result<(), BackendError> {
    if actual > limit {
        return Err(BackendError::limit(
            LimitExceeded {
                name,
                limit,
                actual,
            },
            "The automation is too large:",
        ));
    }
    Ok(())
}

type RunRow = (String, String, String);

fn run_row(row: &rusqlite::Row<'_>) -> Result<RunRow, rusqlite::Error> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
}

fn decode_runs(
    rows: impl Iterator<Item = Result<RunRow, rusqlite::Error>>,
) -> Result<Vec<AutomationRun>, BackendError> {
    let mut runs = Vec::new();
    for row in rows {
        let (id, status, run) = row.map_err(sql)?;
        match decode_run(&id, &status, &run) {
            Ok(run) => runs.push(run),
            Err(error) => damaged(&id, &error),
        }
    }
    Ok(runs)
}

fn decode_run(id: &str, status: &str, json: &str) -> Result<AutomationRun, BackendError> {
    let mut run: AutomationRun = decode(id, "automation run", json)?;
    run.status = AutomationRunStatus::parse(status);
    Ok(run)
}

fn decode<T: serde::de::DeserializeOwned>(
    id: &str,
    what: &str,
    json: &str,
) -> Result<T, BackendError> {
    serde_json::from_str(json).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!("the stored {what} {id} doesn't decode: {error}"),
        )
        .with_reason("stored_json_invalid")
    })
}

fn damaged(id: &str, error: &BackendError) {
    tracing::warn!(
        error_kind = %error.cause(),
        event = "automations.stored_json",
        subsystem = "automations",
        outcome = "skipped",
        row_id = id,
        "{error}"
    );
}

fn encode<T: serde::Serialize>(id: &str, value: &T) -> Result<String, BackendError> {
    serde_json::to_string(value).map_err(|error| {
        BackendError::new(ErrorCode::Internal, format!("cannot encode {id}: {error}"))
    })
}

fn out_of_range(ms: i64, error: &jiff::Error) -> BackendError {
    BackendError::new(
        ErrorCode::BadRequest,
        format!("{ms} ms is outside the times an automation can name: {error}"),
    )
    .with_reason("schedule_out_of_range")
}

pub(crate) fn sql(error: rusqlite::Error) -> BackendError {
    BackendError::new(
        ErrorCode::Internal,
        format!("cannot read or write automations: {error}"),
    )
}

fn store_failed(error: StoreError) -> BackendError {
    error.internal("the automations cannot use the store")
}

mod sends;
pub(crate) use sends::*;

mod recovery;
pub(crate) use recovery::*;

mod upsert;
pub(crate) use upsert::*;

mod claims;
pub(crate) use claims::*;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod scheduler_tests;
