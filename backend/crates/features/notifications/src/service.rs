use minicode_kernel::LogCause;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde_json::Value;
use tokio::sync::{broadcast, watch};

use minicode_display::paths::{looks_like_project, path_key};
use minicode_harness::api::HarnessRegistry;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{ClientId, Clock, SessionId};
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::Namespace;
use minicode_protocol::notifications::{Notification, NotificationKind};
use minicode_protocol::sessions::{ActorKind, Block, TurnState};
use minicode_protocol::settings::{
    Mute, NotificationCategory, NotificationPreference, NotificationSource, SettingKey,
};
use minicode_protocol::{AppId, HarnessId};
use minicode_runtime::settings::SettingsService;
use minicode_runtime::{ClientInfo, ClientRequests, ModuleContext, TopicItem};
use minicode_sessions::ports::{AfterCommit, SettledTurn, SettledTurns};

use super::text::{SessionEvent, session_text};

const RETENTION_MS: i64 = 30 * 24 * 60 * 60_000;

const MAX_PENDING_PER_KIND: i64 = 100;

const CONSUMED_CAPACITY: usize = 1024;

const COLUMNS: &str = "id, kind, session_id, project_id, category, title, body, created_at, \
     acknowledged_at, opened_at, open_consumed_at";

const SEEN_BY_APP: &str = "SELECT n.id, n.kind, n.session_id, n.project_id, n.category, n.title, \
     n.body, n.created_at, \
     COALESCE(n.acknowledged_at, s.acknowledged_at) AS acknowledged_at, \
     COALESCE(n.opened_at, s.opened_at) AS opened_at, \
     COALESCE(n.open_consumed_at, s.open_consumed_at) AS open_consumed_at \
     FROM notifications n LEFT JOIN account_notice_states s \
     ON n.app IS NULL AND s.id = n.id AND s.app = ?1 \
     WHERE n.app = ?1 OR n.app IS NULL";

