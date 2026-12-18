use futures::future::BoxFuture;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use tokio::sync::watch;

use super::followups::{
    self, PAUSED_AFTER_FAILURES, PAUSED_TARGET_ARCHIVED, PAUSED_TARGET_DELETED,
};
use super::service::required;
use super::store::{self, sql};
use minicode_display::paths::path_key;
use minicode_git::cleanup::WorktreeKeeps;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{Clock, LimitExceeded};
use minicode_protocol::automations::{
    AUTOMATION_ATTRIBUTES, Automation, AutomationFailure, AutomationIssue, AutomationIssueKind,
    AutomationLink, AutomationLinkRelation, AutomationPauseCause, AutomationRun, AutomationRunPath,
    AutomationRunStatus, AutomationStatus, AutomationTargetSession, AutomationTargetState,
    AutomationUpsert, AutomationWorkspaceMode, RUN_AUTOMATION_ID,
};
use minicode_protocol::sessions::{
    AutomationSender, Block, HostModelCatalog, HostSessionSummary, RuntimeMode,
};
use minicode_protocol::settings::FallbackModel;
use minicode_protocol::{AppId, HarnessId};
use minicode_runtime::settings::KnownIds;
use minicode_sessions::api::tx as sessions_tx;
use minicode_sessions::errors::SessionError;
use minicode_sessions::ports::{
    AfterCommit, AutoArchiveKeep, AutomationDeliveries, PausedDeliveries, SessionDeletions,
};
use minicode_transcript::worktrees::session_work_cwd;

pub(crate) const TARGET_DELETED: &str = "The session this automation delivers into was deleted. \
     Retarget the automation to run it again.";

const RUN_FAILED: &str = "The run failed.";

pub(crate) const RUN_TARGET_ARCHIVED: &str = "Its session was archived.";

pub(crate) const RUN_TARGET_DELETED: &str = "Its session was deleted.";

pub(crate) const FAILURES_BEFORE_PAUSE: u32 = 3;

fn summary_of(
    conn: &Connection,
    app: AppId,
    session_id: &str,
) -> Result<Option<HostSessionSummary>, BackendError> {
    match sessions_tx::app(conn, session_id)? {
        Some(owner) if owner == app => sessions_tx::summary(conn, session_id),
        _ => Ok(None),
    }
}

fn last_known_title(conn: &Connection, session_id: &str) -> Result<Option<String>, BackendError> {
    conn.prepare_cached("SELECT title FROM automation_lost_targets WHERE session_id = ?1")
        .map_err(sql)?
        .query_row([session_id], |row| row.get(0))
        .optional()
        .map_err(sql)
}

pub(crate) fn target_session(
    conn: &Connection,
    app: AppId,
    session_id: &str,
) -> Result<AutomationTargetSession, BackendError> {
    Ok(match summary_of(conn, app, session_id)? {
        Some(summary) => AutomationTargetSession {
            session_id: session_id.to_owned(),
            state: match summary.archived {
                true => AutomationTargetState::Archived,
                false => AutomationTargetState::Live,
            },
            title: Some(summary.title),
            archived_by: summary.archived_by,
        },
        None => AutomationTargetSession {
            session_id: session_id.to_owned(),
            title: last_known_title(conn, session_id)?,
            state: AutomationTargetState::Deleted,
            archived_by: None,
        },
    })
}

pub(crate) fn describe(conn: &Connection, automation: &mut Automation) -> Result<(), BackendError> {
    automation.target_session = match &automation.definition.target_session_id {
        Some(target) => Some(target_session(conn, automation.app, target)?),
        None => None,
    };
    automation.run_in_progress = !unfinished(conn, &automation.definition.id)?.is_empty();
    let target = automation
        .target_session
        .as_ref()
        .map(|target| target.state);
    automation.status = match target {
        Some(AutomationTargetState::Deleted | AutomationTargetState::Unknown) => {
            AutomationStatus::BrokenDeleted
        }
        Some(AutomationTargetState::Archived) => AutomationStatus::BrokenArchived,
        _ if !automation.definition.enabled => AutomationStatus::Paused,
        _ if automation.run_in_progress => AutomationStatus::Running,
        _ if automation.failure.is_some() => AutomationStatus::Failed,
        _ => AutomationStatus::Ok,
    };
    automation.issue = issue(conn, automation)?;
    Ok(())
}

