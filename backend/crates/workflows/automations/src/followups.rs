use rusqlite::{Transaction, params};
use tokio_util::sync::CancellationToken;

use super::service::AutomationsService;
use super::store::{read, sql, write};
use minicode_kernel::LogCause;
use minicode_kernel::SessionId;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_notifications::service::NewNotification;
use minicode_protocol::AppId;
use minicode_protocol::automations::{
    AUTOMATION_ATTRIBUTES, Automation, AutomationRun, AutomationRunPath, RUN_AUTOMATION_ID,
    paused_alert_id,
};
use minicode_protocol::notifications::NotificationKind;
use minicode_protocol::settings::NotificationCategory;
use minicode_runtime::ModuleContext;
use minicode_sessions::api::tx as sessions_tx;

const ALERT: &str = "alert";
const DELETE_SESSION: &str = "deleteSession";

pub(crate) const RUN_FAILED_ALERT: &str = "Last run failed";
pub(crate) const RUN_UNDELIVERED_ALERT: &str = "Result not delivered";
pub(crate) const PAUSED_AFTER_FAILURES: &str = "Paused after 3 failed runs";
pub(crate) const PAUSED_TARGET_ARCHIVED: &str = "Paused when its session was archived";
pub(crate) const PAUSED_TARGET_DELETED: &str = "Paused when its session was deleted";

