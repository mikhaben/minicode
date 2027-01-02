use rusqlite::{OptionalExtension, Row, params};

use minicode_kernel::Clock;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::remote::{MachineEvent, MachineEventKind, SshTarget};

const NAME_CHARS: usize = 100;

const EVENTS_PER_MACHINE: i64 = 50;

const LOCAL_HOST_KEY: &str = "remote.localHost.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StoredMachine {
    pub id: String,
    pub name: String,
    pub ssh: SshTarget,
    pub environment_id: String,
    pub target: String,
    pub created_at: i64,
    pub disconnected_at: Option<i64>,
    pub history: Vec<MachineEvent>,
}

#[derive(Debug, Clone)]
pub(crate) struct NewMachine {
    pub existing: Option<String>,
    pub name: String,
    pub ssh: SshTarget,
    pub environment_id: String,
    pub target: String,
}

pub(crate) fn machine_name(name: &str) -> String {
    name.trim().chars().take(NAME_CHARS).collect()
}

#[derive(Clone)]
pub struct Machines {
    store: Store,
    clock: Clock,
}

impl Machines {
    pub fn new(store: Store, clock: Clock) -> Machines {
        Machines { store, clock }
    }

    pub(crate) async fn list(&self) -> Result<Vec<StoredMachine>, BackendError> {
        self.store
            .read(|conn| {
                let mut statement = conn.prepare(&format!(
                    "SELECT {COLUMNS} FROM machines ORDER BY created_at, id"
                ))?;
                let rows = statement.query_map([], machine_row)?;
                let mut machines = rows.collect::<Result<Vec<_>, _>>()?;
                for machine in &mut machines {
                    machine.history = history(conn, &machine.id)?;
                }
                Ok(machines)
            })
            .await
            .map_err(store_error)
    }

    pub(crate) async fn stored(&self, id: &str) -> Result<StoredMachine, BackendError> {
        let id = id.to_owned();
        let found = self
            .store
            .read(move |conn| Ok(find(conn, &id)?))
            .await
            .map_err(store_error)?;
        found.ok_or_else(gone)
    }

