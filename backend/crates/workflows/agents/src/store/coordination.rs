use super::*;
use minicode_protocol::sessions::Coordination;

pub(super) struct DeliveryAuth<'a> {
    pub viewer: &'a str,
    pub app: minicode_protocol::AppId,
    pub watcher_id: &'a str,
    pub target_id: &'a str,
    pub from: &'a str,
    pub to: &'a str,
    pub route: Route,
    pub state: BatchState,
}

impl AgentStore<'_> {
    pub(crate) fn tree_paused(&self, id: &str) -> rusqlite::Result<bool> {
        self.conn.prepare_cached("SELECT 1 FROM sessions WHERE id=?1 AND json_array_length(body,'$.stopHold.pauses')>0")?.exists([id])
    }

    pub(crate) fn confirmed_child_stop(
        &self,
        child: &str,
        parent: &str,
        run: &str,
    ) -> rusqlite::Result<bool> {
        self.conn.prepare_cached(
            "SELECT 1 FROM sessions s JOIN session_blocks t ON s.id=t.session_id AND s.turn_block_id=t.block_id
             WHERE s.id=?1 AND s.turn_state='stopped' AND json_extract(t.body,'$.turn.runId')=?3
             AND json_extract(t.body,'$.turn.stoppedBy.kind')='agent' AND json_extract(t.body,'$.turn.stoppedBy.sessionId')=?2",
        )?.exists(params![child,parent,run])
    }

    pub(crate) fn pending_addressed(&self, recipient: &str) -> rusqlite::Result<Vec<AgentMessage>> {
        let mut query = self.conn.prepare_cached(
            "SELECT delivery_id, messages FROM agent_batches JOIN sessions ON sessions.id=watcher_id
             WHERE watcher_id=?1 AND sessions.app=?2
             AND route IN ('linked','deleted') AND kind IN ('coordination','assignment')
             AND state IN ('pending','claimed') ORDER BY agent_batches.rowid",
        )?;
        let mut rows = query.query([recipient, minicode_protocol::AppId::MINICODE.as_str()])?;
        let mut pending = Vec::new();
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            let raw: String = row.get(1)?;
            if let Some(mut messages) = crate::report_rows::readable(&id, &raw) {
                if let [only] = messages.as_mut_slice() {
                    only.delivery_id.get_or_insert(id);
                }
                pending.extend(
                    messages
                        .into_iter()
                        .filter(|m| m.to == recipient && m.delivery_id.is_some()),
                );
            }
        }
        Ok(pending)
    }

    pub(crate) fn attached_pair(&self, first: &str, second: &str) -> rusqlite::Result<bool> {
        self.conn
            .prepare_cached(
                "SELECT 1 FROM agent_creations c JOIN sessions child ON child.id = c.session_id
             JOIN sessions parent ON parent.id = c.parent_id AND parent.app = child.app
             WHERE c.kind = 'attached' AND child.archived = 0 AND parent.archived = 0
             AND ((child.id = ?1 AND parent.id = ?2) OR (child.id = ?2 AND parent.id = ?1))",
            )?
            .exists(params![first, second])
    }

    pub(crate) fn has_direct_relationship(
        &self,
        viewer: &str,
        peer: &str,
        route: Route,
    ) -> rusqlite::Result<bool> {
        if viewer == peer {
            return self
                .conn
                .prepare_cached("SELECT 1 FROM sessions WHERE id = ?1 AND archived = 0")?
                .exists([viewer]);
        }
        if self.attached_pair(viewer, peer)? {
            return Ok(true);
        }
        if route == Route::Team {
            return Ok(self.same_active_team(viewer, peer)?.is_some());
        }
        if route == Route::Watch {
            let live_same_app = self
                .conn
                .prepare_cached(
                    "SELECT 1 FROM sessions a JOIN sessions b ON b.app = a.app \
                     WHERE a.id = ?1 AND b.id = ?2 AND a.archived = 0 AND b.archived = 0",
                )?
                .exists(params![viewer, peer])?;
            if live_same_app {
                let watched = self
                    .conn
                    .prepare_cached(
                        "SELECT 1 FROM agent_watches \
                         WHERE (watcher_id = ?1 AND session_id = ?2) \
                         OR (watcher_id = ?2 AND session_id = ?1)",
                    )?
                    .exists(params![viewer, peer])?;
                if watched {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    pub(super) fn can_inspect_delivery(&self, auth: &DeliveryAuth<'_>) -> rusqlite::Result<bool> {
        let DeliveryAuth {
            viewer,
            app,
            watcher_id,
            target_id,
            from,
            to,
            route,
            state,
        } = *auth;
        let viewer_live = self
            .conn
            .prepare_cached("SELECT 1 FROM sessions WHERE id = ?1 AND app = ?2 AND archived = 0")?
            .exists(params![viewer, app.as_str()])?;
        if !viewer_live {
            return Ok(false);
        }
        let participant =
            (viewer == from || viewer == to) && (viewer == watcher_id || viewer == target_id);
        if !participant {
            return Ok(false);
        }
        let peer = if viewer == from { to } else { from };
        if self.has_direct_relationship(viewer, peer, route)? {
            return Ok(true);
        }
        if (matches!(state, BatchState::Closed | BatchState::Answered) || route == Route::Deleted)
            && watcher_id == viewer
        {
            let peer_exists = self
                .conn
                .prepare_cached("SELECT 1 FROM sessions WHERE id = ?1")?
                .exists([peer])?;
            return Ok(!peer_exists);
        }
        Ok(false)
    }

    pub(super) fn linked_delivery_ready(
        &self,
        receiver: &str,
        sender: &str,
    ) -> rusqlite::Result<bool> {
        if !self.attached_pair(receiver, sender)? {
            return Ok(false);
        }
        self.recipient_ready(receiver)
    }

    pub(super) fn recipient_ready(&self, receiver: &str) -> rusqlite::Result<bool> {
        self.conn.prepare_cached(
            "SELECT 1 FROM sessions s LEFT JOIN session_blocks t ON t.session_id=s.id AND t.block_id=s.turn_block_id
             WHERE s.id=?1 AND s.archived=0 AND s.needs_input=0 AND s.is_draft=0
             AND (s.turn_state IS NOT 'stopped' OR json_extract(t.body, '$.turn.stoppedBy.kind') IS NOT 'user')",
        )?.exists([receiver])
    }

    pub(crate) fn question_source(
        &self,
        recipient: &str,
        question: &str,
    ) -> rusqlite::Result<Option<(String, Option<String>, Route)>> {
        self.conn
            .prepare_cached(
                "SELECT target_id, json_extract(messages, '$[0].exchangeId'), route \
             FROM agent_batches WHERE delivery_id = ?1 AND watcher_id = ?2
             AND route IN ('linked', 'team') \
             AND json_extract(messages, '$[0].coordination') = 'question'
             AND state NOT IN ('superseded','closed','answered')",
            )?
            .query_row(params![question, recipient], |row| {
                let route: String = row.get(2)?;
                Ok((row.get(0)?, row.get(1)?, Route::parse(&route)))
            })
            .optional()
    }

    pub(crate) fn question_resolved(
        &self,
        recipient: &str,
        question: &str,
    ) -> rusqlite::Result<bool> {
        self.conn.prepare_cached(
            "SELECT 1 FROM agent_batches q WHERE q.delivery_id=?1 AND q.watcher_id=?2
             AND q.route IN ('linked', 'team') AND (q.state IN ('closed','answered','superseded')
             OR EXISTS (SELECT 1 FROM agent_batches a WHERE a.delivery_id='answer:'||q.delivery_id))",
        )?.exists(params![question, recipient])
    }

    pub(crate) fn enqueue_coordination(
        &mut self,
        message: &AgentMessage,
        delivery: &str,
        run: &str,
    ) -> rusqlite::Result<bool> {
        self.insert(ReportBatch {
            delivery_id: delivery,
            watcher: &message.to,
            target: &message.from,
            anchor: Some(run),
            kind: if message.coordination == Some(Coordination::Followup)
                || (message.kind == AgentMessageKind::Task
                    && message.queue_after_turn
                    && message.policy != Some(DeliveryPolicy::Passive))
            {
                BatchKind::Assignment
            } else {
                BatchKind::Coordination
            },
            messages: std::slice::from_ref(message),
            state: BatchState::Pending,
            wake: false,
            route: Route::Linked,
        })
    }

    pub(super) fn close_deleted_questions(&self, member: &str) -> rusqlite::Result<usize> {
        self.conn.prepare_cached(
            "UPDATE agent_batches AS q SET state=CASE WHEN EXISTS (SELECT 1 FROM agent_batches a
                 WHERE a.delivery_id='answer:'||q.delivery_id) THEN 'answered' ELSE 'closed' END,
                 watcher_id=CASE WHEN watcher_id=?1 THEN target_id ELSE watcher_id END, target_id=?1
             WHERE route IN ('linked', 'team') AND (watcher_id=?1 OR target_id=?1) AND kind='coordination'
             AND state NOT IN ('superseded','closed','answered')
             AND json_valid(messages) AND json_extract(messages,'$[0].coordination')='question'",
        )?.execute([member])
    }

    pub(super) fn retain_findings(&self, member: &str, watcher: &str) -> rusqlite::Result<usize> {
        self.conn.prepare_cached(
            "UPDATE agent_batches SET route='deleted', policy='passive',
                 messages=json_set(messages,'$[0].historical',json('true'),'$[0].policy','passive')
             WHERE watcher_id=?1 AND target_id=?2 AND route='linked' AND kind='coordination'
             AND state IN ('pending','claimed','accepted') AND json_valid(messages) AND json_extract(messages,'$[0].coordination')='finding'",
        )?.execute(params![watcher,member])
    }
}
