use rusqlite::{OptionalExtension, params};

use minicode_kernel::error::BackendError;
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::AppId;
use minicode_protocol::push::PushAlerts;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TokenRow {
    pub device_id: String,
    pub app: AppId,
    pub updated_at: i64,
    pub last_error: Option<String>,
    pub alerts: PushAlerts,
}

pub(crate) async fn register(
    store: &Store,
    device: String,
    app: AppId,
    token: String,
    alerts: PushAlerts,
    now: i64,
) -> Result<(), BackendError> {
    store
        .write(move |tx| {
            tx.prepare_cached("DELETE FROM push_tokens WHERE token = ?1 AND device_id <> ?2")?
                .execute(params![token, device])?;
            tx.prepare_cached(
                "INSERT INTO push_tokens (device_id, app, token, updated_at, alert_attention, \
                 alert_finished, alert_automations) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
                 ON CONFLICT (device_id) DO UPDATE SET app = excluded.app, \
                 updated_at = excluded.updated_at, \
                 alert_attention = excluded.alert_attention, \
                 alert_finished = excluded.alert_finished, \
                 alert_automations = excluded.alert_automations, \
                 last_error = CASE WHEN token = excluded.token THEN last_error END, \
                 token = excluded.token",
            )?
            .execute(params![
                device,
                app.as_str(),
                token,
                now,
                alerts.attention,
                alerts.finished,
                alerts.automations,
            ])?;
            Ok(())
        })
        .await
        .map_err(failed)
}

pub(crate) async fn unregister(store: &Store, device: String) -> Result<(), BackendError> {
    store
        .write(move |tx| {
            tx.prepare_cached("DELETE FROM push_tokens WHERE device_id = ?1")?
                .execute([device])?;
            Ok(())
        })
        .await
        .map_err(failed)
}

pub(crate) async fn rows(store: &Store, app: Option<AppId>) -> Result<Vec<TokenRow>, BackendError> {
    store
        .read(move |conn| {
            let mut statement = conn.prepare_cached(
                "SELECT device_id, app, updated_at, last_error, alert_attention, alert_finished, \
                 alert_automations FROM push_tokens \
                 WHERE ?1 IS NULL OR app = ?1 ORDER BY updated_at, device_id",
            )?;
            let rows = statement.query_map([app.as_ref().map(AppId::as_str)], |row| {
                let app: String = row.get(1)?;
                Ok(TokenRow {
                    device_id: row.get(0)?,
                    app: app.parse().map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(
                            1,
                            rusqlite::types::Type::Text,
                            Box::new(error),
                        )
                    })?,
                    updated_at: row.get(2)?,
                    last_error: row.get(3)?,
                    alerts: PushAlerts {
                        attention: row.get(4)?,
                        finished: row.get(5)?,
                        automations: row.get(6)?,
                    },
                })
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await
        .map_err(failed)
}

pub(crate) async fn token(
    store: &Store,
    device: String,
    app: AppId,
) -> Result<Option<(String, PushAlerts)>, BackendError> {
    store
        .read(move |conn| {
            Ok(conn
                .prepare_cached(
                    "SELECT token, alert_attention, alert_finished, alert_automations \
                     FROM push_tokens WHERE device_id = ?1 AND app = ?2",
                )?
                .query_row(params![device, app.as_str()], |row| {
                    Ok((
                        row.get(0)?,
                        PushAlerts {
                            attention: row.get(1)?,
                            finished: row.get(2)?,
                            automations: row.get(3)?,
                        },
                    ))
                })
                .optional()?)
        })
        .await
        .map_err(failed)
}

pub(crate) async fn delete(
    store: &Store,
    device: String,
    token: String,
) -> Result<(), BackendError> {
    store
        .write(move |tx| {
            tx.prepare_cached("DELETE FROM push_tokens WHERE device_id = ?1 AND token = ?2")?
                .execute(params![device, token])?;
            Ok(())
        })
        .await
        .map_err(failed)
}

pub(crate) async fn set_error(
    store: &Store,
    device: String,
    token: String,
    error: Option<String>,
) -> Result<(), BackendError> {
    store
        .write(move |tx| {
            tx.prepare_cached(
                "UPDATE push_tokens SET last_error = ?1 WHERE device_id = ?2 AND token = ?3",
            )?
            .execute(params![error, device, token])?;
            Ok(())
        })
        .await
        .map_err(failed)
}

fn failed(error: StoreError) -> BackendError {
    error.internal("the phone alerts cannot use the store")
}
