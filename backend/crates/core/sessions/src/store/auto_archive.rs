use minicode_protocol::sessions::{ActorKind, HostSession};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use super::SessionStore;
use crate::errors::SessionError;

pub(super) fn record_unarchive(
    tx: &Transaction<'_>,
    value: &HostSession,
    previous: Option<&HostSession>,
    at: i64,
) -> Result<(), SessionError> {
    if value.archived || !previous.is_some_and(|previous| previous.archived) {
        return Ok(());
    }
    tx.prepare_cached(
        "UPDATE sessions SET body = json_set(body, '$.unarchivedAt', ?2) WHERE id = ?1",
    )?
    .execute(params![value.session.id, at])?;
    Ok(())
}

impl SessionStore {
    pub(crate) fn auto_archive_kept(conn: &Connection, id: &str) -> Result<bool, SessionError> {
        Ok(conn.prepare_cached(
            "SELECT COALESCE(json_extract(body, '$.autoArchiveKept'), 0) FROM sessions WHERE id = ?1",
        )?.query_row([id], |row| row.get(0)).optional()?.unwrap_or(false))
    }

    pub(crate) fn record_unarchive_as(
        tx: &Transaction<'_>,
        value: &HostSession,
        previous: Option<&HostSession>,
        at: i64,
        user_requested: bool,
    ) -> Result<(), SessionError> {
        record_unarchive(tx, value, previous, at)?;
        if !value.archived
            && user_requested
            && previous.is_some_and(|previous| {
                previous.archived
                    && previous
                        .archived_by
                        .as_ref()
                        .is_some_and(|actor| actor.kind == ActorKind::Daemon)
            })
        {
            tx.prepare_cached("UPDATE sessions SET body = json_set(body, '$.autoArchiveKept', json('true')) WHERE id = ?1")?
                .execute([&value.session.id])?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::fixtures::value;
    use minicode_protocol::sessions::Actor;

    #[test]
    fn a_body_without_the_keep_key_is_not_kept() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE sessions (id TEXT PRIMARY KEY, body TEXT); INSERT INTO sessions VALUES ('old', '{}');").unwrap();
        assert!(!SessionStore::auto_archive_kept(&conn, "old").unwrap());
    }

    #[test]
    fn only_a_users_explicit_restore_of_a_daemon_archive_marks_a_keep() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE sessions (id TEXT PRIMARY KEY, body TEXT); INSERT INTO sessions VALUES ('s', '{}');").unwrap();
        let next = value("s", vec![]);
        for archived_by in [None, Some(Actor::user()), Some(Actor::daemon())] {
            for user_requested in [false, true] {
                conn.execute("UPDATE sessions SET body = '{}'", []).unwrap();
                let previous = HostSession {
                    archived: true,
                    archived_by: archived_by.clone(),
                    ..next.clone()
                };
                let tx = conn.transaction().unwrap();
                SessionStore::record_unarchive_as(&tx, &next, Some(&previous), 123, user_requested)
                    .unwrap();
                assert_eq!(SessionStore::unarchived_at(&tx, "s").unwrap(), Some(123));
                assert_eq!(
                    SessionStore::auto_archive_kept(&tx, "s").unwrap(),
                    user_requested && archived_by == Some(Actor::daemon()),
                    "user_requested={user_requested}, {archived_by:?}"
                );
                tx.commit().unwrap();
            }
        }
    }
}
