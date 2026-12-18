use super::{APPLICATION_ID, StoreError, backup, schema};
use rusqlite::{Connection, Transaction, TransactionBehavior, params};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub struct Migration {
    pub version: u32,
    pub name: &'static str,
    pub step: Step,
}

pub enum Step {
    Sql(&'static str),
    Rust {
        run: fn(&Transaction<'_>) -> Result<(), MigrationError>,
        source: &'static str,
    },
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct MigrationError(pub String);

impl From<rusqlite::Error> for MigrationError {
    fn from(error: rusqlite::Error) -> Self {
        Self(error.to_string())
    }
}
impl From<serde_json::Error> for MigrationError {
    fn from(error: serde_json::Error) -> Self {
        Self(error.to_string())
    }
}

pub struct ModuleSchema {
    pub id: &'static str,
    pub schema: &'static str,
    pub migrations: &'static [Migration],
}

pub(crate) const LEDGER: &str = "CREATE TABLE _migrations (
    module TEXT NOT NULL,
    version INTEGER NOT NULL,
    name TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    PRIMARY KEY (module, version)
) STRICT;";

fn hash(source: &str) -> String {
    hex::encode(Sha256::digest(source.as_bytes()))
}

fn content(step: &Step) -> &'static str {
    match step {
        Step::Sql(sql) => sql,
        Step::Rust { source, .. } => source,
    }
}

fn failed(
    path: &Path,
    module: &str,
    version: u32,
    source: impl Into<MigrationError>,
) -> StoreError {
    StoreError::Migration {
        path: path.to_owned(),
        module: module.to_owned(),
        version,
        source: source.into(),
    }
}

pub(crate) fn validate(path: &Path, modules: &[ModuleSchema]) -> Result<(), StoreError> {
    let mut ids = BTreeSet::new();
    for module in modules {
        let mut names = BTreeSet::new();
        let invalid = if !ids.insert(module.id) {
            Some("duplicate module id")
        } else if module.schema.trim().is_empty() && !module.migrations.is_empty() {
            Some("steps require a non-empty schema")
        } else {
            None
        };
        if let Some(reason) = invalid {
            return Err(failed(
                path,
                module.id,
                0,
                MigrationError(reason.to_owned()),
            ));
        }
        for (index, migration) in module.migrations.iter().enumerate() {
            let reason = if migration.version as usize != index + 1 {
                Some("versions must be contiguous from 1")
            } else if !names.insert(migration.name) {
                Some("step names must be unique")
            } else if matches!(&migration.step, Step::Sql(sql) if sql.trim().is_empty()) {
                Some("SQL must not be empty")
            } else {
                None
            };
            if let Some(reason) = reason {
                return Err(failed(
                    path,
                    module.id,
                    0,
                    MigrationError(reason.to_owned()),
                ));
            }
        }
    }
    Ok(())
}

pub(super) fn history(
    conn: &Connection,
    path: &Path,
    modules: &[ModuleSchema],
) -> Result<BTreeMap<String, u32>, StoreError> {
    let present: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='_migrations')",
        [],
        |row| row.get(0),
    )?;
    if !present {
        return Err(StoreError::SchemaChanged {
            path: path.to_owned(),
        });
    }
    let mut stmt = conn.prepare(
        "SELECT module, version, name, sha256 FROM _migrations ORDER BY module, version",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, u32>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
        ))
    })?;
    let mut versions = BTreeMap::new();
    for row in rows {
        let (id, version, name, checksum) = row?;
        let known = modules.iter().find(|module| module.id == id);
        if known.is_none_or(|module| version as usize > module.migrations.len()) {
            return Err(StoreError::SchemaNewer {
                path: path.to_owned(),
                module: id,
                stored: version,
                known: known.map(|module| module.migrations.len() as u32),
            });
        }
        let module = known.expect("checked module exists");
        let expected = versions.get(&id).map_or(0, |v| v + 1);
        let (expected_name, expected_hash) = if version == 0 {
            ("baseline", hash(""))
        } else {
            let migration = &module.migrations[version as usize - 1];
            (migration.name, hash(content(&migration.step)))
        };
        if version != expected || name != expected_name || checksum != expected_hash {
            return Err(StoreError::MigrationChanged {
                path: path.to_owned(),
                module: id,
                version,
            });
        }
        versions.insert(id, version);
    }
    Ok(versions)
}