fn issue(
    conn: &Connection,
    automation: &Automation,
) -> Result<Option<AutomationIssue>, BackendError> {
    let failed_at = automation.failure.as_ref().map(|failure| failure.at);
    let target = automation.definition.target_session_id.as_deref();
    let arose = match (automation.status, target) {
        (AutomationStatus::BrokenDeleted, Some(target)) => {
            Some((AutomationIssueKind::LostTarget, deleted_at(conn, target)?))
        }
        (AutomationStatus::BrokenArchived, Some(target)) => Some((
            AutomationIssueKind::LostTarget,
            sessions_tx::summary(conn, target)?.and_then(|summary| summary.archived_at),
        )),
        (AutomationStatus::Failed, _) => Some((AutomationIssueKind::Failure, failed_at)),
        (AutomationStatus::Paused, _)
            if automation.pause_cause == Some(AutomationPauseCause::RepeatedFailures)
                && failed_at.is_some() =>
        {
            Some((AutomationIssueKind::Failure, failed_at))
        }
        _ => None,
    };
    let Some((kind, at)) = arose else {
        return Ok(None);
    };
    let at = at.unwrap_or(automation.updated_at);
    let seen: Option<i64> = conn
        .prepare_cached("SELECT issue_seen_at FROM automations WHERE id = ?1")
        .map_err(sql)?
        .query_row([&automation.definition.id], |row| row.get(0))
        .optional()
        .map_err(sql)?
        .flatten();
    Ok(Some(AutomationIssue {
        kind,
        at,
        unseen: seen != Some(at),
    }))
}

fn deleted_at(conn: &Connection, session_id: &str) -> Result<Option<i64>, BackendError> {
    conn.prepare_cached("SELECT deleted_at FROM automation_lost_targets WHERE session_id = ?1")
        .map_err(sql)?
        .query_row([session_id], |row| row.get(0))
        .optional()
        .map_err(sql)
}

pub(crate) fn mark_issue_seen(
    tx: &Transaction<'_>,
    app: AppId,
    id: &str,
    at: i64,
) -> Result<bool, BackendError> {
    if store::owned(tx, id, app)?.is_none() {
        return Err(store::not_found(id));
    }
    let marked = tx
        .prepare_cached(
            "UPDATE automations SET issue_seen_at = ?2 \
             WHERE id = ?1 AND issue_seen_at IS NOT ?2",
        )
        .map_err(sql)?
        .execute(params![id, at])
        .map_err(sql)?;
    Ok(marked > 0)
}

pub(crate) fn saved(previous: Option<&Automation>, automation: &mut Automation) {
    let was_enabled = previous.is_some_and(|previous| previous.definition.enabled);
    if automation.definition.enabled || was_enabled {
        automation.pause_cause = None;
    }
    if automation.definition.enabled && !was_enabled {
        automation.failed_in_a_row = 0;
    }
}

pub(crate) struct TargetWork {
    pub id: String,
    pub title: String,
    pub cwd: String,
    pub removed: bool,
}

pub(crate) fn target_work(
    conn: &Connection,
    app: AppId,
    id: &str,
) -> Result<Option<TargetWork>, BackendError> {
    let Some(host) = sessions_tx::session(conn, id)?.filter(|host| host.app == app) else {
        return Ok(None);
    };
    Ok(Some(TargetWork {
        id: id.to_owned(),
        title: host.session.title.clone(),
        cwd: session_work_cwd(&host.session).to_owned(),
        removed: host.session.worktree_removed,
    }))
}

pub(crate) fn no_working_copy(title: &str) -> BackendError {
    BackendError::new(ErrorCode::Conflict, format!("{title} has no working copy"))
        .with_reason("automation_target_no_working_copy")
}