    pub(crate) async fn save(&self, new: NewMachine) -> Result<StoredMachine, BackendError> {
        let now = self.clock.now_ms();
        let candidate = uuid::Uuid::new_v4().to_string();
        let saved = self
            .store
            .write(move |tx| {
                if let Some(existing) = &new.existing
                    && find(tx, existing)?.is_none()
                {
                    return Ok(None);
                }
                let by_environment: Option<String> = tx
                    .query_row(
                        "SELECT id FROM machines WHERE environment_id = ?1",
                        [&new.environment_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                let previous = match by_environment.as_ref().or(new.existing.as_ref()) {
                    Some(id) => find(tx, id)?,
                    None => None,
                };
                if let Some(previous) = previous
                    && (previous.ssh != new.ssh || previous.environment_id != new.environment_id)
                {
                    forget_local_host(tx, &previous.environment_id)?;
                }
                let added = by_environment.is_none() && new.existing.is_none();
                let id = by_environment
                    .or_else(|| new.existing.clone())
                    .unwrap_or(candidate);
                tx.execute(
                    "INSERT INTO machines \
                     (id, name, ssh_target, ssh_port, environment_id, target, created_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
                     ON CONFLICT(id) DO UPDATE SET name = excluded.name, \
                     ssh_target = excluded.ssh_target, ssh_port = excluded.ssh_port, \
                     environment_id = excluded.environment_id, target = excluded.target",
                    params![
                        id,
                        new.name,
                        new.ssh.target,
                        new.ssh.port,
                        new.environment_id,
                        new.target,
                        now
                    ],
                )?;
                if added {
                    record(
                        tx,
                        &id,
                        &new.environment_id,
                        &new.name,
                        MachineEventKind::Added,
                        now,
                    )?;
                }
                Ok(find(tx, &id)?)
            })
            .await
            .map_err(store_error)?;
        saved.ok_or_else(|| {
            BackendError::new(
                ErrorCode::NotFound,
                "The machine was removed while it was being set up",
            )
            .with_reason("machine_removed")
        })
    }

    pub(crate) async fn set_disconnected(
        &self,
        id: &str,
        disconnected: bool,
    ) -> Result<StoredMachine, BackendError> {
        let id = id.to_owned();
        let now = self.clock.now_ms();
        let saved = self
            .store
            .write(move |tx| {
                let Some(machine) = find(tx, &id)? else {
                    return Ok(None);
                };
                tx.execute(
                    "UPDATE machines SET disconnected_at = ?1 WHERE id = ?2",
                    params![disconnected.then_some(now), machine.id],
                )?;
                let event = if disconnected {
                    MachineEventKind::Disconnected
                } else {
                    MachineEventKind::Connected
                };
                record(
                    tx,
                    &machine.id,
                    &machine.environment_id,
                    &machine.name,
                    event,
                    now,
                )?;
                Ok(find(tx, &machine.id)?)
            })
            .await
            .map_err(store_error)?;
        saved.ok_or_else(gone)
    }

    pub(crate) async fn delete(&self, id: &str) -> Result<bool, BackendError> {
        let id = id.to_owned();
        self.store
            .write(move |tx| {
                let environment: Option<String> = tx
                    .query_row(
                        "DELETE FROM machines WHERE id = ?1 RETURNING environment_id",
                        [id],
                        |row| row.get(0),
                    )
                    .optional()?;
                if let Some(environment) = &environment {
                    forget_local_host(tx, environment)?;
                }
                Ok(environment.is_some())
            })
            .await
            .map_err(store_error)
    }

    pub(crate) async fn local_host(
        &self,
        environment_id: &str,
    ) -> Result<Option<String>, BackendError> {
        let key = format!("{LOCAL_HOST_KEY}{environment_id}");
        self.store
            .read(move |conn| {
                Ok(conn
                    .query_row("SELECT value FROM metadata WHERE key = ?1", [key], |row| {
                        row.get(0)
                    })
                    .optional()?)
            })
            .await
            .map_err(store_error)
    }

    pub(crate) async fn learn_local_host(
        &self,
        id: &str,
        environment_id: &str,
        host: &str,
    ) -> Result<bool, BackendError> {
        let key = format!("{LOCAL_HOST_KEY}{environment_id}");
        let (id, environment_id, host) =
            (id.to_owned(), environment_id.to_owned(), host.to_owned());
        self.store
            .write(move |tx| {
                let written = tx.execute(
                    "INSERT INTO metadata (key, value) SELECT ?1, ?2 WHERE EXISTS \
                     (SELECT 1 FROM machines WHERE id = ?3 AND environment_id = ?4) \
                     ON CONFLICT (key) DO UPDATE SET value = excluded.value \
                     WHERE value <> excluded.value",
                    [key, host, id, environment_id],
                )?;
                Ok(written > 0)
            })
            .await
            .map_err(store_error)
    }
}

const COLUMNS: &str =
    "id, name, ssh_target, ssh_port, environment_id, target, created_at, disconnected_at";

pub async fn expire_orphan_history(store: &Store, before: i64) -> Result<u64, BackendError> {
    store
        .write(move |tx| {
            let removed = tx.execute(
                "DELETE FROM machine_events WHERE machine_id NOT IN (SELECT id FROM machines) \
                 AND machine_id IN (SELECT machine_id FROM machine_events \
                 GROUP BY machine_id HAVING MAX(at) < ?1)",
                [before],
            )?;
            Ok(removed as u64)
        })
        .await
        .map_err(store_error)
}

fn find(conn: &rusqlite::Connection, id: &str) -> Result<Option<StoredMachine>, rusqlite::Error> {
    let found = conn
        .query_row(
            &format!(
                "SELECT {COLUMNS} FROM machines WHERE id = ?1 OR environment_id = ?1 \
                 ORDER BY id = ?1 DESC LIMIT 1"
            ),
            [id],
            machine_row,
        )
        .optional()?;
    found
        .map(|mut machine| {
            machine.history = history(conn, &machine.id)?;
            Ok(machine)
        })
        .transpose()
}

fn forget_local_host(
    tx: &rusqlite::Transaction<'_>,
    environment_id: &str,
) -> Result<(), rusqlite::Error> {
    tx.execute(
        "DELETE FROM metadata WHERE key = ?1",
        [format!("{LOCAL_HOST_KEY}{environment_id}")],
    )?;
    Ok(())
}

fn history(conn: &rusqlite::Connection, id: &str) -> Result<Vec<MachineEvent>, rusqlite::Error> {
    let mut statement = conn.prepare_cached(
        "SELECT event, at FROM machine_events WHERE machine_id = ?1 ORDER BY at DESC, rowid DESC",
    )?;
    let events = statement.query_map([id], |row| {
        Ok(MachineEvent {
            event: MachineEventKind::parse(&row.get::<_, String>(0)?),
            at: row.get(1)?,
        })
    })?;
    events.collect()
}

fn record(
    tx: &rusqlite::Transaction<'_>,
    id: &str,
    environment_id: &str,
    name: &str,
    event: MachineEventKind,
    at: i64,
) -> Result<(), rusqlite::Error> {
    tx.execute(
        "INSERT INTO machine_events (machine_id, environment_id, name, event, at) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, environment_id, name, event.as_str(), at],
    )?;
    tx.execute(
        "DELETE FROM machine_events WHERE machine_id = ?1 AND rowid NOT IN \
         (SELECT rowid FROM machine_events WHERE machine_id = ?1 \
          ORDER BY at DESC, rowid DESC LIMIT ?2)",
        params![id, EVENTS_PER_MACHINE],
    )?;
    Ok(())
}

fn machine_row(row: &Row<'_>) -> Result<StoredMachine, rusqlite::Error> {
    Ok(StoredMachine {
        id: row.get(0)?,
        name: row.get(1)?,
        ssh: SshTarget {
            target: row.get(2)?,
            port: row.get(3)?,
        },
        environment_id: row.get(4)?,
        target: row.get(5)?,
        created_at: row.get(6)?,
        disconnected_at: row.get(7)?,
        history: Vec::new(),
    })
}

pub(crate) fn gone() -> BackendError {
    BackendError::new(ErrorCode::NotFound, "Machine is no longer connected")
        .with_reason("machine_not_found")
}

fn store_error(error: StoreError) -> BackendError {
    error.internal("cannot read or write the machines")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_51st_event_drops_the_oldest() {
        let dir = std::path::Path::new("/tmp")
            .join(format!("mc-rh-machines-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir(&dir).unwrap();
        let store = Store::open(
            &dir.join("host.db"),
            &[minicode_platform::store::ModuleSchema {
                id: "remote",
                schema: super::super::SCHEMA,
                migrations: &[],
            }],
        )
        .unwrap();
        store
            .write(|tx| {
                for id in ["m1", "m2"] {
                    for at in 1..=EVENTS_PER_MACHINE {
                        record(tx, id, "env", "box", MachineEventKind::Connected, at)?;
                    }
                }
                record(tx, "m1", "env", "box", MachineEventKind::Disconnected, 51)?;
                Ok(())
            })
            .await
            .unwrap();
        let (m1, m2) = store
            .read(|conn| Ok((history(conn, "m1")?, history(conn, "m2")?)))
            .await
            .unwrap();
        assert_eq!(m1.len(), 50);
        assert_eq!(
            (m1[0].event, m1[0].at, m1[49].at),
            (MachineEventKind::Disconnected, 51, 2)
        );
        assert_eq!((m2.len(), m2[49].at), (50, 1));
        store.close().await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