fn record(
    tx: &Transaction<'_>,
    id: &str,
    version: u32,
    name: &str,
    source: &str,
) -> Result<(), rusqlite::Error> {
    tx.execute(
        "INSERT INTO _migrations(module,version,name,sha256) VALUES (?1,?2,?3,?4)",
        params![id, version, name, hash(source)],
    )?;
    Ok(())
}

fn create(tx: &Transaction<'_>, module: &ModuleSchema) -> Result<(), rusqlite::Error> {
    tx.execute_batch(module.schema)?;
    record(tx, module.id, 0, "baseline", "")?;
    for migration in module.migrations {
        record(
            tx,
            module.id,
            migration.version,
            migration.name,
            content(&migration.step),
        )?;
    }
    Ok(())
}

pub(crate) fn apply(
    conn: &mut Connection,
    path: &Path,
    modules: &[ModuleSchema],
    fresh: bool,
) -> Result<(), StoreError> {
    apply_with_backup(conn, path, modules, fresh, backup::before_migration)
}

pub(crate) fn apply_with_backup(
    conn: &mut Connection,
    path: &Path,
    modules: &[ModuleSchema],
    fresh: bool,
    backup: impl FnOnce(&Connection, &Path) -> Result<(), StoreError>,
) -> Result<(), StoreError> {
    let versions = if fresh {
        BTreeMap::new()
    } else {
        history(conn, path, modules)?
    };
    let pending = modules.iter().any(|m| {
        versions
            .get(m.id)
            .is_none_or(|v| (*v as usize) < m.migrations.len())
    });
    if !fresh && pending {
        conn.execute_batch("PRAGMA synchronous=FULL;")?;
        backup(conn, path)?;
    }
    conn.execute_batch("PRAGMA foreign_keys=OFF;")?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let versions = if fresh {
        tx.pragma_update(None, "application_id", APPLICATION_ID)?;
        tx.execute_batch(LEDGER)?;
        BTreeMap::new()
    } else {
        history(&tx, path, modules)?
    };
    for module in modules {
        let Some(&version) = versions.get(module.id) else {
            create(&tx, module).map_err(|source| {
                if fresh {
                    StoreError::Schema {
                        path: path.to_owned(),
                        source,
                    }
                } else {
                    failed(path, module.id, 0, source)
                }
            })?;
            continue;
        };
        for migration in module.migrations.iter().filter(|m| m.version > version) {
            let result = match &migration.step {
                Step::Sql(sql) => tx.execute_batch(sql).map_err(MigrationError::from),
                Step::Rust { run, .. } => run(&tx),
            };
            result
                .and_then(|()| {
                    record(
                        &tx,
                        module.id,
                        migration.version,
                        migration.name,
                        content(&migration.step),
                    )
                    .map_err(MigrationError::from)
                })
                .map_err(|source| failed(path, module.id, migration.version, source))?;
        }
    }
    check_foreign_keys(&tx, path)?;
    schema::compare(&tx, path, modules)?;
    tx.commit()?;
    Ok(())
}

pub(super) fn check_foreign_keys(conn: &Connection, path: &Path) -> Result<(), StoreError> {
    let check_failed = |source| failed(path, "foreign_key_check", 0, source);
    let mut stmt = conn
        .prepare("PRAGMA foreign_key_check")
        .map_err(check_failed)?;
    let mut rows = stmt.query([]).map_err(check_failed)?;
    if let Some(row) = rows.next().map_err(check_failed)? {
        let table: String = row.get(0)?;
        return Err(failed(
            path,
            &table,
            0,
            MigrationError(format!("foreign_key_check failed for table {table}")),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