pub(crate) fn lost(target: &AutomationTargetSession) -> Option<BackendError> {
    let id = &target.session_id;
    let title = target.title.as_deref().unwrap_or(id);
    let message = match target.state {
        AutomationTargetState::Live => return None,
        AutomationTargetState::Archived => format!(
            "{title} is archived. Restore it with sessions unarchive --sessionId {id}, or pass \
             --target new or another session's id, to run this automation again."
        ),
        AutomationTargetState::Deleted | AutomationTargetState::Unknown => format!(
            "{title} was deleted. Pass --target new or another session's id to run this \
             automation again."
        ),
    };
    Some(BackendError::new(ErrorCode::Conflict, message).with_reason("automation_target_lost"))
}

pub(crate) fn target_lost(message: &str) -> BackendError {
    BackendError::new(ErrorCode::Conflict, message.to_owned()).with_reason("automation_target_lost")
}

pub(crate) fn refuse_lost(conn: &Connection, app: AppId, id: &str) -> Result<(), BackendError> {
    let Some(automation) = store::owned(conn, id, app)? else {
        return Ok(());
    };
    let Some(target) = &automation.definition.target_session_id else {
        return Ok(());
    };
    match lost(&target_session(conn, app, target)?) {
        Some(lost) => Err(lost),
        None => Ok(()),
    }
}

fn note_run(
    automation: &mut Automation,
    run: &AutomationRun,
    newer: &[AutomationRunStatus],
) -> bool {
    let failure = |status: &AutomationRunStatus| {
        matches!(
            status,
            AutomationRunStatus::Failed | AutomationRunStatus::Interrupted
        )
    };
    let newer_failure = newer.iter().any(failure);
    let newer_success = newer.contains(&AutomationRunStatus::Succeeded);
    match run.status {
        AutomationRunStatus::Succeeded if !newer_failure => {
            automation.failure = None;
            automation.failed_in_a_row = 0;
            false
        }
        status if failure(&status) && !newer_success => {
            if !newer_failure {
                automation.failure = Some(AutomationFailure {
                    run_id: run.id.clone(),
                    at: run.completed_at.unwrap_or(run.created_at),
                    reason: run.error.clone().unwrap_or_else(|| RUN_FAILED.to_owned()),
                    undelivered: undelivered(automation, run),
                    session_id: run.session_id.clone(),
                });
            }
            if status == AutomationRunStatus::Interrupted {
                return false;
            }
            automation.failed_in_a_row += 1;
            let pause = automation.definition.enabled
                && automation.failed_in_a_row >= FAILURES_BEFORE_PAUSE;
            if pause {
                automation.definition.enabled = false;
                automation.next_run_at = None;
                automation.pause_cause = Some(AutomationPauseCause::RepeatedFailures);
            }
            pause
        }
        _ => false,
    }
}

fn undelivered(automation: &Automation, run: &AutomationRun) -> bool {
    automation.definition.target_session_id.is_some() && run.path.is_none()
}

pub(crate) fn noted(
    tx: &Transaction<'_>,
    automation: &mut Automation,
    run: &AutomationRun,
    now: i64,
) -> Result<bool, BackendError> {
    let newer = tx
        .prepare_cached(
            "SELECT status FROM automation_runs WHERE automation_id = ?1 \
             AND (created_at > ?2 OR (created_at = ?2 AND id > ?3))",
        )
        .map_err(sql)?
        .query_map(params![run.automation_id, run.created_at, run.id], |row| {
            row.get::<_, String>(0)
        })
        .map_err(sql)?
        .map(|status| status.map(|status| AutomationRunStatus::parse(&status)))
        .collect::<Result<Vec<_>, _>>()
        .map_err(sql)?;
    let paused = note_run(automation, run, &newer);
    if paused {
        let target = automation.definition.target_session_id.as_deref();
        followups::paused(tx, automation, target, PAUSED_AFTER_FAILURES, now)?;
    } else if matches!(
        run.status,
        AutomationRunStatus::Failed | AutomationRunStatus::Interrupted
    ) {
        followups::run_failed(tx, automation, run, undelivered(automation, run), now)?;
    }
    Ok(paused)
}

pub(crate) fn dismiss_failure(
    tx: &Transaction<'_>,
    app: AppId,
    id: &str,
    run_id: &str,
) -> Result<bool, BackendError> {
    let Some(mut automation) = store::owned(tx, id, app)? else {
        return Err(store::not_found(id));
    };
    if automation
        .failure
        .as_ref()
        .is_none_or(|failure| failure.run_id != run_id)
    {
        return Ok(false);
    }
    automation.failure = None;
    store::write_automation(tx, &automation)?;
    Ok(true)
}

