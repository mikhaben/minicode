use std::collections::{BTreeMap, HashSet};

use rusqlite::{Connection, OptionalExtension, Transaction, params};

use minicode_forges::helpers::timestamp_ms;
use minicode_platform::store::StoreError;
use minicode_protocol::inbox::{InboxSeen, InboxSeenEntry};

pub(crate) fn seen_time(updated_at: &str) -> i64 {
    timestamp_ms(updated_at)
}

pub(crate) fn unseen(state: &InboxSeen, key: &str, updated_at: &str) -> bool {
    state.seeded
        && state
            .items
            .get(key)
            .is_none_or(|seen| seen_time(updated_at) > *seen)
}

pub(crate) fn load(conn: &Connection) -> Result<InboxSeen, StoreError> {
    let seeded = conn
        .prepare_cached("SELECT seeded FROM inbox_seen_state WHERE id = 1")?
        .query_row([], |row| row.get::<_, i64>(0))
        .optional()?
        .is_some_and(|seeded| seeded == 1);
    let mut statement = conn.prepare_cached("SELECT key, seen_at FROM inbox_seen")?;
    let items = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    Ok(InboxSeen { seeded, items })
}

pub(crate) fn seed(
    tx: &Transaction<'_>,
    entries: &[InboxSeenEntry],
    now: i64,
) -> Result<Option<InboxSeen>, StoreError> {
    if entries.is_empty() || load(tx)?.seeded {
        return Ok(None);
    }
    forward(tx, entries, now)?;
    tx.execute(
        "INSERT INTO inbox_seen_state (id, seeded) VALUES (1, 1) \
         ON CONFLICT (id) DO UPDATE SET seeded = 1",
        [],
    )?;
    Ok(Some(load(tx)?))
}

pub(crate) fn mark(
    tx: &Transaction<'_>,
    entries: &[InboxSeenEntry],
    now: i64,
) -> Result<InboxSeen, StoreError> {
    forward(tx, entries, now)?;
    load(tx)
}

fn forward(tx: &Transaction<'_>, entries: &[InboxSeenEntry], now: i64) -> Result<(), StoreError> {
    let mut statement = tx.prepare_cached(
        "INSERT INTO inbox_seen (key, seen_at, listed_at) VALUES (?1, ?2, ?3) \
         ON CONFLICT (key) DO UPDATE SET seen_at = MAX(seen_at, excluded.seen_at), \
         listed_at = MAX(listed_at, excluded.listed_at)",
    )?;
    for entry in entries {
        statement.execute(params![entry.key, seen_time(&entry.updated_at), now])?;
    }
    Ok(())
}

pub(crate) fn observe(
    tx: &Transaction<'_>,
    listed: &HashSet<String>,
    prefixes: &[String],
    now: i64,
    cutoff: i64,
) -> Result<Option<InboxSeen>, StoreError> {
    let mut touch =
        tx.prepare_cached("UPDATE inbox_seen SET listed_at = MAX(listed_at, ?2) WHERE key = ?1")?;
    for key in listed {
        touch.execute(params![key, now])?;
    }
    let stale: Vec<String> = {
        let mut statement = tx.prepare_cached("SELECT key FROM inbox_seen WHERE listed_at < ?1")?;
        let keys = statement
            .query_map([cutoff], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        keys.into_iter()
            .filter(|key| {
                !listed.contains(key) && prefixes.iter().any(|prefix| key.starts_with(prefix))
            })
            .collect()
    };
    if stale.is_empty() {
        return Ok(None);
    }
    let mut delete = tx.prepare_cached("DELETE FROM inbox_seen WHERE key = ?1")?;
    for key in &stale {
        delete.execute([key])?;
    }
    Ok(Some(load(tx)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY_MS: i64 = 24 * 60 * 60_000;
    const OLD: &str = "2026-08-01T00:00:00Z";

    fn entry(key: &str) -> InboxSeenEntry {
        InboxSeenEntry {
            key: key.to_owned(),
            updated_at: OLD.to_owned(),
        }
    }

    #[test]
    fn a_mark_is_forgotten_a_month_after_its_item_was_last_listed() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(crate::SCHEMA).unwrap();
        let tx = conn.transaction().unwrap();
        let now = timestamp_ms("2026-10-14T12:00:00Z");
        let (hidden, shown) = ("github:o/r#1", "github:o/r#2");
        seed(&tx, &[entry(hidden), entry(shown)], now).unwrap();
        let listed = HashSet::from([shown.to_owned()]);
        let prefixes = ["github:".to_owned()];

        observe(&tx, &listed, &prefixes, now, now - 30 * DAY_MS).unwrap();
        let state = load(&tx).unwrap();
        assert!(!unseen(&state, hidden, OLD), "{state:?}");

        let later = now + 31 * DAY_MS;
        observe(&tx, &listed, &prefixes, later, later - 30 * DAY_MS).unwrap();
        let state = load(&tx).unwrap();
        assert!(unseen(&state, hidden, OLD), "{state:?}");
        assert!(!unseen(&state, shown, OLD), "{state:?}");
    }
}
