use minicode_kernel::LogCause;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{Clock, LimitExceeded};
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::AppId;
use minicode_protocol::auth::{
    DeviceActor, DeviceEvent, DeviceEventKind, DeviceIdentity, DeviceInfo, DeviceKind,
    DeviceUpdateParams, DeviceView, DevicesListed,
};
use minicode_protocol::frames::BuildStamp;
use minicode_runtime::TopicItem;
use rusqlite::{Connection, OptionalExtension, Transaction};
use sha2::{Digest, Sha256};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

pub type DeviceId = String;

pub(crate) const DEVICE_IDLE_MS: i64 = 90 * 24 * 60 * 60 * 1000;
const REFRESH_MS: i64 = 60_000;
const EVENTS_PER_DEVICE: i64 = 50;
const DEVICE_KEY_CHARS: std::ops::RangeInclusive<usize> = 22..=64;
pub(crate) const DEVICE_NAME_CHARS: u64 = 64;

#[derive(Clone)]
pub struct DeviceStore {
    store: Store,
    clock: Clock,
    refreshed: Arc<Mutex<HashMap<DeviceId, i64>>>,
    connections: Arc<Mutex<HashMap<DeviceId, usize>>>,
    published: Arc<watch::Sender<TopicItem>>,
    publishing: Arc<tokio::sync::Mutex<u64>>,
}

pub(crate) struct Paired {
    pub device_id: DeviceId,
    pub device_token: String,
    pub displaced: Option<DeviceId>,
}

struct Row {
    id: DeviceId,
    key: Option<String>,
    name: String,
    kind: String,
}

impl DeviceStore {
    pub fn new(store: Store, clock: Clock) -> Self {
        Self {
            store,
            clock,
            refreshed: Arc::new(Mutex::new(HashMap::new())),
            connections: Arc::new(Mutex::new(HashMap::new())),
            published: Arc::new(watch::Sender::new(TopicItem {
                data: serde_json::json!({ "devices": [] }).into(),
                cursor: "0".to_owned(),
            })),
            publishing: Arc::new(tokio::sync::Mutex::new(0)),
        }
    }

