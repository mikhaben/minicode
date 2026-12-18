use minicode_kernel::LogCause;
use std::panic;
use std::sync::{Arc, Mutex, PoisonError};
use tracing::Instrument;

use rusqlite::{Connection, OptionalExtension, Transaction};
use serde_json::Value;
use tokio::sync::{broadcast, watch};

use super::validate::{
    BadModelSettings, KnownIds, first_bad_model_settings, first_unknown, limit_over,
};
use crate::{Events, TopicItem};
use minicode_kernel::Clock;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::plugins::PluginsSettingsSetParams;
use minicode_protocol::settings::{
    InvalidSetting, SettingChange, SettingKey, Settings, SettingsSetResult, SettingsState,
};

#[derive(Clone)]
pub struct SettingsService {
    store: Store,
    known: Arc<KnownIds>,
    changes: Events<SettingKey>,
    clock: Clock,
    topic: Arc<Latest>,
}

struct Latest {
    item: watch::Sender<TopicItem>,
    revision: Mutex<Option<u64>>,
}

impl SettingsService {
    pub fn new(store: Store, clock: Clock, known: KnownIds) -> SettingsService {
        let placeholder = TopicItem {
            data: Value::Null.into(),
            cursor: String::new(),
        };
        SettingsService {
            store,
            known: Arc::new(known),
            changes: Events::new(),
            clock,
            topic: Arc::new(Latest {
                item: watch::channel(placeholder).0,
                revision: Mutex::new(None),
            }),
        }
    }

    pub fn changes(&self) -> broadcast::Receiver<SettingKey> {
        self.changes.subscribe()
    }

    pub async fn snapshot(&self) -> Result<Settings, BackendError> {
        Ok(self.load().await?.settings)
    }

    pub async fn get(&self, key: SettingKey) -> Result<Value, BackendError> {
        let change = self
            .store
            .read(move |conn| read(conn, key))
            .await
            .map_err(store_failed)?;
        change.value().map_err(|error| encode_failed(key, &error))
    }

    pub async fn values(&self, keys: Vec<SettingKey>) -> Result<Vec<SettingChange>, BackendError> {
        self.store
            .read(move |conn| keys.iter().map(|key| read(conn, *key)).collect())
            .await
            .map_err(store_failed)
    }

    pub async fn set(&self, change: SettingChange) -> Result<SettingsSetResult, BackendError> {
        let key = change.key();
        if key == SettingKey::PluginsSettings
            && let Some(error) = super::validate::set_refusal(key)
        {
            return Err(error);
        }
        if let Some(unknown) = first_unknown(&change, &self.known) {
            return Err(refused(key, &unknown.path, &unknown.problem));
        }
        if let Some((limit, what)) = limit_over(&change) {
            let sentence = format!("setting {}: too many {what}.", key.as_str());
            return Err(BackendError::limit(limit, &sentence));
        }
        match first_bad_model_settings(&change) {
            None => {}
            Some(BadModelSettings::Invalid(invalid)) => {
                return Err(refused(key, &invalid.path, &invalid.problem));
            }
            Some(BadModelSettings::Limit { path, limit }) => {
                let sentence = format!(
                    "setting {} at {}: too many or too long model settings.",
                    key.as_str(),
                    value_path(&path)
                );
                return Err(BackendError::limit(limit, &sentence));
            }
        }
        self.commit(key, move |_| Ok(change)).await
    }

    pub async fn edit_plugin_setting(
        &self,
        edit: PluginsSettingsSetParams,
        validate: impl FnOnce(&PluginsSettingsSetParams) -> Result<(), BackendError> + Send + 'static,
    ) -> Result<(), BackendError> {
        let key = SettingKey::PluginsSettings;
        self.commit(key, move |tx| {
            validate(&edit)?;
            let mut stored = load(tx).map_err(store_failed)?.settings.plugins_settings;
            if let Some(value) = edit.value {
                stored
                    .entry(edit.plugin_id)
                    .or_default()
                    .insert(edit.setting_id, value);
            } else if let Some(entries) = stored.get_mut(&edit.plugin_id) {
                entries.remove(&edit.setting_id);
                if entries.is_empty() {
                    stored.remove(&edit.plugin_id);
                }
            }
            Ok(SettingChange::PluginsSettings(stored))
        })
        .await
        .map(drop)
    }