pub(crate) fn describe_runs(
    conn: &Connection,
    app: AppId,
    runs: &mut [AutomationRun],
) -> Result<(), BackendError> {
    for run in runs {
        let (Some(session_id), None) = (&run.session_id, &run.environment_id) else {
            continue;
        };
        let mut session = target_session(conn, app, session_id)?;
        if session.state == AutomationTargetState::Deleted {
            session.title = run.session.as_ref().and_then(|kept| kept.title.clone());
        }
        run.session = Some(session);
    }
    Ok(())
}

fn keep_run_titles(tx: &Transaction<'_>, session_id: &str) -> Result<(), BackendError> {
    let Some(summary) = sessions_tx::summary(tx, session_id)? else {
        return Ok(());
    };
    let ids: Vec<String> = tx
        .prepare_cached("SELECT id FROM automation_runs WHERE session_id = ?1")
        .map_err(sql)?
        .query_map([session_id], |row| row.get(0))
        .map_err(sql)?
        .collect::<Result<_, _>>()
        .map_err(sql)?;
    for id in ids {
        let mut run = store::run(tx, &id)?;
        run.session = Some(AutomationTargetSession {
            session_id: session_id.to_owned(),
            title: Some(summary.title.clone()),
            state: AutomationTargetState::Deleted,
            archived_by: None,
        });
        store::write_run(tx, &run)?;
    }
    Ok(())
}

pub(crate) fn record_path(
    tx: &Transaction<'_>,
    run_id: &str,
    path: AutomationRunPath,
    message_id: Option<String>,
) -> Result<(), BackendError> {
    let mut run = store::run(tx, run_id)?;
    run.path = Some(path);
    run.message_id = message_id;
    store::write_run(tx, &run)
}

pub(crate) fn unplace(tx: &Transaction<'_>, run_id: &str) -> Result<(), BackendError> {
    let mut run = store::run(tx, run_id)?;
    run.path = None;
    run.message_id = None;
    run.session_id = None;
    store::write_run(tx, &run)?;
    tx.prepare_cached("UPDATE automation_runs SET send_command_id = NULL WHERE id = ?1")
        .map_err(sql)?
        .execute([run_id])
        .map_err(sql)?;
    Ok(())
}

pub(crate) fn run_session_place(
    conn: &Connection,
    app: AppId,
    target: &str,
) -> Result<(HarnessId, u32), BackendError> {
    let Some(summary) = summary_of(conn, app, target)? else {
        return Err(target_lost(TARGET_DELETED));
    };
    let mut depth = 1;
    let mut parent = summary.parent_session_id.clone();
    while let Some(id) = parent {
        depth += 1;
        parent = sessions_tx::summary(conn, &id)?.and_then(|above| above.parent_session_id);
    }
    Ok((summary.harness, depth))
}

pub(crate) const FALLBACK_MODELS: u64 = 5;

pub(crate) fn check_fallback_models(
    models: &[FallbackModel],
    known: &KnownIds,
) -> Result<(), BackendError> {
    let actual = models.len() as u64;
    if actual > FALLBACK_MODELS {
        let limit = LimitExceeded {
            name: "automation_fallback_models",
            limit: FALLBACK_MODELS,
            actual,
        };
        return Err(BackendError::limit(limit, "Name fewer fallback models:"));
    }
    let same = |a: &FallbackModel, b: &FallbackModel| a.harness == b.harness && a.model == b.model;
    if let Some((index, twice)) = models
        .iter()
        .enumerate()
        .find(|(index, model)| models[..*index].iter().any(|earlier| same(earlier, model)))
    {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            format!(
                "The fallback model {} {} is listed twice (at {} and {}); name each once. \
                 Run models list for the others.",
                twice.harness.as_str(),
                twice.model,
                models
                    .iter()
                    .position(|model| same(model, twice))
                    .unwrap_or_default()
                    + 1,
                index + 1
            ),
        )
        .with_reason("invalid_automation"));
    }
    match models
        .iter()
        .find(|model| !known.harnesses.contains(&model.harness) || model.model.trim().is_empty())
    {
        Some(unknown) => Err(BackendError::new(
            ErrorCode::BadRequest,
            format!(
                "The fallback model {} {} isn't one this daemon can run; run models list for \
                 the ones it can.",
                unknown.harness.as_str(),
                unknown.model
            ),
        )
        .with_reason("invalid_automation")),
        None => Ok(()),
    }
}