    pub(crate) async fn pair(
        &self,
        code_hash_ok: bool,
        device: DeviceInfo,
    ) -> Result<Paired, BackendError> {
        if let Some(key) = &device.key {
            check_key(key)?;
        }
        if !code_hash_ok {
            return Err(
                BackendError::new(ErrorCode::Forbidden, "invalid pairing code")
                    .with_reason("invalid_pairing_code"),
            );
        }
        let device_id = uuid::Uuid::new_v4().to_string();
        let device_token = URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>());
        let hash = Sha256::digest(device_token.as_bytes()).to_vec();
        let id = device_id.clone();
        let now = self.clock.now_ms();
        let kind = device.kind.as_str();
        let app = device.app;
        let offered = DeviceIdentity {
            name: device.name,
            icon: device.icon,
            updated_at: device.updated_at.unwrap_or(now),
        };
        let displaced = self
            .store
            .write(move |tx| {
                let replaced: Option<(DeviceId, DeviceIdentity)> = match &device.key {
                    Some(key) => tx
                        .query_row(
                            "SELECT id, name, icon, identity_at FROM devices WHERE device_key = ?1",
                            [key],
                            |row| {
                                Ok((
                                    row.get(0)?,
                                    DeviceIdentity {
                                        name: row.get(1)?,
                                        icon: row.get(2)?,
                                        updated_at: row.get(3)?,
                                    },
                                ))
                            },
                        )
                        .optional()?,
                    None => None,
                };
                let (displaced, kept) = replaced.unzip();
                if let Some(old) = &displaced {
                    tx.execute("DELETE FROM devices WHERE id = ?1", [old])?;
                }
                let identity = match kept {
                    Some(kept) if kept.updated_at > offered.updated_at => kept,
                    _ => offered,
                };
                tx.execute(
                    "INSERT INTO devices (id, name, kind, token_hash, created_at, last_seen_at, \
                     device_key, icon, identity_at, app) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7, ?8, ?9)",
                    rusqlite::params![
                        id,
                        identity.name,
                        kind,
                        hash,
                        now,
                        device.key,
                        identity.icon,
                        identity.updated_at,
                        app.as_str()
                    ],
                )?;
                let row = Row {
                    id,
                    key: device.key,
                    name: identity.name,
                    kind: kind.to_owned(),
                };
                record(tx, &row, DeviceEventKind::Paired, None, now)?;
                Ok(displaced)
            })
            .await
            .map_err(failed)?;
        if let Some(old) = &displaced {
            self.forget_refresh(old);
            tracing::info!(
                event = "auth.device.replaced",
                outcome = "ok",
                device_id = old.as_str(),
                replaced_by = device_id.as_str()
            );
        }
        tracing::info!(
            event = "auth.device.paired",
            outcome = "ok",
            device_id = device_id.as_str(),
            kind
        );
        self.publish().await;
        Ok(Paired {
            device_id,
            device_token,
            displaced,
        })
    }

    pub(crate) async fn authenticate(&self, token: &str) -> Result<Option<DeviceId>, BackendError> {
        let hash = Sha256::digest(token.as_bytes()).to_vec();
        let row = self
            .store
            .read(move |conn| {
                Ok(conn
                    .query_row(
                        "SELECT id, last_seen_at FROM devices WHERE token_hash = ?1",
                        [&hash],
                        |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
                    )
                    .optional()?)
            })
            .await
            .map_err(failed)?;
        let Some((id, last_seen)) = row else {
            return Ok(None);
        };
        let cutoff = self.clock.now_ms().saturating_sub(DEVICE_IDLE_MS);
        if last_seen <= cutoff && self.expire(Some(id.clone()), cutoff).await? != 0 {
            self.publish().await;
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "device expired after 90 days without activity",
            )
            .with_reason("device_expired"));
        }
        self.touch(&id).await?;
        Ok(Some(id))
    }

    pub(crate) async fn touch(&self, id: &DeviceId) -> Result<(), BackendError> {
        match self.claim_refresh(id) {
            Some(now) => self.refresh(id.clone(), now).await,
            None => Ok(()),
        }
    }

    pub(crate) fn touch_in_background(&self, id: &DeviceId) {
        if let Some(now) = self.claim_refresh(id) {
            let (devices, id) = (self.clone(), id.clone());
            tokio::spawn(async move {
                let _ = devices.refresh(id, now).await;
            });
        }
    }

    fn claim_refresh(&self, id: &DeviceId) -> Option<i64> {
        let now = self.clock.now_ms();
        let mut refreshed = self
            .refreshed
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if refreshed
            .get(id)
            .is_some_and(|last| now.saturating_sub(*last) < REFRESH_MS)
        {
            return None;
        }
        refreshed.insert(id.clone(), now);
        Some(now)
    }

    async fn refresh(&self, id: DeviceId, now: i64) -> Result<(), BackendError> {
        let writing = id.clone();
        let result = self
            .store
            .write(move |tx| {
                Ok(tx.execute(
                    "UPDATE devices SET last_seen_at = ?1 WHERE id = ?2 AND last_seen_at < ?1",
                    rusqlite::params![now, writing],
                )?)
            })
            .await
            .map_err(failed);
        match result {
            Ok(updated) if updated > 0 => self.publish().await,
            Ok(_) => {}
            Err(error) => {
                let mut refreshed = self
                    .refreshed
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if refreshed.get(&id) == Some(&now) {
                    refreshed.remove(&id);
                }
                return Err(error);
            }
        }
        Ok(())
    }

    pub(crate) async fn sweep_expired(&self) -> Result<(), BackendError> {
        self.publish_checked().await
    }

    async fn expire(&self, id: Option<DeviceId>, cutoff: i64) -> Result<usize, BackendError> {
        let now = self.clock.now_ms();
        let expired = self
            .store
            .write(move |tx| {
                let rows = {
                    let mut stmt = tx.prepare(
                        "SELECT id, device_key, name, kind FROM devices \
                         WHERE last_seen_at <= ?1 AND (?2 IS NULL OR id = ?2)",
                    )?;
                    stmt.query_map(rusqlite::params![cutoff, id], |row| {
                        Ok(Row {
                            id: row.get(0)?,
                            key: row.get(1)?,
                            name: row.get(2)?,
                            kind: row.get(3)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?
                };
                let mut expired = Vec::new();
                for row in rows {
                    let deleted = tx.execute(
                        "DELETE FROM devices WHERE id = ?1 AND last_seen_at <= ?2",
                        rusqlite::params![row.id, cutoff],
                    )?;
                    if deleted > 0 {
                        record(tx, &row, DeviceEventKind::Expired, None, now)?;
                        expired.push(row);
                    }
                }
                Ok(expired)
            })
            .await
            .map_err(failed)?;
        for row in &expired {
            self.forget_refresh(&row.id);
            tracing::info!(
                event = "auth.device.expired",
                outcome = "ok",
                device_id = row.id.as_str(),
                kind = row.kind.as_str()
            );
        }
        Ok(expired.len())
    }

    pub(crate) async fn connected(&self, id: &DeviceId) {
        let first = {
            let mut connections = self
                .connections
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let open = connections.entry(id.clone()).or_insert(0);
            *open += 1;
            *open == 1
        };
        if first {
            self.publish().await;
        }
    }

    pub(crate) async fn disconnected(&self, id: &DeviceId) {
        let last = {
            let mut connections = self
                .connections
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            match connections.get_mut(id) {
                Some(open) if *open > 1 => {
                    *open -= 1;
                    false
                }
                Some(_) => connections.remove(id).is_some(),
                None => false,
            }
        };
        if last {
            self.publish().await;
        }
    }

    pub(crate) async fn exists(&self, id: &DeviceId) -> Result<bool, BackendError> {
        self.binding(id).await.map(|binding| binding.is_some())
    }

    pub(crate) async fn binding(
        &self,
        id: &DeviceId,
    ) -> Result<Option<(minicode_protocol::ClientKind, AppId)>, BackendError> {
        let id = id.clone();
        self.store
            .read(move |conn| {
                let binding = conn
                    .query_row("SELECT kind, app FROM devices WHERE id = ?1", [id], |row| {
                        Ok((row.get::<_, String>(0)?, app_column(row, 1)?))
                    })
                    .optional()?;
                Ok(binding.map(|(kind, app)| {
                    let kind = match kind.as_str() {
                        "desktop" => minicode_protocol::ClientKind::Desktop,
                        "mobile" => minicode_protocol::ClientKind::Mobile,
                        "web" => minicode_protocol::ClientKind::Web,
                        _ => minicode_protocol::ClientKind::Unknown,
                    };
                    (kind, app)
                }))
            })
            .await
            .map_err(failed)
    }

    pub(crate) async fn list(&self) -> Result<Vec<DeviceView>, BackendError> {
        self.publish_checked().await?;
        self.read_list().await
    }

    async fn read_list(&self) -> Result<Vec<DeviceView>, BackendError> {
        let online: HashSet<DeviceId> = self
            .connections
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .cloned()
            .collect();
        self.store
            .read(move |conn| Ok(views(conn, &online)?))
            .await
            .map_err(failed)
    }

    pub(crate) async fn revoke(
        &self,
        id: &DeviceId,
        client: &str,
        actor: DeviceActor,
    ) -> Result<bool, BackendError> {
        let id = id.clone();
        let deleting = id.clone();
        let now = self.clock.now_ms();
        let row = self
            .store
            .write(move |tx| {
                let row = tx
                    .query_row(
                        "SELECT device_key, name, kind FROM devices WHERE id = ?1",
                        [&deleting],
                        |row| {
                            Ok(Row {
                                id: deleting.clone(),
                                key: row.get(0)?,
                                name: row.get(1)?,
                                kind: row.get(2)?,
                            })
                        },
                    )
                    .optional()?;
                if let Some(row) = &row {
                    tx.execute("DELETE FROM devices WHERE id = ?1", [&deleting])?;
                    record(tx, row, DeviceEventKind::Disconnected, Some(actor), now)?;
                }
                Ok(row)
            })
            .await
            .map_err(failed)?;
        self.forget_refresh(&id);
        let Some(row) = row else {
            return Ok(false);
        };
        tracing::info!(
            event = "auth.device.revoked",
            outcome = "ok",
            device_id = id.as_str(),
            kind = row.kind.as_str(),
            client_id = client,
            actor = actor.as_str()
        );
        self.publish().await;
        Ok(true)
    }

    pub(crate) async fn update(
        &self,
        params: DeviceUpdateParams,
        client: &str,
    ) -> Result<Option<DeviceIdentity>, BackendError> {
        let name = params.name.as_deref().map(check_name).transpose()?;
        if let Some(icon) = &params.icon {
            minicode_runtime::backend::meta::check_icon(icon)?;
        }
        if name.is_none() && params.icon.is_none() {
            return Err(BackendError::new(
                ErrorCode::BadRequest,
                "Give the device a name, an icon or both.",
            )
            .with_reason("nothing_to_update"));
        }
        let id = params.device_id;
        let writing = id.clone();
        let icon = params.icon;
        let now = self.clock.now_ms();
        let saved = self
            .store
            .write(move |tx| {
                let updated = tx.execute(
                    "UPDATE devices SET name = COALESCE(?2, name), icon = COALESCE(?3, icon), \
                     identity_at = MAX(?4, identity_at) WHERE id = ?1",
                    rusqlite::params![writing, name, icon, now],
                )?;
                if updated == 0 {
                    return Ok(None);
                }
                Ok(Some(identity(tx, &writing)?))
            })
            .await
            .map_err(failed)?;
        if saved.is_some() {
            tracing::info!(
                event = "auth.device.updated",
                outcome = "ok",
                device_id = id.as_str(),
                client_id = client,
                source = "call"
            );
            self.publish().await;
        }
        Ok(saved)
    }

    pub(crate) async fn report_client(
        &self,
        id: &DeviceId,
        protocol: u32,
        version: Option<String>,
        stamp: Option<BuildStamp>,
    ) {
        let writing = id.clone();
        let changed = self
            .store
            .write(move |tx| {
                let (commit, committed_at, dirty) = match stamp {
                    Some(stamp) => (
                        Some(stamp.commit),
                        Some(stamp.committed_at),
                        Some(stamp.dirty),
                    ),
                    None => (None, None, None),
                };
                Ok(tx.execute(
                    "UPDATE devices SET app_protocol = ?2, app_version = ?3, app_commit = ?4, \
                     app_committed_at = ?5, app_dirty = ?6 WHERE id = ?1 AND ( \
                     app_protocol IS NOT ?2 OR app_version IS NOT ?3 OR app_commit IS NOT ?4 \
                     OR app_committed_at IS NOT ?5 OR app_dirty IS NOT ?6)",
                    rusqlite::params![writing, protocol, version, commit, committed_at, dirty],
                )? > 0)
            })
            .await
            .map_err(failed);
        if matches!(changed, Ok(true)) {
            self.publish().await;
        }
    }

    pub(crate) async fn reconcile(
        &self,
        id: &DeviceId,
        offered: Option<DeviceIdentity>,
    ) -> Result<Option<DeviceIdentity>, BackendError> {
        let reading = id.clone();
        let (kept, adopted) = self
            .store
            .write(move |tx| {
                let adopted = match offered {
                    Some(offered) => {
                        tx.execute(
                            "UPDATE devices SET name = ?2, icon = ?3, identity_at = ?4 \
                         WHERE id = ?1 AND identity_at < ?4",
                            rusqlite::params![
                                reading,
                                offered.name.trim(),
                                offered.icon,
                                offered.updated_at
                            ],
                        )? > 0
                    }
                    None => false,
                };
                let kept = identity(tx, &reading).optional()?;
                Ok((kept, adopted))
            })
            .await
            .map_err(failed)?;
        if adopted && kept.is_some() {
            tracing::info!(
                event = "auth.device.updated",
                outcome = "ok",
                device_id = id.as_str(),
                source = "hello"
            );
            self.publish().await;
        }
        Ok(kept)
    }

    pub(crate) async fn machine(
        &self,
    ) -> Result<(String, minicode_protocol::backend::BackendIdentity), BackendError> {
        let identity = minicode_runtime::backend::meta::read_machine_identity(&self.store).await?;
        Ok((minicode_platform::host_name(), identity))
    }

    pub async fn subscribe(&self) -> Result<watch::Receiver<TopicItem>, BackendError> {
        self.publish_checked().await?;
        Ok(self.published.subscribe())
    }

    pub async fn expire_on_time(&self, stop: CancellationToken) {
        let mut published = self.published.subscribe();
        let mut swept = None;
        loop {
            published.borrow_and_update();
            let due = match self.next_expiry().await {
                Ok(due) => due.filter(|due| swept != Some(*due)),
                Err(error) => {
                    tracing::warn!(event = "devices.expiry_read_failed", error_kind = %error.cause(), "cannot read when the next device expires: {}", error.message);
                    None
                }
            };
            let wait = due.map(|due| {
                Duration::from_millis(
                    u64::try_from(due.saturating_sub(self.clock.now_ms())).unwrap_or(0),
                )
            });
            let timer = async {
                match wait {
                    Some(wait) => tokio::time::sleep(wait).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                biased;
                () = stop.cancelled() => return,
                changed = published.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
                () = timer => {
                    self.publish().await;
                    swept = due;
                }
            }
        }
    }

    async fn next_expiry(&self) -> Result<Option<i64>, BackendError> {
        let oldest: Option<i64> = self
            .store
            .read(|conn| {
                Ok(
                    conn.query_row("SELECT MIN(last_seen_at) FROM devices", [], |row| {
                        row.get(0)
                    })?,
                )
            })
            .await
            .map_err(failed)?;
        Ok(oldest.map(|seen| seen.saturating_add(DEVICE_IDLE_MS)))
    }

    async fn publish(&self) {
        if let Err(error) = self.publish_checked().await {
            tracing::warn!(event = "devices.publish_failed", error_kind = %error.cause(), "cannot publish the devices: {}", error.message);
        }
    }

    async fn publish_checked(&self) -> Result<(), BackendError> {
        let mut version = self.publishing.lock().await;
        self.expire(None, self.clock.now_ms().saturating_sub(DEVICE_IDLE_MS))
            .await?;
        let devices = self.read_list().await?;
        let data = serde_json::to_value(DevicesListed { devices }).map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot encode the devices: {error}"),
            )
        })?;
        let next = *version + 1;
        if self.published.send_if_modified(|current| {
            let changed = current.data != data;
            if changed {
                *current = TopicItem {
                    data: data.into(),
                    cursor: next.to_string(),
                };
            }
            changed
        }) {
            *version = next;
        }
        Ok(())
    }

    fn forget_refresh(&self, id: &DeviceId) {
        self.refreshed
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(id);
    }
}

pub(crate) fn check_key(key: &str) -> Result<(), BackendError> {
    let valid = DEVICE_KEY_CHARS.contains(&key.len())
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
    if valid {
        return Ok(());
    }
    Err(BackendError::new(
        ErrorCode::BadRequest,
        "device.key must be 22 to 64 of A-Z, a-z, 0-9, _ and -",
    )
    .with_reason("invalid_device_key"))
}

pub(crate) fn check_name(name: &str) -> Result<String, BackendError> {
    let invalid = |message: &str| {
        BackendError::new(ErrorCode::BadRequest, message).with_reason("invalid_device_name")
    };
    let name = name.trim();
    if name.is_empty() {
        return Err(invalid("A device name can't be blank."));
    }
    if name.chars().any(char::is_control) {
        return Err(invalid("A device name can't hold a control character."));
    }
    let chars = name.chars().count() as u64;
    if chars > DEVICE_NAME_CHARS {
        return Err(BackendError::limit(
            LimitExceeded {
                name: "device_name_chars",
                limit: DEVICE_NAME_CHARS,
                actual: chars,
            },
            "A device name is too long:",
        )
        .with_reason("invalid_device_name"));
    }
    Ok(name.to_owned())
}

fn identity(conn: &Connection, id: &str) -> rusqlite::Result<DeviceIdentity> {
    conn.query_row(
        "SELECT name, icon, identity_at FROM devices WHERE id = ?1",
        [id],
        |row| {
            Ok(DeviceIdentity {
                name: row.get(0)?,
                icon: row.get(1)?,
                updated_at: row.get(2)?,
            })
        },
    )
}

fn record(
    tx: &Transaction<'_>,
    row: &Row,
    event: DeviceEventKind,
    actor: Option<DeviceActor>,
    at: i64,
) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO device_events (device_key, device_id, name, kind, event, actor, at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        rusqlite::params![
            row.key,
            row.id,
            row.name,
            row.kind,
            event.as_str(),
            actor.map(DeviceActor::as_str),
            at
        ],
    )?;
    let history = row.key.as_deref().unwrap_or(&row.id);
    tx.execute(
        "DELETE FROM device_events WHERE COALESCE(device_key, device_id) = ?1 AND rowid NOT IN \
         (SELECT rowid FROM device_events WHERE COALESCE(device_key, device_id) = ?1 \
          ORDER BY at DESC, rowid DESC LIMIT ?2)",
        rusqlite::params![history, EVENTS_PER_DEVICE],
    )?;
    Ok(())
}