    async fn commit(
        &self,
        key: SettingKey,
        edit: impl FnOnce(&Transaction<'_>) -> Result<SettingChange, BackendError> + Send + 'static,
    ) -> Result<SettingsSetResult, BackendError> {
        let now = self.clock.now_ms();
        let service = self.clone();
        let task = tokio::spawn(
            async move {
            let state = service
                .store
                .write_job(move |tx| {
                    let json = edit(tx)?
                        .value()
                        .map_err(|error| encode_failed(key, &error))?
                        .to_string();
                    tx.execute(
                        "INSERT INTO settings (key, value_json, updated_at, revision) \
                         VALUES (?1, ?2, ?3, (SELECT COALESCE(MAX(revision), 0) + 1 FROM settings)) \
                         ON CONFLICT (key) DO UPDATE SET value_json = excluded.value_json, \
                         updated_at = excluded.updated_at, revision = excluded.revision",
                        rusqlite::params![key.as_str(), json, now],
                    ).map_err(StoreError::from).map_err(store_failed)?;
                    load(tx).map_err(store_failed)
                })
                .await
                .map_err(store_failed)??;
            tracing::info!(
                event = "settings.committed",
                outcome = "ok",
                key = key.as_str(),
                revision = state.revision,
            );
            service.publish(&state);
            service.changes.publish(key);
            Ok(SettingsSetResult {
                saved: state.settings.get(key),
                revision: state.revision,
            })
        }
            .in_current_span(),
        );
        match task.await {
            Ok(result) => result,
            Err(error) if error.is_panic() => panic::resume_unwind(error.into_panic()),
            Err(_) => Err(BackendError::new(
                ErrorCode::Unavailable,
                format!("the daemon stopped while saving setting {}", key.as_str()),
            )
            .uncertain()),
        }
    }

    pub async fn edit_rotation(
        &self,
        edit: minicode_protocol::accounts::AccountRotationSetParams,
    ) -> Result<(), BackendError> {
        use minicode_protocol::accounts::{AccountProvider, AccountRotationSetParams};
        let now = self.clock.now_ms();
        let state = self.store.write(move |tx| {
            let key = match &edit {
                AccountRotationSetParams::Provider { .. } => SettingKey::AccountsAutoRotate,
                AccountRotationSetParams::Account { .. } => SettingKey::AccountsRotationExcluded,
                AccountRotationSetParams::Unknown => return Err(StoreError::Decode { what: "unknown rotation edit".into() }),
            };
            let mut settings = load(tx)?.settings;
            match edit {
                AccountRotationSetParams::Provider { provider, enabled } => {
                    match provider {
                        AccountProvider::Claude => settings.accounts_auto_rotate.claude = enabled,
                        AccountProvider::Codex => settings.accounts_auto_rotate.codex = enabled,
                        AccountProvider::Opencode => settings.accounts_auto_rotate.opencode = enabled,
                        AccountProvider::Antigravity => settings.accounts_auto_rotate.antigravity = enabled,
                        AccountProvider::Unknown => return Err(StoreError::Decode { what: "unknown rotation provider".into() }),
                    }
                }
                AccountRotationSetParams::Account { account_id, included, .. } => {
                    settings.accounts_rotation_excluded.retain(|id| id != &account_id);
                    if !included { settings.accounts_rotation_excluded.push(account_id); }
                    settings.accounts_rotation_excluded.sort();
                }
                AccountRotationSetParams::Unknown => unreachable!(),
            }
            let json = settings.get(key).value().map_err(|error| StoreError::Decode { what: error.to_string() })?.to_string();
            tx.execute("INSERT INTO settings (key, value_json, updated_at, revision) VALUES (?1, ?2, ?3, (SELECT COALESCE(MAX(revision), 0) + 1 FROM settings)) ON CONFLICT (key) DO UPDATE SET value_json = excluded.value_json, updated_at = excluded.updated_at, revision = excluded.revision", rusqlite::params![key.as_str(), json, now])?;
            Ok((key, load(tx)?))
        }).await.map_err(store_failed)?;
        self.publish(&state.1);
        self.changes.publish(state.0);
        Ok(())
    }

    pub async fn subscribe(&self) -> Result<(TopicItem, watch::Receiver<TopicItem>), BackendError> {
        let state = self.load().await?;
        self.publish(&state);
        let mut latest = self.topic.item.subscribe();
        let first = latest.borrow_and_update().clone();
        Ok((first, latest))
    }

    async fn load(&self) -> Result<SettingsState, BackendError> {
        self.store.read(load).await.map_err(store_failed)
    }

    fn publish(&self, state: &SettingsState) {
        let mut published = self
            .topic
            .revision
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if published.is_some_and(|revision| revision >= state.revision) {
            return;
        }
        let data = match serde_json::to_value(state) {
            Ok(data) => data,
            Err(error) => {
                tracing::error!(
                    error_kind = %error.cause(),
                    event = "settings.publish_failed",
                    revision = state.revision,
                    "cannot encode the settings: {error}"
                );
                return;
            }
        };
        *published = Some(state.revision);
        self.topic.item.send_replace(TopicItem {
            data: data.into(),
            cursor: state.revision.to_string(),
        });
    }
}

fn load(conn: &Connection) -> Result<SettingsState, StoreError> {
    let revision: i64 = conn.query_row(
        "SELECT COALESCE(MAX(revision), 0) FROM settings",
        [],
        |row| row.get(0),
    )?;
    let revision = u64::try_from(revision).map_err(|_| StoreError::Decode {
        what: format!("the settings revision {revision}"),
    })?;
    let mut settings = Settings::default();
    let mut invalid = Vec::new();
    let mut rows = conn.prepare("SELECT key, value_json FROM settings")?;
    let mut rows = rows.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let Some(key) = SettingKey::from_name(&name) else {
            continue;
        };
        match decode(key, &row.get::<_, String>(1)?) {
            Ok(change) => settings.apply(change),
            Err(error) => {
                let cause = error.cause();
                let error = decode_message(error);
                tracing::warn!(
                    error_kind = %cause,
                    event = "settings.value_invalid",
                    key = key.as_str(),
                    "the stored value of setting {} doesn't decode, so it keeps its default: {error}",
                    key.as_str()
                );
                invalid.push(InvalidSetting { key, error });
            }
        }
    }
    Ok(SettingsState {
        revision,
        settings,
        invalid,
    })
}

