use minicode_protocol::agent::{WatchRelation, WatchedRemote, WatchedSession};
use rusqlite::{Connection, Transaction, params};

pub fn has_link_conn(
    conn: &Connection,
    watcher_id: &str,
    child_id: &str,
) -> rusqlite::Result<bool> {
    conn.prepare_cached(
        "SELECT 1 FROM remote_agent_links WHERE parent_session_id = ?1 AND child_id = ?2 LIMIT 1",
    )?
    .exists(params![watcher_id, child_id])
}

pub fn has_working_child_conn(conn: &Connection, parent_id: &str) -> rusqlite::Result<bool> {
    conn.prepare_cached(
        "SELECT 1 FROM remote_agent_links
         WHERE parent_session_id = ?1
           AND kept_on_remote = 0
           AND state IN ('preparing', 'running', 'waiting_for_user', 'archiving')
         LIMIT 1",
    )?
    .exists([parent_id])
}

pub fn live_child_count_conn(conn: &Connection, parent_id: &str) -> rusqlite::Result<usize> {
    let count: i64 = conn
        .prepare_cached(
            "SELECT COUNT(*) FROM remote_agent_links
             WHERE parent_session_id = ?1
               AND kept_on_remote = 0
               AND state IN ('preparing', 'running', 'waiting_for_user', 'archiving')",
        )?
        .query_row([parent_id], |row| row.get(0))?;
    Ok(usize::try_from(count).unwrap_or(0))
}

pub fn watching_for_conn(
    conn: &Connection,
    parent_id: &str,
) -> rusqlite::Result<Vec<WatchedSession>> {
    let mut stmt = conn.prepare_cached(
        "SELECT child_id, remote_env, machine_name, remote_session_id, title, harness, model,
                state, offline, last_seen_at
         FROM remote_agent_links
         WHERE parent_session_id = ?1 AND state != 'archived'
         ORDER BY created_at ASC, child_id ASC",
    )?;
    let mut out = Vec::new();
    let mut rows = stmt.query([parent_id])?;
    while let Some(row) = rows.next()? {
        let child_id: String = row.get(0)?;
        let harness_str: String = row.get(5)?;
        out.push(WatchedSession {
            session_id: child_id,
            relation: WatchRelation::Child,
            reports: true,
            row: None,
            tombstone: None,
            remote: Some(WatchedRemote {
                environment_id: row.get(1)?,
                machine_name: row.get(2)?,
                remote_session_id: row.get(3)?,
                title: row.get(4)?,
                harness: harness_str.parse().ok(),
                model: Some(row.get(6)?),
                state: row.get(7)?,
                offline: row.get::<_, i64>(8)? != 0,
                last_seen_at: row.get(9)?,
            }),
        });
    }
    Ok(out)
}

pub fn mark_children_archiving_for_parents(
    tx: &Transaction<'_>,
    parent_ids: &[String],
    now: i64,
) -> rusqlite::Result<usize> {
    let mut changed = 0_usize;
    for parent_id in parent_ids {
        tx.execute(
            "UPDATE remote_agent_outbox
             SET state = 'cancelled', updated_at = ?2
             WHERE kind = 'send' AND state = 'pending'
               AND child_id IN (SELECT child_id FROM remote_agent_links WHERE parent_session_id = ?1)",
            params![parent_id, now],
        )?;
        changed += tx.execute(
            "UPDATE remote_agent_links
             SET state = 'archiving', updated_at = ?2
             WHERE parent_session_id = ?1 AND state != 'archived' AND state != 'archiving'",
            params![parent_id, now],
        )?;
    }
    Ok(changed)
}
