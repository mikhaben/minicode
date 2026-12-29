use super::*;
use minicode_protocol::sessions::{Session, UserBlock};
use minicode_transcript::agent_app::is_waiting_batch_text;
use minicode_transcript::turns::since_reset;

fn accepted(user: &UserBlock) -> bool {
    user.accepted_at.is_some()
        || user
            .turn
            .as_ref()
            .is_some_and(|turn| turn.accepted_at.is_some())
}

fn latest(session: &Session) -> Option<(&UserBlock, &str)> {
    for block in since_reset(&session.blocks).iter().rev() {
        let Block::User(user) = &**block else {
            continue;
        };
        if user.draft {
            continue;
        }
        if user.actor.as_deref().is_some_and(Actor::is_user)
            && (user.turn.is_some() || accepted(user))
        {
            return None;
        }
        if accepted(user) && !user.agent_messages.is_empty() {
            if !is_waiting_batch_text(&user.text) {
                return None;
            }
            let key = user
                .agent_messages
                .iter()
                .find_map(|m| m.delivery_id.as_deref())?;
            return Some((user, key));
        }
    }
    None
}

impl AgentStore<'_> {
    pub(super) fn track_waiting_batch(&mut self, saved: &HostSession) -> rusqlite::Result<bool> {
        if saved.app != minicode_protocol::AppId::MINICODE || saved.archived {
            return Ok(false);
        }
        let id = &saved.session.id;
        let waiting = latest(&saved.session);
        let cleared = self.conn.prepare_cached("UPDATE agent_batches SET state='superseded' WHERE watcher_id=?1 AND delivery_id GLOB 'close:*' AND state IN ('held','pending') AND anchor_id IS NOT ?2")?.execute(params![id,waiting.map(|(user,_)|&user.id)])? > 0;
        let Some((user, key)) = waiting else {
            return Ok(cleared);
        };
        let delivery = format!("close:{key}");
        if self.exists(&delivery)? {
            if self
                .conn
                .prepare_cached(
                    "SELECT 1 FROM agent_batches WHERE delivery_id=?1 AND state='accepted'",
                )?
                .exists([&delivery])?
                && !SessionStore::delivers_report(self.conn, id, &delivery)
                    .map_err(engine_failed)?
                && self.close_state(id, &delivery)? == BatchState::Held
            {
                return self.set_one(&delivery, BatchState::Held);
            }
            return Ok(cleared);
        }
        let message = AgentMessage {
            version:1,
            kind:AgentMessageKind::Notice,
            from:id.clone(),
            to:id.clone(),
            delivery_id:Some(delivery.clone()),
            policy:Some(DeliveryPolicy::Wake),
            origin:Some(Actor::daemon()),
            body:"The remaining reports in this batch were withdrawn. No more reports are coming in this batch.".into(),
            ..Default::default()
        };
        self.insert(ReportBatch {
            delivery_id: &delivery,
            watcher: id,
            target: id,
            anchor: Some(&user.id),
            kind: BatchKind::Notice,
            messages: &[message],
            state: BatchState::Held,
            wake: false,
            route: Route::Native,
        })
    }

    fn close_state(&self, id: &str, delivery: &str) -> rusqlite::Result<BatchState> {
        if self.conn.prepare_cached("SELECT 1 FROM agent_batches WHERE watcher_id=?1 AND state IN ('pending','claimed') AND route='watch' AND policy='wake' AND delivery_id!=?2 LIMIT 1")?.exists(params![id,delivery])? {
            return Ok(BatchState::Held);
        }
        let Some(saved) = SessionStore::find(self.conn, id).map_err(engine_failed)? else {
            return Ok(BatchState::Superseded);
        };
        let session = &saved.session;
        let Some((part, key)) = latest(session) else {
            return Ok(BatchState::Superseded);
        };
        if delivery.strip_prefix("close:") != Some(key) || saved.archived {
            return Ok(BatchState::Superseded);
        }
        for batch in self.batches_for_watcher(id, &[BatchState::Pending, BatchState::Claimed])? {
            if batch.delivery_id != delivery
                && !batch.passive
                && batch.kind != BatchKind::Assignment
                && self.routes(&batch)?
            {
                return Ok(BatchState::Held);
            }
        }
        let wakes = |messages: &[AgentMessage]| -> rusqlite::Result<bool> {
            for message in messages {
                if message
                    .delivery_id
                    .as_deref()
                    .is_some_and(|other| other != delivery)
                    && message.kind != AgentMessageKind::Task
                    && message.policy != Some(DeliveryPolicy::Passive)
                    && self.report_still_deliverable(id, message)?
                {
                    return Ok(true);
                }
            }
            Ok(false)
        };
        for entry in &session.queued_messages {
            if wakes(&entry.agent_messages)? {
                return Ok(BatchState::Held);
            }
        }
        for block in session
            .blocks
            .iter()
            .rev()
            .take_while(|block| block.id() != part.id)
        {
            if let Block::User(user) = &**block
                && wakes(&user.agent_messages)?
            {
                return Ok(BatchState::Held);
            }
        }
        Ok(BatchState::Pending)
    }

    pub(crate) fn close_due(&self, id: &str, delivery: &str) -> rusqlite::Result<bool> {
        Ok(self.close_state(id, delivery)? == BatchState::Pending)
    }

    pub(super) fn reconcile_closes(&mut self) -> rusqlite::Result<bool> {
        let open = self.conn.prepare_cached("SELECT watcher_id,delivery_id,state FROM agent_batches WHERE delivery_id GLOB 'close:*' AND state IN ('held','pending')")?
            .query_map([],|row|Ok((row.get::<_,String>(0)?,row.get::<_,String>(1)?,row.get::<_,String>(2)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut changed = false;
        for (id, delivery, state) in open {
            let next = self.close_state(&id, &delivery)?;
            if next.as_str() != state {
                changed |= self.set_one(&delivery, next)?;
            }
        }
        Ok(changed)
    }
}