const ACCOUNT_NOTICE_STATE: &str = "INSERT OR IGNORE INTO account_notice_states (id, app) \
     SELECT id, ?2 FROM notifications WHERE id = ?1 AND app IS NULL";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewNotification {
    pub id: Option<String>,
    pub kind: NotificationKind,
    pub session_id: Option<SessionId>,
    pub project_id: Option<String>,
    pub category: NotificationCategory,
    pub title: String,
    pub body: Option<String>,
    pub occurred_at: Option<i64>,
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inserted {
    pub notification: Notification,
    pub inserted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertedNotification {
    pub row: Notification,
    pub app: AppId,
    pub failed: bool,
    pub background_running: bool,
    pub alert_text: Option<String>,
}

pub trait NotificationSink: Send + Sync {
    fn inserted(&self, event: InsertedNotification);
}

#[derive(Clone)]
pub struct NotificationService {
    inner: Arc<Inner>,
    sink: Option<Arc<dyn NotificationSink>>,
}

struct Inner {
    store: Store,
    clock: Clock,
    settings: SettingsService,
    harnesses: HarnessRegistry,
    started: OnceLock<Started>,
    changes: watch::Sender<u64>,
    consumed: broadcast::Sender<Vec<Notification>>,
    candidates: Mutex<HashMap<ClientId, usize>>,
}

struct Started {
    requests: ClientRequests,
    namespace: Namespace,
    settings: watch::Receiver<TopicItem>,
}

impl NotificationService {
    pub fn new(
        store: Store,
        clock: Clock,
        settings: SettingsService,
        harnesses: HarnessRegistry,
    ) -> NotificationService {
        NotificationService {
            inner: Arc::new(Inner {
                store,
                clock,
                settings,
                harnesses,
                started: OnceLock::new(),
                changes: watch::Sender::new(0),
                consumed: broadcast::Sender::new(CONSUMED_CAPACITY),
                candidates: Mutex::default(),
            }),
            sink: None,
        }
    }

    pub fn with_sink(mut self, sink: Arc<dyn NotificationSink>) -> NotificationService {
        self.sink = Some(sink);
        self
    }

    fn tell_sink(
        &self,
        row: Notification,
        app: Option<AppId>,
        failed: bool,
        background_running: bool,
        alert_text: Option<String>,
    ) {
        if let (Some(sink), Some(app)) = (&self.sink, app) {
            sink.inserted(InsertedNotification {
                row,
                app,
                failed,
                background_running,
                alert_text,
            });
        }
    }

    pub(crate) fn product(&self, id: HarnessId) -> String {
        self.inner.harnesses.get(id).map_or_else(
            || id.as_str().to_owned(),
            |harness| harness.display_name.clone(),
        )
    }

    pub async fn start(&self, ctx: &ModuleContext) -> Result<(), BackendError> {
        if self.inner.started.get().is_some() {
            return Ok(());
        }
        let (_, settings) = self.inner.settings.subscribe().await?;
        let _ = self.inner.started.set(Started {
            requests: ctx.requests.clone(),
            namespace: ctx.namespace,
            settings,
        });
        Ok(())
    }

    pub(crate) fn producing(&self) -> bool {
        let Some(started) = self.inner.started.get() else {
            return false;
        };
        started.namespace != Namespace::Dev
            || !started
                .requests
                .attached(None)
                .iter()
                .all(|client| !client.kind.is_interactive())
    }

    fn setting<T: serde::de::DeserializeOwned>(&self, key: &str) -> Option<T> {
        let started = self.inner.started.get()?;
        let item = started.settings.borrow();
        let value = item.data.to_value().get("settings")?.get(key)?.clone();
        serde_json::from_value(value).ok()
    }

    pub fn allows(
        &self,
        project: Option<&str>,
        category: NotificationCategory,
        occurred_at: Option<i64>,
    ) -> bool {
        let Some(project) = project else {
            return true;
        };
        let category = match category {
            NotificationCategory::AutomationFinished => NotificationCategory::AgentFinished,
            other => other,
        };
        let Some(preferences) = self.setting::<BTreeMap<String, NotificationPreference>>(
            SettingKey::NotificationsProjects.as_str(),
        ) else {
            return false;
        };
        let Some(preference) = preferences.get(project) else {
            return true;
        };
        let muted_until = match preference.muted {
            Some(Mute::Forever) => return false,
            Some(Mute::Until(until)) => to_ms(until),
            Some(Mute::Unknown) | None => 1,
        };
        let enabled_after = preference
            .enabled_after
            .get(&category)
            .map_or(0, |at| to_ms(*at));
        let after = preference
            .resumed_at
            .map_or(0, to_ms)
            .max(muted_until.saturating_sub(1))
            .max(enabled_after);
        !preference.disabled.contains(&category)
            && self.inner.clock.now_ms() > after
            && occurred_at.is_none_or(|at| at > after)
    }

    pub fn project_for(&self, cwd: &str) -> Option<String> {
        if !looks_like_project(cwd) {
            return None;
        }
        let key = path_key(cwd);
        let catalog = self
            .setting::<Vec<NotificationSource>>(SettingKey::NotificationsCatalog.as_str())
            .unwrap_or_default();
        let known = catalog
            .into_iter()
            .find(|source| source.paths.iter().any(|path| path_key(path) == key));
        Some(match known {
            Some(source) => source.id,
            None => format!("local:{key}"),
        })
    }

    pub fn insert_in(
        &self,
        tx: &Transaction<'_>,
        new: &NewNotification,
        now: i64,
    ) -> Result<Option<Inserted>, rusqlite::Error> {
        if !self.allows(new.project_id.as_deref(), new.category, new.occurred_at) {
            return Ok(None);
        }
        let id = new
            .id
            .clone()
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let inserted =
            tx.prepare_cached(
                "INSERT OR IGNORE INTO notifications \
                 (id, kind, session_id, project_id, category, title, body, created_at, app) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?
            .execute(params![
                id,
                new.kind.as_str(),
                new.session_id.as_ref().map(|session| session.0.as_str()),
                new.project_id,
                category_name(new.category),
                new.title,
                new.body,
                now,
                new.app.as_ref().map(AppId::as_str),
            ])? == 1;
        if inserted {
            tx.prepare_cached(
                "UPDATE notifications SET acknowledged_at = ?1 WHERE id IN \
                 (SELECT id FROM notifications WHERE kind = ?2 AND app IS ?4 \
                  AND acknowledged_at IS NULL ORDER BY created_at DESC, id DESC LIMIT -1 OFFSET ?3)",
            )?
            .execute(params![
                now,
                new.kind.as_str(),
                MAX_PENDING_PER_KIND,
                new.app.as_ref().map(AppId::as_str)
            ])?;
        }
        Ok(row(tx, &id)?.map(|notification| Inserted {
            notification,
            inserted,
        }))
    }

    pub fn committed(&self) {
        self.inner.changes.send_modify(|revision| *revision += 1);
    }

    pub async fn notify(&self, new: NewNotification) -> Result<Option<Notification>, BackendError> {
        self.notify_as(new, false, None).await
    }

    pub async fn notify_automation_alert(
        &self,
        new: NewNotification,
    ) -> Result<Option<Notification>, BackendError> {
        let alert_text = new.body.clone();
        self.notify_as(new, true, alert_text).await
    }

    async fn notify_as(
        &self,
        new: NewNotification,
        failed: bool,
        alert_text: Option<String>,
    ) -> Result<Option<Notification>, BackendError> {
        let service = self.clone();
        let now = self.inner.clock.now_ms();
        let app = new.app;
        let inserted = self
            .inner
            .store
            .write(move |tx| Ok(service.insert_in(tx, &new, now)?))
            .await
            .map_err(store_failed)?;
        if let Some(row) = inserted.as_ref().filter(|row| row.inserted) {
            self.tell_sink(row.notification.clone(), app, failed, false, alert_text);
            self.committed();
        }
        Ok(inserted.map(|row| row.notification))
    }

    pub(crate) async fn exists(&self, id: &str) -> Result<bool, BackendError> {
        let id = id.to_owned();
        self.inner
            .store
            .read(move |conn| Ok(row(conn, &id)?.is_some()))
            .await
            .map_err(store_failed)
    }

    pub(crate) async fn pending(&self, app: AppId) -> Result<Vec<Notification>, BackendError> {
        self.inner
            .store
            .read(move |conn| {
                let mut statement = conn.prepare_cached(&format!(
                    "SELECT * FROM ({SEEN_BY_APP}) WHERE acknowledged_at IS NULL \
                     OR (opened_at IS NOT NULL AND open_consumed_at IS NULL) \
                     ORDER BY created_at, id"
                ))?;
                let rows = statement.query_map([app.as_str()], decode)?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            })
            .await
            .map_err(store_failed)
    }

    pub(crate) fn display_owner(&self, app: AppId) -> Option<ClientId> {
        let started = self.inner.started.get()?;
        let candidates = self.candidates();
        let mut owner: Option<(i64, ClientId)> = None;
        for client in started
            .requests
            .attached(None)
            .into_iter()
            .filter(|client| client.kind.is_interactive() && client.app == Some(app))
        {
            if !candidates.get(&client.id).is_some_and(|count| *count > 0) {
                continue;
            }
            let Some(focused_at) = client.focused_at else {
                continue;
            };
            if owner.as_ref().is_none_or(|(best, _)| focused_at > *best) {
                owner = Some((focused_at, client.id));
            }
        }
        owner.map(|(_, id)| id)
    }

    pub(crate) async fn claim(
        &self,
        ids: Vec<String>,
        client: &ClientInfo,
        app: AppId,
    ) -> Result<Vec<Notification>, BackendError> {
        if client.kind.is_interactive()
            && let Some(owner) = self.display_owner(app)
            && owner != client.id
        {
            return Ok(Vec::new());
        }
        let now = self.inner.clock.now_ms();
        let claimed = self
            .inner
            .store
            .write(move |tx| {
                let mut claimed = Vec::new();
                for id in &ids {
                    let changed = for_app(
                        tx,
                        id,
                        app,
                        "SET acknowledged_at = ?1 WHERE id = ?2 AND app = ?3 \
                         AND acknowledged_at IS NULL AND opened_at IS NULL \
                         AND id IN (SELECT id FROM notifications WHERE acknowledged_at IS NULL)",
                        now,
                    )?;
                    if changed {
                        claimed.extend(seen_by(tx, id, app)?);
                    }
                }
                Ok(claimed)
            })
            .await
            .map_err(store_failed)?;
        if !claimed.is_empty() {
            self.committed();
        }
        Ok(claimed)
    }

    pub(crate) async fn open(&self, id: String, app: AppId) -> Result<(), BackendError> {
        let now = self.inner.clock.now_ms();
        let key = id.clone();
        let known = self
            .inner
            .store
            .write(move |tx| {
                Ok(for_app(
                    tx,
                    &key,
                    app,
                    "SET opened_at = COALESCE(opened_at, ?1), \
                     acknowledged_at = COALESCE(acknowledged_at, ?1) WHERE id = ?2 AND app = ?3",
                    now,
                )?)
            })
            .await
            .map_err(store_failed)?;
        if !known {
            return Err(BackendError::new(
                ErrorCode::NotFound,
                format!("Notification {id} not found"),
            ));
        }
        self.committed();
        Ok(())
    }

    pub(crate) async fn consume_open(
        &self,
        ids: Vec<String>,
        app: AppId,
    ) -> Result<Vec<Notification>, BackendError> {
        let now = self.inner.clock.now_ms();
        let consumed = self
            .inner
            .store
            .write(move |tx| {
                let mut consumed = Vec::new();
                for id in &ids {
                    let changed = for_app(
                        tx,
                        id,
                        app,
                        "SET open_consumed_at = ?1 WHERE id = ?2 AND app = ?3 \
                         AND opened_at IS NOT NULL AND open_consumed_at IS NULL",
                        now,
                    )?;
                    if changed {
                        consumed.extend(seen_by(tx, id, app)?);
                    }
                }
                Ok(consumed)
            })
            .await
            .map_err(store_failed)?;
        if !consumed.is_empty() {
            self.committed();
            let _ = self.inner.consumed.send(consumed.clone());
        }
        Ok(consumed)
    }

    pub fn on_consumed(&self) -> broadcast::Receiver<Vec<Notification>> {
        self.inner.consumed.subscribe()
    }

    pub(crate) fn changes(&self) -> watch::Receiver<u64> {
        self.inner.changes.subscribe()
    }

    pub(crate) async fn prune(&self) -> Result<(), BackendError> {
        let now = self.inner.clock.now_ms();
        let stale = self
            .inner
            .store
            .write(move |tx| {
                let stale = tx
                    .prepare_cached(
                        "UPDATE notifications SET acknowledged_at = ?1 \
                         WHERE kind = 'inbox' AND acknowledged_at IS NULL",
                    )?
                    .execute([now])?;
                tx.prepare_cached(
                    "DELETE FROM notifications WHERE created_at < ?1 \
                     AND (acknowledged_at IS NOT NULL OR id IN \
                     (SELECT id FROM account_notice_states WHERE acknowledged_at IS NOT NULL))",
                )?
                .execute([now.saturating_sub(RETENTION_MS)])?;
                Ok(stale)
            })
            .await
            .map_err(store_failed)?;
        if stale > 0 {
            self.committed();
        }
        Ok(())
    }

    pub(crate) fn candidate(&self, client: ClientId) -> CandidateGuard {
        *self.candidates().entry(client.clone()).or_insert(0) += 1;
        CandidateGuard {
            service: self.clone(),
            client,
        }
    }

    fn candidates(&self) -> MutexGuard<'_, HashMap<ClientId, usize>> {
        self.inner
            .candidates
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn finished(&self, settled: &SettledTurn<'_>, now: i64) -> Option<NewNotification> {
        if !self.producing() {
            return None;
        }
        let saved = settled.saved;
        let session_id = &saved.session.id;
        let turn = settled.summary.latest_turn.as_ref()?;
        if !matches!(turn.state, TurnState::Settled | TurnState::Failed) {
            return None;
        }
        if saved.session.inbox_ask.is_some() {
            return None;
        }
        if saved.session.parent_session_id.is_some()
            || !settled.subtree_settled
            || settled.wakes_again
            || settled.banner_held
        {
            return None;
        }
        let project_id = self.project_for(&saved.session.cwd)?;
        let product = self.product(saved.session.harness);
        let text = session_text(&saved.session, &product, SessionEvent::Finished);
        Some(NewNotification {
            id: Some(format!("finished:{session_id}:{}", turn.run_id)),
            kind: NotificationKind::Finished,
            session_id: Some(SessionId(session_id.clone())),
            project_id: Some(project_id),
            category: if saved.session.automation_id.is_some() || automation_turn(settled) {
                NotificationCategory::AutomationFinished
            } else {
                NotificationCategory::AgentFinished
            },
            title: text.title,
            body: Some(text.body),
            occurred_at: Some(now),
            app: Some(saved.app),
        })
    }
}

fn automation_turn(settled: &SettledTurn<'_>) -> bool {
    let Some(turn) = &settled.turn else {
        return false;
    };
    settled.saved.session.blocks.iter().any(|block| {
        matches!(&**block, Block::User(user) if user.id == turn.anchor
        && user.turn.as_ref().is_some_and(|turn| turn.provenance.as_ref().is_some_and(
            |provenance| provenance.initiated_by.kind == ActorKind::Automation
        )))
    })
}

impl SettledTurns for NotificationService {
    fn settled(
        &self,
        tx: &Transaction<'_>,
        turn: &SettledTurn<'_>,
        now: i64,
    ) -> Result<Option<AfterCommit>, rusqlite::Error> {
        let saved = turn.saved;
        let Some(new) = self.finished(turn, now) else {
            return Ok(None);
        };
        let failed = turn
            .summary
            .latest_turn
            .as_ref()
            .is_some_and(|turn| turn.state == TurnState::Failed);
        tx.execute_batch("SAVEPOINT notification")?;
        let inserted = match self.insert_in(tx, &new, now) {
            Ok(inserted) => {
                tx.execute_batch("RELEASE notification")?;
                inserted.filter(|row| row.inserted)
            }
            Err(error) => {
                tracing::warn!(
                    error_kind = %minicode_platform::store::StoreError::from(error).cause(),
                    event = "notifications.finished",
                    subsystem = "notifications",
                    outcome = "error",
                    session = %saved.session.id,
                    "the turn settles without its banner"
                );
                tx.execute_batch("ROLLBACK TO notification; RELEASE notification")?;
                None
            }
        };
        let Some(inserted) = inserted else {
            return Ok(None);
        };
        let service = self.clone();
        let app = new.app;
        let background_running = turn.background_running;
        Ok(Some(Box::new(move || {
            service.tell_sink(inserted.notification, app, failed, background_running, None);
            service.committed();
        })))
    }
}

pub(crate) struct CandidateGuard {
    service: NotificationService,
    client: ClientId,
}

impl Drop for CandidateGuard {
    fn drop(&mut self) {
        let mut candidates = self.service.candidates();
        if let Some(count) = candidates.get_mut(&self.client) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                candidates.remove(&self.client);
            }
        }
    }
}

fn for_app(
    tx: &Transaction<'_>,
    id: &str,
    app: AppId,
    change: &str,
    now: i64,
) -> Result<bool, rusqlite::Error> {
    tx.prepare_cached(ACCOUNT_NOTICE_STATE)?
        .execute(params![id, app.as_str()])?;
    let mut changed = 0;
    for table in ["notifications", "account_notice_states"] {
        changed += tx
            .prepare_cached(&format!("UPDATE {table} {change}"))?
            .execute(params![now, id, app.as_str()])?;
    }
    Ok(changed == 1)
}

fn seen_by(
    conn: &Connection,
    id: &str,
    app: AppId,
) -> Result<Option<Notification>, rusqlite::Error> {
    conn.prepare_cached(&format!("SELECT * FROM ({SEEN_BY_APP}) WHERE id = ?2"))?
        .query_row(params![app.as_str(), id], decode)
        .optional()
}

fn row(conn: &Connection, id: &str) -> Result<Option<Notification>, rusqlite::Error> {
    conn.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM notifications WHERE id = ?1"
    ))?
    .query_row([id], decode)
    .optional()
}

