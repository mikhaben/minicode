use minicode_kernel::LogCause;
use std::time::Duration;

use jiff::Timestamp;
use rusqlite::params;
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;

use super::service::AutomationsService;
use super::store::{read, write};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{LimitExceeded, SessionId};
use minicode_notifications::service::NewNotification;
use minicode_protocol::AppId;
use minicode_protocol::automations::{
    Acknowledged, RemindersClearParams, RemindersSetParams, SessionReminder,
};
use minicode_protocol::notifications::{Notification, NotificationKind};
use minicode_protocol::sessions::Block;
use minicode_protocol::settings::NotificationCategory;
use minicode_runtime::ModuleContext;
use minicode_sessions::api::tx;

const REMINDER_SCAN: Duration = Duration::from_secs(5);

const REMINDER_BODY: &str = "Reminder: continue this conversation.";

impl AutomationsService {
    pub(crate) async fn reminders(&self, app: AppId) -> Result<Vec<SessionReminder>, BackendError> {
        read(self.store(), move |conn| {
            let rows: Vec<(String, i64, Option<i64>)> = conn
                .prepare_cached(
                    "SELECT r.session_id, r.due_at, r.fired_at FROM session_reminders r \
                     JOIN sessions s ON s.id = r.session_id WHERE s.app = ?1 \
                     ORDER BY r.due_at, r.session_id",
                )
                .map_err(sql)?
                .query_map([app.as_str()], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })
                .map_err(sql)?
                .collect::<Result<_, _>>()
                .map_err(sql)?;
            let mut reminders = Vec::with_capacity(rows.len());
            for (session_id, due_at, fired_at) in rows {
                let Some(summary) = tx::summary(conn, &session_id)? else {
                    continue;
                };
                reminders.push(SessionReminder {
                    title: title(&summary.title, summary.harness.as_str()),
                    harness: summary.harness,
                    cwd: summary.cwd,
                    session_id,
                    due_at,
                    fired_at,
                });
            }
            Ok(reminders)
        })
        .await
    }

    pub(crate) async fn set_reminder(
        &self,
        params: RemindersSetParams,
        app: AppId,
    ) -> Result<Acknowledged, BackendError> {
        let max = Timestamp::MAX.as_millisecond();
        if params.due_at > max {
            return Err(BackendError::limit(
                LimitExceeded {
                    name: "reminder_due_at_ms",
                    limit: max.unsigned_abs(),
                    actual: params.due_at.unsigned_abs(),
                },
                "Choose a reminder time the daemon can represent:",
            ));
        }
        let now = self.now();
        if params.due_at <= now {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "Choose a reminder time in the future.",
            ));
        }
        write(self.store(), move |tx| {
            let saved = tx::session(tx, &params.session_id)?.is_some_and(|value| {
                value.app == app
                    && value.session.inbox_ask.is_none()
                    && value
                        .session
                        .blocks
                        .iter()
                        .any(|block| matches!(&**block, Block::User(user) if !user.draft))
            });
            if !saved {
                return Err(BackendError::new(
                    ErrorCode::BadRequest,
                    "This conversation must be saved before adding a reminder.",
                ));
            }
            tx.prepare_cached(
                "INSERT INTO session_reminders (session_id, due_at) VALUES (?1, ?2) \
                 ON CONFLICT (session_id) DO UPDATE SET due_at = excluded.due_at, fired_at = NULL",
            )
            .map_err(sql)?
            .execute(params![params.session_id, params.due_at])
            .map_err(sql)?;
            Ok(())
        })
        .await?;
        Ok(Acknowledged::ok())
    }

    pub(crate) async fn clear_reminder(
        &self,
        params: RemindersClearParams,
        app: AppId,
    ) -> Result<Acknowledged, BackendError> {
        write(self.store(), move |tx| {
            tx.prepare_cached(
                "DELETE FROM session_reminders WHERE session_id = ?1 \
                 AND (?2 IS NULL OR due_at = ?2) \
                 AND session_id IN (SELECT id FROM sessions WHERE app = ?3)",
            )
            .map_err(sql)?
            .execute(params![
                params.session_id,
                params.expected_due_at,
                app.as_str()
            ])
            .map_err(sql)?;
            Ok(())
        })
        .await?;
        Ok(Acknowledged::ok())
    }

    pub(super) async fn run_reminders(self, ctx: ModuleContext, stop: CancellationToken) {
        let mut interval = tokio::time::interval(REMINDER_SCAN);
        interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let notifications = self.inner.deps.notifications.clone();
        let mut ready = false;
        loop {
            tokio::select! {
                () = stop.cancelled() => return,
                _ = interval.tick() => {}
            }
            if !ready {
                let started = tokio::select! {
                    () = stop.cancelled() => return,
                    started = notifications.start(&ctx) => started,
                };
                match started {
                    Ok(()) => ready = true,
                    Err(error) => {
                        warn("cannot initialize the notification settings", &error);
                        continue;
                    }
                }
            }
            if !self.available() {
                continue;
            }
            if let Err(error) = self.scan_reminders().await {
                warn("cannot check reminders", &error);
            }
        }
    }

    async fn scan_reminders(&self) -> Result<(), BackendError> {
        let now = self.now();
        let notifications = self.inner.deps.notifications.clone();
        let banner = notifications.clone();
        let inserted = write(self.store(), move |tx| {
            let due: Vec<(String, i64)> = tx
                .prepare_cached(
                    "SELECT session_id, due_at FROM session_reminders \
                     WHERE fired_at IS NULL AND due_at <= ?1 ORDER BY due_at, session_id",
                )
                .map_err(sql)?
                .query_map([now], |row| Ok((row.get(0)?, row.get(1)?)))
                .map_err(sql)?
                .collect::<Result<_, _>>()
                .map_err(sql)?;
            let mut inserted = false;
            for (session_id, due_at) in due {
                tx.prepare_cached(
                    "UPDATE session_reminders SET fired_at = ?2 \
                     WHERE session_id = ?1 AND fired_at IS NULL",
                )
                .map_err(sql)?
                .execute(params![session_id, now])
                .map_err(sql)?;
                let Some(summary) = tx::summary(tx, &session_id)? else {
                    continue;
                };
                let Some(app) = tx::app(tx, &session_id)? else {
                    continue;
                };
                let Some(project) = banner.project_for(&summary.cwd) else {
                    continue;
                };
                let new = NewNotification {
                    id: Some(format!("reminder:{session_id}:{due_at}")),
                    kind: NotificationKind::Reminder,
                    project_id: Some(project),
                    category: NotificationCategory::Reminders,
                    title: title(&summary.title, summary.harness.as_str()),
                    body: Some(REMINDER_BODY.to_owned()),
                    occurred_at: Some(due_at),
                    session_id: Some(SessionId(session_id)),
                    app: Some(app),
                };
                inserted |= banner
                    .insert_in(tx, &new, now)
                    .map_err(sql)?
                    .is_some_and(|row| row.inserted);
            }
            Ok(inserted)
        })
        .await?;
        if inserted {
            notifications.committed();
        }
        Ok(())
    }

    pub(super) async fn follow_consumed(
        self,
        mut consumed: broadcast::Receiver<Vec<Notification>>,
        stop: CancellationToken,
    ) {
        let mut reconcile = match self.clear_opened().await {
            Ok(()) => false,
            Err(error) => {
                warn("cannot reconcile opened reminders", &error);
                true
            }
        };
        let mut interval =
            tokio::time::interval_at(tokio::time::Instant::now() + REMINDER_SCAN, REMINDER_SCAN);
        interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            let received = tokio::select! {
                () = stop.cancelled() => return,
                received = consumed.recv() => received,
                _ = interval.tick(), if reconcile => {
                    match self.clear_opened().await {
                        Ok(()) => reconcile = false,
                        Err(error) => warn("cannot reconcile opened reminders", &error),
                    }
                    continue;
                }
            };
            let cleared = match received {
                Ok(banners) => {
                    let announced: Vec<(String, i64)> =
                        banners.iter().filter_map(announced).collect();
                    self.clear_announced(announced).await
                }
                Err(RecvError::Lagged(_)) => self.clear_opened().await,
                Err(RecvError::Closed) => return,
            };
            if let Err(error) = cleared {
                warn("cannot clear an opened reminder", &error);
                reconcile = true;
            }
        }
    }

    async fn clear_announced(&self, announced: Vec<(String, i64)>) -> Result<(), BackendError> {
        if announced.is_empty() {
            return Ok(());
        }
        write(self.store(), move |tx| {
            for (session_id, due_at) in &announced {
                tx.prepare_cached(
                    "DELETE FROM session_reminders WHERE session_id = ?1 AND due_at = ?2",
                )
                .map_err(sql)?
                .execute(params![session_id, due_at])
                .map_err(sql)?;
            }
            Ok(())
        })
        .await
    }

    async fn clear_opened(&self) -> Result<(), BackendError> {
        let opened = read(self.store(), |conn| {
            conn.prepare_cached(
                "SELECT id FROM notifications \
                 WHERE kind = 'reminder' AND open_consumed_at IS NOT NULL",
            )
            .map_err(sql)?
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(sql)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(sql)
        })
        .await?;
        let announced = opened.iter().filter_map(|id| due_of(id)).collect();
        self.clear_announced(announced).await
    }
}

fn announced(banner: &Notification) -> Option<(String, i64)> {
    if banner.kind != NotificationKind::Reminder {
        return None;
    }
    let (session_id, due_at) = due_of(&banner.id)?;
    (banner.session_id.as_deref() == Some(session_id.as_str())).then_some((session_id, due_at))
}

fn due_of(id: &str) -> Option<(String, i64)> {
    let rest = id.strip_prefix("reminder:")?;
    let (session_id, due) = rest.rsplit_once(':')?;
    if session_id.is_empty() || due.is_empty() || !due.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let due: i64 = due.parse().ok()?;
    (due < (1 << 53)).then(|| (session_id.to_owned(), due))
}

fn title(title: &str, harness: &str) -> String {
    if title.is_empty() {
        harness.to_owned()
    } else {
        title.to_owned()
    }
}

fn sql(error: rusqlite::Error) -> BackendError {
    BackendError::new(
        ErrorCode::Internal,
        format!("cannot read or write reminders: {error}"),
    )
}

fn warn(what: &str, error: &BackendError) {
    tracing::warn!(
        error_kind = %error.cause(),
        event = "automations.reminders",
        subsystem = "automations",
        outcome = "error",
        "{what}: {error}"
    );
}
