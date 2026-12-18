use rusqlite::{Connection, OptionalExtension};
use uuid::Uuid;

use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::Namespace;
use minicode_protocol::backend::{BackendIdentity, BackendIdentityParams};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub environment_id: String,
    pub namespace: Namespace,
}

enum Recorded {
    Ours { environment_id: String },
    OtherNamespace(String),
}

pub fn recorded_namespace(conn: &Connection) -> Result<Option<String>, StoreError> {
    recorded(conn, "namespace")
}

pub fn recorded_environment(conn: &Connection) -> Result<Option<String>, StoreError> {
    recorded(conn, "environmentId")
}

fn recorded(conn: &Connection, key: &str) -> Result<Option<String>, StoreError> {
    let has_metadata: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'metadata')",
        [],
        |row| row.get(0),
    )?;
    if !has_metadata {
        return Ok(None);
    }
    Ok(conn
        .query_row("SELECT value FROM metadata WHERE key = ?1", [key], |row| {
            row.get(0)
        })
        .optional()?)
}

pub async fn load_identity(store: &Store, namespace: Namespace) -> Result<Identity, BackendError> {
    let candidate = Uuid::new_v4().to_string();
    let recorded = store
        .write(move |tx| {
            let owner = recorded_namespace(tx)?;
            if let Some(owner) = owner
                && owner != namespace.as_str()
            {
                return Ok(Recorded::OtherNamespace(owner));
            }
            tx.execute(
                "INSERT OR IGNORE INTO metadata (key, value) VALUES ('namespace', ?1)",
                [namespace.as_str()],
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO metadata (key, value) VALUES ('environmentId', ?1)",
                [candidate],
            )?;
            let environment_id = tx.query_row(
                "SELECT value FROM metadata WHERE key = 'environmentId'",
                [],
                |row| row.get(0),
            )?;
            Ok(Recorded::Ours { environment_id })
        })
        .await
        .map_err(|err: StoreError| {
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot load the backend identity: {err}"),
            )
        })?;
    match recorded {
        Recorded::Ours { environment_id } => Ok(Identity {
            environment_id,
            namespace,
        }),
        Recorded::OtherNamespace(owner) => Err(BackendError::new(
            ErrorCode::Conflict,
            format!(
                "the database belongs to namespace {owner}; namespace {} cannot use it",
                namespace.as_str()
            ),
        )
        .with_reason("namespace_mismatch")),
    }
}

const NAME_CHARS: u64 = 100;

const ICON_BYTES: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Field {
    Keep,
    Set(String),
    Clear,
}

pub(crate) fn machine_identity(conn: &Connection) -> Result<BackendIdentity, rusqlite::Error> {
    let value = |key: &str| {
        conn.query_row("SELECT value FROM metadata WHERE key = ?1", [key], |row| {
            row.get(0)
        })
        .optional()
    };
    Ok(BackendIdentity {
        name: value("name")?,
        icon: value("icon")?,
    })
}

pub async fn read_machine_identity(store: &Store) -> Result<BackendIdentity, BackendError> {
    store
        .read(|conn| Ok(machine_identity(conn)?))
        .await
        .map_err(identity_failed)
}

pub(crate) async fn set_machine_identity(
    store: &Store,
    params: BackendIdentityParams,
) -> Result<BackendIdentity, BackendError> {
    let name = name_change(params.name, params.clear_name)?;
    let icon = icon_change(params.icon, params.clear_icon)?;
    store
        .write(move |tx| {
            for (key, field) in [("name", name), ("icon", icon)] {
                match field {
                    Field::Keep => {}
                    Field::Set(value) => {
                        tx.execute(
                            "INSERT INTO metadata (key, value) VALUES (?1, ?2) \
                             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                            [key, value.as_str()],
                        )?;
                    }
                    Field::Clear => {
                        tx.execute("DELETE FROM metadata WHERE key = ?1", [key])?;
                    }
                }
            }
            Ok(machine_identity(tx)?)
        })
        .await
        .map_err(identity_failed)
}

fn identity_failed(err: StoreError) -> BackendError {
    err.internal("cannot read or save the machine's name and icon")
}

fn name_change(name: Option<String>, clear: bool) -> Result<Field, BackendError> {
    let invalid = |message: &str| {
        BackendError::new(ErrorCode::BadRequest, message).with_reason("invalid_name")
    };
    let Some(name) = name else {
        return Ok(if clear { Field::Clear } else { Field::Keep });
    };
    if clear {
        return Err(invalid(
            "Give the machine a name or clear its name, not both.",
        ));
    }
    let name = name.trim();
    if name.is_empty() {
        return Err(invalid("A machine name can't be blank."));
    }
    if name.chars().any(char::is_control) {
        return Err(invalid("A machine name can't hold a control character."));
    }
    let chars = name.chars().count() as u64;
    if chars > NAME_CHARS {
        return Err(BackendError::limit(
            LimitExceeded {
                name: "name_chars",
                limit: NAME_CHARS,
                actual: chars,
            },
            "A machine name is too long:",
        )
        .with_reason("invalid_name"));
    }
    Ok(Field::Set(name.to_owned()))
}

fn icon_change(icon: Option<String>, clear: bool) -> Result<Field, BackendError> {
    let Some(icon) = icon else {
        return Ok(if clear { Field::Clear } else { Field::Keep });
    };
    if clear {
        return Err(BackendError::new(
            ErrorCode::BadRequest,
            "Pick the machine's icon or clear it, not both.",
        )
        .with_reason("invalid_icon"));
    }
    check_icon(&icon)?;
    Ok(Field::Set(icon))
}

pub fn check_icon(icon: &str) -> Result<(), BackendError> {
    let valid = (1..=ICON_BYTES).contains(&icon.len())
        && icon
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
    if valid {
        return Ok(());
    }
    Err(BackendError::new(
        ErrorCode::BadRequest,
        format!("{icon:?} isn't an icon id: 1 to 32 of a-z, 0-9 and -."),
    )
    .with_reason("invalid_icon"))
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::{recorded_environment, recorded_namespace};

    #[test]
    fn each_identity_row_is_read_by_its_own_key() {
        let conn = Connection::open_in_memory().unwrap();
        assert_eq!(recorded_environment(&conn).unwrap(), None);
        conn.execute_batch(
            "CREATE TABLE metadata (key TEXT PRIMARY KEY, value TEXT NOT NULL); \
             INSERT INTO metadata VALUES ('namespace', 'prod');",
        )
        .unwrap();
        assert_eq!(recorded_environment(&conn).unwrap(), None);
        conn.execute("INSERT INTO metadata VALUES ('environmentId', 'env-1')", [])
            .unwrap();
        assert_eq!(
            recorded_environment(&conn).unwrap().as_deref(),
            Some("env-1")
        );
        assert_eq!(recorded_namespace(&conn).unwrap().as_deref(), Some("prod"));
    }
}