fn decode(row: &Row<'_>) -> Result<Notification, rusqlite::Error> {
    let kind: String = row.get(1)?;
    let category: Option<String> = row.get(4)?;
    Ok(Notification {
        id: row.get(0)?,
        kind: NotificationKind::parse(&kind),
        session_id: row.get(2)?,
        project_id: row.get(3)?,
        category: category.map(|category| {
            serde_json::from_value(Value::String(category)).unwrap_or(NotificationCategory::Unknown)
        }),
        title: row.get(5)?,
        body: row.get(6)?,
        created_at: row.get(7)?,
        acknowledged_at: row.get(8)?,
        opened_at: row.get(9)?,
        open_consumed_at: row.get(10)?,
    })
}

fn category_name(category: NotificationCategory) -> &'static str {
    match category {
        NotificationCategory::PullRequests => "pullRequests",
        NotificationCategory::Issues => "issues",
        NotificationCategory::AgentFinished => "agentFinished",
        NotificationCategory::AgentInput => "agentInput",
        NotificationCategory::AutomationFinished => "automationFinished",
        NotificationCategory::Reminders => "reminders",
        NotificationCategory::Unknown => "unknown",
    }
}

fn to_ms(at: u64) -> i64 {
    i64::try_from(at).unwrap_or(i64::MAX)
}

fn store_failed(error: StoreError) -> BackendError {
    error.internal("the notifications cannot use the store")
}