pub(crate) fn check_modes(input: &AutomationUpsert) -> Result<(), BackendError> {
    let unknown = [
        ("runtime", input.runtime_mode == RuntimeMode::Unknown),
        (
            "workspace",
            input.workspace_mode == AutomationWorkspaceMode::Unknown,
        ),
    ];
    match unknown.iter().find(|(_, unknown)| *unknown) {
        Some((mode, _)) => Err(BackendError::new(
            ErrorCode::BadRequest,
            format!("The automation's {mode} mode isn't one this daemon knows."),
        )
        .with_reason("invalid_automation")),
        None => Ok(()),
    }
}

pub(crate) fn check_new_chat_options(input: &AutomationUpsert) -> Result<(), BackendError> {
    if input.target_session_id.is_none() {
        return Ok(());
    }
    let refused = [
        ("sessionFolderId", !input.session_folder_id.is_empty()),
        ("title", input.title.is_some()),
        ("mascot", input.mascot.is_some()),
        ("reuseSession", input.reuse_session),
        (
            "workspaceMode existing",
            input.workspace_mode == AutomationWorkspaceMode::Existing,
        ),
    ];
    match refused.iter().find(|(_, given)| *given) {
        Some((option, _)) => Err(BackendError::new(
            ErrorCode::BadRequest,
            format!(
                "{option} is for a new chat each run; a run into a session doesn't take it. \
                 Drop it, or pass --target new."
            ),
        )
        .with_reason("invalid_automation")),
        None => Ok(()),
    }
}

pub(crate) fn unlisted_fallback(
    catalog: &HostModelCatalog,
    models: &[FallbackModel],
) -> Option<BackendError> {
    let listed = |model: &FallbackModel| {
        catalog
            .models
            .get(&model.harness)
            .is_some_and(|listed| listed.iter().any(|entry| entry.id == model.model))
    };
    models.iter().find(|model| !listed(model)).map(|unknown| {
        BackendError::new(
            ErrorCode::BadRequest,
            format!(
                "Unknown fallback model {} {}; run models list for exact model IDs.",
                unknown.harness.as_str(),
                unknown.model
            ),
        )
        .with_reason("invalid_automation")
    })
}

pub(crate) fn validate_target(
    tx: &Transaction<'_>,
    input: &AutomationUpsert,
    app: AppId,
) -> Result<(), BackendError> {
    let Some(target) = &input.target_session_id else {
        return Ok(());
    };
    let refused = |message: &str| {
        BackendError::new(ErrorCode::BadRequest, message.to_owned())
            .with_reason("invalid_automation")
    };
    let unchanged = store::owned(tx, &input.id, app)?
        .is_some_and(|stored| stored.definition.target_session_id.as_ref() == Some(target));
    let summary = match summary_of(tx, app, target)? {
        Some(summary) if !summary.archived => summary,
        _ if unchanged && !input.enabled => return Ok(()),
        _ if unchanged => {
            let lost = lost(&target_session(tx, app, target)?);
            return Err(lost.unwrap_or_else(|| target_lost(TARGET_DELETED)));
        }
        Some(archived) => {
            return Err(refused(&format!(
                "{} ({target}) is archived. Unarchive it with sessions unarchive --sessionId \
                 {target}, or pass --target new.",
                archived.title
            )));
        }
        None => {
            return Err(BackendError::new(
                ErrorCode::NotFound,
                format!(
                    "targetSessionId {target}: no session of this app has that id. Pass a live \
                     session's id, or --target new."
                ),
            )
            .with_reason("automation_target_not_found"));
        }
    };
    if is_run_session(&summary) {
        return Err(refused(
            "targetSessionId names an automation's run session, which ends with its run.",
        ));
    }
    let project = sessions_tx::project(tx, &summary.project_id)?;
    if path_key(&project.cwd) != path_key(&input.cwd) {
        return Err(refused(
            "cwd must be the project folder of the targetSessionId session.",
        ));
    }
    if !unchanged && target_work(tx, app, target)?.is_some_and(|work| work.removed) {
        return Err(no_working_copy(&summary.title));
    }
    Ok(())
}

