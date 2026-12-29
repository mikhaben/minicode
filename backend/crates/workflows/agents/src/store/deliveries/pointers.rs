use super::*;

impl AgentStore<'_> {
    pub(crate) fn pointer_current(&self, recipient: &str, pointer: &str) -> rusqlite::Result<bool> {
        self.conn
            .prepare_cached(
                "SELECT 1 FROM agent_batches WHERE watcher_id=?1 AND delivery_id=?2
             AND route='native' AND state IN ('pending','claimed','accepted')",
            )?
            .exists(params![recipient, pointer])
    }

    pub(super) fn retire_pointer(&self, recipient: &str, pointer: &str) -> rusqlite::Result<bool> {
        let reservation = self
            .conn
            .prepare_cached(
                "SELECT state,json_extract(messages,'$[0].contextRunId') FROM agent_batches
             WHERE watcher_id=?1 AND delivery_id=?2 AND route='native'",
            )?
            .query_row(params![recipient, pointer], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
            })
            .optional()?;
        let Some((state, run)) = reservation else {
            return Ok(false);
        };
        let dispatched=match BatchState::parse(&state) {
            BatchState::Uncertain=>true,
            BatchState::Claimed if run.is_some()=>self.conn.prepare_cached(
                "SELECT 1 FROM session_blocks WHERE session_id=?1
                 AND json_extract(body,'$.turn.runId')=?2 AND json_extract(body,'$.turn.dispatchedAt') IS NOT NULL"
            )?.exists(params![recipient,run])?,
            BatchState::Accepted=>self.pointer_dispatched(recipient,pointer)?,
            _=>false,
        };
        if !dispatched {
            self.conn.prepare_cached(
                "DELETE FROM agent_batches WHERE watcher_id=?1 AND delivery_id=?2 AND route='native'"
            )?.execute(params![recipient,pointer])?;
        }
        Ok(dispatched)
    }

    fn pointer_dispatched(&self, recipient: &str, pointer: &str) -> rusqlite::Result<bool> {
        self.conn.prepare_cached(
            "SELECT 1 FROM sessions s, json_each(s.body,'$.queuedDeliveries') d,
                 json_each(s.body,'$.session.queuedMessages') q, json_each(q.value,'$.agentMessages') m
             WHERE s.id=?1 AND json_extract(q.value,'$.id')=json_extract(d.value,'$.queueId')
                 AND json_extract(d.value,'$.phase') IN ('writing','sent','queued','stopping','uncertain')
                 AND json_extract(m.value,'$.deliveryId')=?2
             UNION ALL
             SELECT 1 FROM session_blocks b, json_each(b.body,'$.agentMessages') m
             WHERE b.session_id=?1 AND json_extract(b.body,'$.role')='user'
                 AND COALESCE(json_extract(b.body,'$.dispatchedAt'),json_extract(b.body,'$.turn.dispatchedAt'),
                              json_extract(b.body,'$.acceptedAt'),json_extract(b.body,'$.turn.acceptedAt')) IS NOT NULL
                 AND json_extract(m.value,'$.deliveryId')=?2 LIMIT 1"
        )?.exists(params![recipient,pointer])
    }
}
