use super::*;

impl SessionStore {
    pub fn set_turn_requeue(
        tx: &Transaction<'_>,
        id: &str,
        requeue: Option<&QueuedMessage>,
    ) -> Result<(), SessionError> {
        let encoded = requeue
            .map(|message| {
                encode(message, || {
                    format!("the latest turn's message of session {id}")
                })
            })
            .transpose()?;
        tx.prepare_cached("UPDATE sessions SET turn_requeue = ?2 WHERE id = ?1")?
            .execute(params![id, encoded])?;
        Ok(())
    }

    pub fn turn_requeue(
        conn: &Connection,
        id: &str,
    ) -> Result<Option<QueuedMessage>, SessionError> {
        let saved: Option<Option<String>> = conn
            .prepare_cached("SELECT turn_requeue FROM sessions WHERE id = ?1")?
            .query_row([id], |row| row.get(0))
            .optional()?;
        saved
            .flatten()
            .map(|body| {
                decode(&body, || {
                    format!("the latest turn's message of session {id}")
                })
            })
            .transpose()
    }

    pub(crate) fn request_user_stop(
        tx: &Transaction<'_>,
        id: &str,
        run_id: &str,
    ) -> Result<(), SessionError> {
        tx.prepare_cached(
            "UPDATE sessions SET body = json_set(body, '$.userStopRunId', ?2) \
             WHERE id = ?1 AND status = 'running' AND run_id = ?2",
        )?
        .execute(params![id, run_id])?;
        Ok(())
    }

    pub(crate) fn user_stop_requested(
        conn: &Connection,
        id: &str,
        run_id: &str,
    ) -> Result<bool, SessionError> {
        Ok(conn
            .prepare_cached(
                "SELECT 1 FROM sessions WHERE id = ?1 AND run_id = ?2 \
             AND CASE WHEN json_valid(body) THEN json_extract(body, '$.userStopRunId') END = ?2",
            )?
            .exists(params![id, run_id])?)
    }

    pub(crate) fn save_steer_envelope(
        tx: &Transaction<'_>,
        id: &str,
        message: &QueuedMessage,
    ) -> Result<(), SessionError> {
        let body = encode(message, || format!("steer {} of session {id}", message.id))?;
        tx.prepare_cached(
            "INSERT INTO session_steer_envelopes (session_id, block_id, body) VALUES (?1, ?2, ?3)",
        )?
        .execute(params![id, message.id, body])?;
        Ok(())
    }

    pub(crate) fn delete_steer_envelope(
        tx: &Transaction<'_>,
        id: &str,
        block_id: &str,
    ) -> Result<(), SessionError> {
        tx.prepare_cached(
            "DELETE FROM session_steer_envelopes WHERE session_id = ?1 AND block_id = ?2",
        )?
        .execute(params![id, block_id])?;
        Ok(())
    }

    pub(crate) fn steer_envelopes(
        conn: &Connection,
        id: &str,
    ) -> Result<HashMap<String, QueuedMessage>, SessionError> {
        let mut stmt = conn.prepare_cached(
            "SELECT block_id, body FROM session_steer_envelopes WHERE session_id = ?1",
        )?;
        let rows = stmt.query_map([id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut messages = HashMap::new();
        for row in rows {
            let (block_id, body) = row?;
            let decoded = decode(&body, || format!("steer {block_id} of session {id}"));
            if let Some(message) = crate::recovery::decodable(id, decoded.map(Some))? {
                messages.insert(block_id, message);
            }
        }
        Ok(messages)
    }

    pub(crate) fn uncertain_steers(
        conn: &Connection,
    ) -> Result<Vec<(String, String)>, SessionError> {
        let mut stmt = conn.prepare_cached(
            "SELECT envelope.session_id, envelope.block_id FROM session_steer_envelopes envelope \
             JOIN session_blocks block ON block.session_id = envelope.session_id \
             AND block.block_id = envelope.block_id \
             WHERE json_valid(block.body) \
             AND json_extract(block.body, '$.dispatchedAt') IS NOT NULL \
             AND json_extract(block.body, '$.acceptedAt') IS NULL \
             ORDER BY envelope.session_id, block.ord",
        )?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub(crate) fn discard_dispatched_steer_envelopes(
        tx: &Transaction<'_>,
    ) -> Result<(), SessionError> {
        tx.execute(
            "DELETE FROM session_steer_envelopes WHERE EXISTS \
             (SELECT 1 FROM session_blocks WHERE \
             session_blocks.session_id = session_steer_envelopes.session_id \
             AND session_blocks.block_id = session_steer_envelopes.block_id \
             AND CASE WHEN json_valid(session_blocks.body) \
             THEN json_extract(session_blocks.body, '$.dispatchedAt') END IS NOT NULL)",
            [],
        )?;
        Ok(())
    }
}