fn app_column(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<AppId> {
    let text: String = row.get(index)?;
    text.parse().map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}

fn views(conn: &Connection, online: &HashSet<DeviceId>) -> rusqlite::Result<Vec<DeviceView>> {
    let mut devices = conn.prepare(
        "SELECT id, name, kind, created_at, last_seen_at, COALESCE(device_key, id), icon, app, \
         app_version, app_commit, app_committed_at, app_dirty, app_protocol \
         FROM devices ORDER BY created_at, id",
    )?;
    let mut events = conn.prepare(
        "SELECT event, actor, at FROM device_events WHERE COALESCE(device_key, device_id) = ?1 \
         ORDER BY at DESC, rowid DESC",
    )?;
    let rows = devices
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, Option<String>>(6)?,
                app_column(row, 7)?,
                row.get::<_, Option<String>>(8)?,
                match (
                    row.get::<_, Option<String>>(9)?,
                    row.get::<_, Option<i64>>(10)?,
                    row.get::<_, Option<bool>>(11)?,
                ) {
                    (Some(commit), Some(committed_at), Some(dirty)) => Some(BuildStamp {
                        committed_at,
                        commit,
                        dirty,
                    }),
                    _ => None,
                },
                row.get::<_, Option<u32>>(12)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter()
        .map(
            |(
                device_id,
                name,
                kind,
                created_at,
                last_seen_at,
                history,
                icon,
                app,
                app_version,
                app_stamp,
                app_protocol,
            )| {
                let history = events
                    .query_map([history], |row| {
                        Ok(DeviceEvent {
                            event: DeviceEventKind::parse(&row.get::<_, String>(0)?),
                            actor: row
                                .get::<_, Option<String>>(1)?
                                .map(|actor| DeviceActor::parse(&actor)),
                            at: row.get(2)?,
                        })
                    })?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(DeviceView {
                    online: online.contains(&device_id),
                    device_id,
                    name,
                    kind: match kind.as_str() {
                        "desktop" => DeviceKind::Desktop,
                        "mobile" => DeviceKind::Mobile,
                        "web" => DeviceKind::Web,
                        _ => DeviceKind::Unknown,
                    },
                    app,
                    created_at,
                    last_seen_at,
                    icon,
                    expires_at: Some(last_seen_at.saturating_add(DEVICE_IDLE_MS)),
                    history,
                    app_version,
                    app_stamp,
                    app_protocol,
                })
            },
        )
        .collect()
}

const PRINCIPAL_LIVES: &str = "EXISTS (SELECT 1 FROM devices d WHERE \
    (device_events.device_key IS NOT NULL AND d.device_key = device_events.device_key) \
    OR d.id = device_events.device_id)";

impl DeviceStore {
    pub(crate) async fn expire_orphan_history(&self, before: i64) -> Result<u64, BackendError> {
        self.store
            .write(move |tx| {
                let removed = tx.execute(
                    &format!(
                        "DELETE FROM device_events WHERE NOT {PRINCIPAL_LIVES} \
                         AND COALESCE(device_key, device_id) IN (SELECT COALESCE(device_key, device_id) \
                         FROM device_events GROUP BY COALESCE(device_key, device_id) \
                         HAVING MAX(at) < ?1)"
                    ),
                    [before],
                )?;
                Ok(removed as u64)
            })
            .await
            .map_err(failed)
    }
}

fn failed(error: StoreError) -> BackendError {
    tracing::error!(
        event = "auth.device.failed",
        outcome = "error",
        op = "store",
        error_kind = error.kind()
    );
    BackendError::new(ErrorCode::Internal, "device storage failed")
}