fn alert(
    tx: &Transaction<'_>,
    id: &str,
    automation: &Automation,
    session_id: Option<&str>,
    body: &str,
    at: i64,
) -> Result<(), BackendError> {
    tx.prepare_cached(
        "INSERT OR IGNORE INTO automation_followups \
         (id, kind, app, session_id, title, body, cwd, at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )
    .map_err(sql)?
    .execute(params![
        id,
        ALERT,
        automation.app.as_str(),
        session_id,
        automation.definition.name,
        body,
        automation.definition.cwd,
        at
    ])
    .map_err(sql)?;
    Ok(())
}

fn failed_id(run_id: &str) -> String {
    format!("automation-failed:{run_id}")
}

pub(crate) fn run_failed(
    tx: &Transaction<'_>,
    automation: &Automation,
    run: &AutomationRun,
    undelivered: bool,
    at: i64,
) -> Result<(), BackendError> {
    let body = match undelivered {
        true => RUN_UNDELIVERED_ALERT,
        false => RUN_FAILED_ALERT,
    };
    let session = automation
        .definition
        .target_session_id
        .as_deref()
        .or(run.session_id.as_deref());
    alert(tx, &failed_id(&run.id), automation, session, body, at)
}

pub(crate) fn settled(
    tx: &Transaction<'_>,
    run: &AutomationRun,
    environment_id: Option<&str>,
    session_id: &str,
) -> Result<(), BackendError> {
    let announced = environment_id.is_none()
        && sessions_tx::summary(tx, session_id)?
            .is_some_and(|summary| summary.parent_session_id.is_none());
    if announced {
        tx.prepare_cached("DELETE FROM automation_followups WHERE id = ?1")
            .map_err(sql)?
            .execute([failed_id(&run.id)])
            .map_err(sql)?;
    }
    Ok(())
}

pub(crate) fn paused(
    tx: &Transaction<'_>,
    automation: &Automation,
    session_id: Option<&str>,
    body: &str,
    at: i64,
) -> Result<(), BackendError> {
    let id = paused_alert_id(&automation.definition.id, at);
    alert(tx, &id, automation, session_id, body, at)
}

fn delete_session(
    tx: &Transaction<'_>,
    automation_id: &str,
    session_id: &str,
    at: i64,
) -> Result<(), BackendError> {
    tx.prepare_cached(
        "INSERT OR IGNORE INTO automation_followups (id, kind, session_id, automation_id, at) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .map_err(sql)?
    .execute(params![
        format!("delete-session:{session_id}"),
        DELETE_SESSION,
        session_id,
        automation_id,
        at
    ])
    .map_err(sql)?;
    Ok(())
}

pub(crate) fn delete_run_sessions(
    tx: &Transaction<'_>,
    runs: &[AutomationRun],
    at: i64,
) -> Result<(), BackendError> {
    for run in runs {
        if let (Some(AutomationRunPath::RunSession), Some(session_id), None) =
            (run.path, &run.session_id, &run.environment_id)
        {
            delete_session(tx, &run.automation_id, session_id, at)?;
        }
    }
    Ok(())
}

pub(crate) fn delete_orphaned_run_sessions(
    tx: &Transaction<'_>,
    at: i64,
) -> Result<(), BackendError> {
    let orphans: Vec<(String, String)> = tx
        .prepare_cached(
            "SELECT session_id, value FROM session_attributes WHERE namespace = ?1 AND key = ?2 \
             AND EXISTS (SELECT 1 FROM automations JOIN sessions \
             ON sessions.id = session_attributes.session_id \
             WHERE automations.id = session_attributes.value \
             AND sessions.created_at >= CASE WHEN json_valid(automations.definition) \
             THEN json_extract(automations.definition, '$.createdAt') END) \
             AND NOT EXISTS (SELECT 1 FROM automation_runs \
             WHERE automation_runs.session_id = session_attributes.session_id)",
        )
        .map_err(sql)?
        .query_map(params![AUTOMATION_ATTRIBUTES, RUN_AUTOMATION_ID], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .map_err(sql)?
        .collect::<Result<_, _>>()
        .map_err(sql)?;
    for (session_id, automation_id) in orphans {
        delete_session(tx, &automation_id, &session_id, at)?;
    }
    Ok(())
}

fn run_session_of(
    conn: &rusqlite::Connection,
    session_id: &str,
    automation_id: Option<&str>,
) -> Result<bool, BackendError> {
    let Some(automation_id) = automation_id else {
        return Ok(false);
    };
    conn.prepare_cached(
        "SELECT 1 FROM session_attributes WHERE session_id = ?1 AND namespace = ?2 \
         AND key = ?3 AND value = ?4",
    )
    .map_err(sql)?
    .exists(params![
        session_id,
        AUTOMATION_ATTRIBUTES,
        RUN_AUTOMATION_ID,
        automation_id
    ])
    .map_err(sql)
}

struct Followup {
    id: String,
    kind: String,
    app: Option<String>,
    session_id: Option<String>,
    automation_id: Option<String>,
    title: Option<String>,
    body: Option<String>,
    cwd: Option<String>,
    at: i64,
}

impl AutomationsService {
    pub(super) async fn follow_up(self, ctx: ModuleContext, stop: CancellationToken) {
        let notifications = self.inner.deps.notifications.clone();
        let mut changes = self.changes();
        let mut ready = false;
        loop {
            if !ready {
                match notifications.start(&ctx).await {
                    Ok(()) => ready = true,
                    Err(error) => warn("cannot initialize the notification settings", &error),
                }
            }
            if ready && let Err(error) = self.drain_followups().await {
                warn("cannot read the automations' follow-ups", &error);
            }
            tokio::select! {
                () = stop.cancelled() => return,
                changed = changes.changed() => if changed.is_err() { return },
            }
        }
    }

    async fn drain_followups(&self) -> Result<(), BackendError> {
        let pending = read(self.store(), |conn| {
            let mut statement = conn
                .prepare_cached(
                    "SELECT id, kind, app, session_id, automation_id, title, body, cwd, at \
                     FROM automation_followups ORDER BY at, id",
                )
                .map_err(sql)?;
            let rows = statement
                .query_map([], |row| {
                    Ok(Followup {
                        id: row.get(0)?,
                        kind: row.get(1)?,
                        app: row.get(2)?,
                        session_id: row.get(3)?,
                        automation_id: row.get(4)?,
                        title: row.get(5)?,
                        body: row.get(6)?,
                        cwd: row.get(7)?,
                        at: row.get(8)?,
                    })
                })
                .map_err(sql)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(sql)
        })
        .await?;
        for followup in pending {
            let id = followup.id.clone();
            match self.follow(followup).await {
                Ok(()) => {
                    write(self.store(), move |tx| {
                        tx.prepare_cached("DELETE FROM automation_followups WHERE id = ?1")
                            .map_err(sql)?
                            .execute([id])
                            .map_err(sql)?;
                        Ok(())
                    })
                    .await?;
                }
                Err(error) => warn("cannot finish an automation follow-up", &error),
            }
        }
        Ok(())
    }

    async fn follow(&self, followup: Followup) -> Result<(), BackendError> {
        if followup.kind == DELETE_SESSION {
            let Some(session_id) = followup.session_id else {
                return Ok(());
            };
            let (session, automation) = (session_id.clone(), followup.automation_id.clone());
            let runs_for = read(self.store(), move |conn| {
                run_session_of(conn, &session, automation.as_deref())
            })
            .await?;
            if !runs_for {
                tracing::warn!(
                    event = "automations.followups", subsystem = "automations",
                    outcome = "kept", session = %session_id,
                    automation = followup.automation_id.as_deref().unwrap_or_default(),
                    "a session that is not this automation's run session is not deleted"
                );
                return Ok(());
            }
            return match self
                .inner
                .deps
                .sessions
                .delete_unannounced(&SessionId(session_id))
                .await
            {
                Err(error) if error.code != ErrorCode::NotFound => Err(error),
                _ => Ok(()),
            };
        }
        let notifications = &self.inner.deps.notifications;
        let app = followup
            .app
            .as_deref()
            .and_then(|app| app.parse::<AppId>().ok());
        let new = NewNotification {
            id: Some(followup.id),
            kind: NotificationKind::Finished,
            session_id: followup.session_id.map(SessionId),
            project_id: followup
                .cwd
                .as_deref()
                .and_then(|cwd| notifications.project_for(cwd)),
            category: NotificationCategory::AutomationFinished,
            title: followup.title.unwrap_or_default(),
            body: followup.body,
            occurred_at: Some(followup.at),
            app,
        };
        notifications.notify_automation_alert(new).await.map(drop)
    }
}

fn warn(what: &str, error: &BackendError) {
    tracing::warn!(
        error_kind = %error.cause(),
        event = "automations.followups",
        subsystem = "automations",
        outcome = "error",
        "{what}: {error}"
    );
}