pub(crate) fn is_run_session(summary: &HostSessionSummary) -> bool {
    summary
        .attributes
        .get(AUTOMATION_ATTRIBUTES)
        .is_some_and(|values| values.contains_key(RUN_AUTOMATION_ID))
}

pub(crate) fn forget_untargeted(tx: &Transaction<'_>) -> Result<(), BackendError> {
    tx.prepare_cached(
        "DELETE FROM automation_lost_targets WHERE session_id NOT IN (\
         SELECT json_extract(definition, '$.targetSessionId') FROM automations \
         WHERE json_valid(definition) \
         AND json_extract(definition, '$.targetSessionId') IS NOT NULL)",
    )
    .map_err(sql)?
    .execute([])
    .map_err(sql)?;
    Ok(())
}

pub(crate) fn links(
    conn: &Connection,
    app: AppId,
    members: &[String],
) -> Result<Vec<AutomationLink>, BackendError> {
    let automations: Vec<Automation> = store::list(conn)?
        .into_iter()
        .filter(|automation| automation.app == app)
        .collect();
    let link = |automation: &Automation, member: &str, relation| AutomationLink {
        automation_id: automation.definition.id.clone(),
        name: automation.definition.name.clone(),
        enabled: automation.definition.enabled,
        session_id: member.to_owned(),
        relation,
        failure: automation.failure.clone(),
    };
    let mut links = Vec::new();
    for member in members {
        let Some(summary) = summary_of(conn, app, member)? else {
            continue;
        };
        for automation in &automations {
            let definition = &automation.definition;
            if definition.target_session_id.as_ref() == Some(member) {
                links.push(link(automation, member, AutomationLinkRelation::Delivers));
            }
            if definition.creator_session_id.as_ref() == Some(member) {
                links.push(link(automation, member, AutomationLinkRelation::Created));
            }
        }
        if let Some(started) = summary.automation_id.as_ref().and_then(|id| {
            automations
                .iter()
                .find(|automation| &automation.definition.id == id)
        }) {
            links.push(link(started, member, AutomationLinkRelation::Started));
        }
    }
    Ok(links)
}

pub(crate) fn grant(
    tx: &Transaction<'_>,
    app: AppId,
    automation_id: &str,
    session_id: &str,
) -> Result<(), BackendError> {
    if store::owned(tx, automation_id, app)?.is_none() {
        return Err(store::not_found(automation_id));
    }
    let Some(summary) = summary_of(tx, app, session_id)? else {
        return Err(BackendError::new(
            ErrorCode::NotFound,
            format!("Session {session_id} not found"),
        ));
    };
    if summary.automation_id.is_some() || summary.parent_session_id.is_some() {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            "Only a session the user started can manage an automation: an automation or \
             another session started this one.",
        )
        .with_reason("automation_grant_refused"));
    }
    tx.prepare_cached(
        "INSERT OR IGNORE INTO automation_grants (session_id, automation_id) VALUES (?1, ?2)",
    )
    .map_err(sql)?
    .execute(params![session_id, automation_id])
    .map_err(sql)?;
    Ok(())
}

pub(crate) fn granted(conn: &Connection, session_id: &str) -> Result<Vec<String>, BackendError> {
    conn.prepare_cached(
        "SELECT automation_id FROM automation_grants WHERE session_id = ?1 ORDER BY automation_id",
    )
    .map_err(sql)?
    .query_map([session_id], |row| row.get(0))
    .map_err(sql)?
    .collect::<Result<_, _>>()
    .map_err(sql)
}

fn delivered_into(
    conn: &Connection,
    app: Option<AppId>,
    session_id: &str,
) -> Result<bool, rusqlite::Error> {
    conn.prepare_cached(DELIVERED_INTO)?
        .exists(params![app.map(|app| app.as_str().to_owned()), session_id])
}

const DELIVERED_INTO: &str = "SELECT 1 FROM automations WHERE target_session_id = ?2 \
     AND (?1 IS NULL OR app = ?1) LIMIT 1";