fn read(conn: &Connection, key: SettingKey) -> Result<SettingChange, StoreError> {
    let stored = conn
        .query_row(
            "SELECT value_json FROM settings WHERE key = ?1",
            [key.as_str()],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    match stored {
        Some(json) => decode(key, &json),
        None => Ok(Settings::default().get(key)),
    }
}

fn decode(key: SettingKey, json: &str) -> Result<SettingChange, StoreError> {
    let undecodable = |error: &dyn std::fmt::Display| StoreError::Decode {
        what: format!("the stored value of setting {}: {error}", key.as_str()),
    };
    let value: Value = serde_json::from_str(json).map_err(|error| undecodable(&error))?;
    SettingChange::decode(key, value).map_err(|error| {
        undecodable(&format_args!(
            "at {}: {}",
            value_path(&error.path().to_string()),
            error.inner()
        ))
    })
}

pub(super) fn refused(key: SettingKey, path: &str, problem: &str) -> BackendError {
    BackendError::new(
        ErrorCode::BadRequest,
        format!(
            "setting {} at {}: {problem}",
            key.as_str(),
            value_path(path)
        ),
    )
}

fn value_path(path: &str) -> String {
    match path {
        "" | "." => "value".to_owned(),
        path if path.starts_with('[') => format!("value{path}"),
        path => format!("value.{path}"),
    }
}

fn store_failed(error: StoreError) -> BackendError {
    match error {
        StoreError::Decode { what } => {
            BackendError::new(ErrorCode::Internal, format!("cannot decode {what}"))
        }
        other => other.internal("settings store"),
    }
}

fn decode_message(error: StoreError) -> String {
    match error {
        StoreError::Decode { what } => what,
        other => other.to_string(),
    }
}

fn encode_failed(key: SettingKey, error: &serde_json::Error) -> BackendError {
    BackendError::new(
        ErrorCode::Internal,
        format!("cannot encode setting {}: {error}", key.as_str()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::SCHEMA;

    #[tokio::test]
    async fn a_late_publish_never_moves_the_topic_back() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(
            &dir.path().join("host.db"),
            &[minicode_platform::store::ModuleSchema {
                id: "settings",
                schema: SCHEMA,
                migrations: &[],
            }],
        )
        .unwrap();
        let service = SettingsService::new(store, Clock::system(), Default::default());
        let state = |revision| SettingsState {
            revision,
            settings: Settings::default(),
            invalid: Vec::new(),
        };
        service.publish(&state(2));
        service.publish(&state(1));
        assert_eq!(service.topic.item.borrow().cursor, "2");
    }
}
