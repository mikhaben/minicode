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

pub fn stop_children_for_parents(
    tx: &Transaction<'_>,
    parent_ids: &[String],
    command: &str,
    now: i64,
) -> rusqlite::Result<Vec<(String, String)>> {
    let mut stopped = Vec::new();
    for parent_id in parent_ids {
        let children = tx
            .prepare_cached(
                "SELECT child_id FROM remote_agent_links l
                 WHERE parent_session_id = ?1
                   AND (state IN ('preparing', 'running', 'waiting_for_user')
                     OR (state NOT IN ('archiving', 'archived') AND EXISTS (
                       SELECT 1 FROM remote_agent_outbox o
                       WHERE o.child_id = l.child_id
                         AND o.kind = 'send'
                         AND o.state IN ('pending', 'sending'))))
                 ORDER BY created_at ASC, child_id ASC",
            )?
            .query_map([parent_id], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        for child_id in children {
            if store_stop(tx, &child_id, &format!("{command}:{child_id}"), now)? {
                stopped.push((parent_id.clone(), child_id));
            }
        }
    }
    Ok(stopped)
}

pub(super) fn store_stop(
    tx: &Transaction<'_>,
    child_id: &str,
    command_id: &str,
    now: i64,
) -> rusqlite::Result<bool> {
    let link: Option<(String, String, Option<String>)> = tx
        .prepare_cached(
            "SELECT state, prepare_state, current_turn
             FROM remote_agent_links WHERE child_id = ?1",
        )?
        .query_row([child_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .ok();
    let Some((state, prepare_state, current_turn)) = link else {
        return Ok(false);
    };
    tx.execute(
        "UPDATE remote_agent_outbox
         SET state = 'cancelled', updated_at = ?2
         WHERE child_id = ?1 AND kind = 'send' AND state = 'pending'",
        params![child_id, now],
    )?;

    let in_flight: Vec<(i64, String)> = tx
        .prepare_cached(
            "SELECT seq, command_id FROM remote_agent_outbox
             WHERE child_id = ?1 AND kind = 'send' AND state = 'sending'
             ORDER BY seq ASC",
        )?
        .query_map([child_id], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let mut targeted_active_work = false;
    if state == "preparing" {
        targeted_active_work = true;
        if prepare_state == "pending" || prepare_state == "cancelled" {
            tx.execute(
                "UPDATE remote_agent_links
                 SET prepare_state = 'cancelled', prepare_stop_requested = 1, updated_at = ?2
                 WHERE child_id = ?1 AND state = 'preparing' AND prepare_state = 'pending'",
                params![child_id, now],
            )?;
        } else {
            tx.execute(
                "UPDATE remote_agent_links
                 SET prepare_stop_requested = 1, updated_at = ?2
                 WHERE child_id = ?1 AND state = 'preparing'",
                params![child_id, now],
            )?;
            let target_cmd = format!("remote-send:{child_id}:0");
            tx.execute(
                "INSERT OR IGNORE INTO remote_agent_outbox (
                    child_id, kind, command_id, payload, steer, target_turn,
                    target_command_id, state, created_at, updated_at
                ) VALUES (?1, 'stop', ?2, NULL, 0, NULL, ?3, 'pending', ?4, ?4)",
                params![child_id, format!("{command_id}:prepare"), target_cmd, now],
            )?;
        }
    }

    for (seq, send_cmd) in &in_flight {
        targeted_active_work = true;
        tx.execute(
            "INSERT OR IGNORE INTO remote_agent_outbox (
                child_id, kind, command_id, payload, steer, target_turn,
                target_command_id, state, created_at, updated_at
            ) VALUES (?1, 'stop', ?2, NULL, 0, NULL, ?3, 'pending', ?4, ?4)",
            params![child_id, format!("{command_id}:send:{seq}"), send_cmd, now],
        )?;
    }

    if matches!(state.as_str(), "running" | "waiting_for_user") {
        targeted_active_work = true;
        if let Some(turn) = current_turn.as_deref() {
            tx.execute(
                "INSERT OR IGNORE INTO remote_agent_outbox (
                    child_id, kind, command_id, payload, steer, target_turn,
                    target_command_id, state, created_at, updated_at
                ) VALUES (?1, 'stop', ?2, NULL, 0, ?3, NULL, 'pending', ?4, ?4)",
                params![child_id, command_id, turn, now],
            )?;
        } else if in_flight.is_empty() {
            let latest_accepted: Option<String> = tx
                .prepare_cached(
                    "SELECT command_id FROM remote_agent_outbox
                     WHERE child_id = ?1 AND kind = 'send' AND state = 'accepted'
                     ORDER BY seq DESC LIMIT 1",
                )?
                .query_row([child_id], |row| row.get(0))
                .ok();
            let target_cmd = latest_accepted.unwrap_or_else(|| format!("remote-send:{child_id}:0"));
            tx.execute(
                "INSERT OR IGNORE INTO remote_agent_outbox (
                    child_id, kind, command_id, payload, steer, target_turn,
                    target_command_id, state, created_at, updated_at
                ) VALUES (?1, 'stop', ?2, NULL, 0, NULL, ?3, 'pending', ?4, ?4)",
                params![child_id, command_id, target_cmd, now],
            )?;
        }
    }

    Ok(targeted_active_work)
}