const DELIVERING_INTO: &str =
    "SELECT id FROM automations WHERE target_session_id = ?1 AND app = ?2";

fn delivering_into(
    conn: &Connection,
    app: AppId,
    session_id: &str,
) -> Result<Vec<String>, BackendError> {
    conn.prepare_cached(DELIVERING_INTO)
        .map_err(sql)?
        .query_map(params![session_id, app.as_str()], |row| row.get(0))
        .map_err(sql)?
        .collect::<Result<_, _>>()
        .map_err(sql)
}

#[derive(Clone)]
pub struct AutomationTargets {
    clock: Clock,
    changes: watch::Sender<u64>,
}

impl AutomationTargets {
    pub(crate) fn new(clock: Clock, changes: watch::Sender<u64>) -> AutomationTargets {
        AutomationTargets { clock, changes }
    }
}

impl AutoArchiveKeep for AutomationTargets {
    fn kept(
        &self,
        conn: &Connection,
        app: AppId,
        session_ids: &[String],
    ) -> Result<bool, SessionError> {
        for id in session_ids {
            if delivered_into(conn, Some(app), id)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

impl SessionDeletions for AutomationTargets {
    fn deleted(&self, _tx: &Transaction<'_>, _members: &[String]) -> Result<(), rusqlite::Error> {
        Ok(())
    }

    fn deleting(&self, tx: &Transaction<'_>, members: &[String]) -> Result<(), rusqlite::Error> {
        let now = self.clock.now_ms();
        for member in members {
            tx.prepare_cached("DELETE FROM automation_grants WHERE session_id = ?1")?
                .execute([member])?;
            keep_run_titles(tx, member).map_err(required)?;
            if !delivered_into(tx, None, member)? {
                continue;
            }
            let Some(summary) = sessions_tx::summary(tx, member).map_err(required)? else {
                continue;
            };
            tx.prepare_cached(
                "INSERT INTO automation_lost_targets (session_id, title, deleted_at) \
                 VALUES (?1, ?2, ?3) ON CONFLICT (session_id) DO UPDATE SET \
                 title = excluded.title, deleted_at = excluded.deleted_at",
            )?
            .execute(params![member, summary.title, now])?;
        }
        Ok(())
    }
}

impl AutomationDeliveries for AutomationTargets {
    fn pause_into(
        &self,
        tx: &Transaction<'_>,
        app: AppId,
        sessions: &[String],
        confirmed: bool,
    ) -> Result<PausedDeliveries, rusqlite::Error> {
        let now = self.clock.now_ms();
        let mut paused = Vec::new();
        let mut changed = false;
        for target in sessions {
            let state = target_session(tx, app, target).map_err(required)?.state;
            let (reason, alert, kept) = match state {
                AutomationTargetState::Archived => (
                    RUN_TARGET_ARCHIVED,
                    PAUSED_TARGET_ARCHIVED,
                    Some(target.as_str()),
                ),
                _ => (RUN_TARGET_DELETED, PAUSED_TARGET_DELETED, None),
            };
            for run in running_in(tx, target).map_err(required)? {
                let from = [AutomationRunStatus::Running];
                let cancelled = AutomationRunStatus::Cancelled;
                store::transition(tx, &run, &from, cancelled, None, Some(reason), now)
                    .map_err(required)?;
                changed = true;
            }
            for id in delivering_into(tx, app, target).map_err(required)? {
                let mut automation = store::get(tx, &id).map_err(required)?;
                if automation.definition.enabled {
                    automation.definition.enabled = false;
                    automation.next_run_at = None;
                    automation.updated_at = now;
                    automation.pause_cause = Some(AutomationPauseCause::TargetLost);
                    store::write_automation(tx, &automation).map_err(required)?;
                    store::cancel_waiting(tx, &id, now).map_err(required)?;
                    if !confirmed {
                        followups::paused(tx, &automation, kept, alert, now).map_err(required)?;
                    }
                    paused.push(AutomationSender {
                        id: id.clone(),
                        name: automation.definition.name.clone(),
                    });
                }
                for run in unfinished(tx, &id).map_err(required)? {
                    let from = [AutomationRunStatus::Pending, AutomationRunStatus::Running];
                    let cancelled = AutomationRunStatus::Cancelled;
                    store::transition(tx, &run, &from, cancelled, None, Some(reason), now)
                        .map_err(required)?;
                }
                changed = true;
            }
        }
        let changes = self.changes.clone();
        let wake = changed.then(|| -> AfterCommit {
            Box::new(move || changes.send_modify(|revision| *revision += 1))
        });
        Ok((paused, wake))
    }

    fn retire_failed(
        &self,
        tx: &Transaction<'_>,
        sessions: &[String],
    ) -> Result<Option<AfterCommit>, rusqlite::Error> {
        let now = self.clock.now_ms();
        let mut changed = false;
        for session in sessions {
            changed |= !end_settled_turns(tx, session, now)
                .map_err(required)?
                .is_empty();
        }
        let changes = self.changes.clone();
        Ok(changed.then(|| -> AfterCommit {
            Box::new(move || changes.send_modify(|revision| *revision += 1))
        }))
    }
}

fn end_settled_turns(
    tx: &Transaction<'_>,
    session_id: &str,
    now: i64,
) -> Result<Vec<String>, BackendError> {
    let mut changed = Vec::new();
    for (id, anchor) in store::held_sends(tx, session_id)? {
        let Some(Block::User(user)) = sessions_tx::block(tx, session_id, &anchor)? else {
            continue;
        };
        let Some(turn) = user.turn else {
            continue;
        };
        let Some(status) = store::run_status_of(turn.state) else {
            continue;
        };
        let running = [AutomationRunStatus::Running];
        if let Some(ended) =
            store::transition(tx, &id, &running, status, None, turn.error.as_deref(), now)?
        {
            changed.push(ended.automation_id);
        }
    }
    Ok(changed)
}

pub struct AutomationWorktrees(minicode_platform::store::Store);

impl AutomationWorktrees {
    pub fn new(store: minicode_platform::store::Store) -> AutomationWorktrees {
        AutomationWorktrees(store)
    }
}

pub(crate) const KEPT_FOR_TARGET: &str = "An automation delivers into a session in this worktree";

pub(crate) const KEPT_AS_EXISTING: &str = "An automation runs in this worktree";

impl WorktreeKeeps for AutomationWorktrees {
    fn kept<'a>(
        &'a self,
        path: &'a str,
        sessions: &'a [String],
    ) -> BoxFuture<'a, Result<Option<String>, BackendError>> {
        let (path, sessions) = (path.to_owned(), sessions.to_vec());
        Box::pin(store::read(&self.0, move |conn| {
            for session in &sessions {
                if delivered_into(conn, None, session).map_err(sql)? {
                    return Ok(Some(KEPT_FOR_TARGET.to_owned()));
                }
            }
            let named = conn
                .prepare_cached(
                    "SELECT 1 FROM automations \
                     WHERE json_extract(definition, '$.workspaceMode') = 'existing' \
                     AND json_extract(definition, '$.worktreeCwd') = ?1 LIMIT 1",
                )
                .map_err(sql)?
                .exists([&path])
                .map_err(sql)?;
            Ok(named.then(|| KEPT_AS_EXISTING.to_owned()))
        }))
    }
}

fn running_in(conn: &Connection, session_id: &str) -> Result<Vec<String>, BackendError> {
    conn.prepare_cached(
        "SELECT id FROM automation_runs WHERE session_id = ?1 AND status = 'running' \
         AND json_valid(run) \
         AND CASE WHEN json_valid(run) THEN json_extract(run, '$.environmentId') END IS NULL",
    )
    .map_err(sql)?
    .query_map([session_id], |row| row.get(0))
    .map_err(sql)?
    .collect::<Result<_, _>>()
    .map_err(sql)
}

fn unfinished(conn: &Connection, automation_id: &str) -> Result<Vec<String>, BackendError> {
    conn.prepare_cached(
        "SELECT id FROM automation_runs WHERE automation_id = ?1 \
         AND status IN ('pending', 'running')",
    )
    .map_err(sql)?
    .query_map([automation_id], |row| row.get(0))
    .map_err(sql)?
    .collect::<Result<_, _>>()
    .map_err(sql)
}

#[cfg(test)]
mod tests;
