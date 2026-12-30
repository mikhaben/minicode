use super::*;

impl<'t> AgentStore<'t> {
    pub(super) fn enqueue_outcome(
        &mut self,
        id: &str,
        outcome: &Outcome,
        anchor: &str,
        wake: bool,
    ) -> Result<bool, rusqlite::Error> {
        let base = outcome.message.delivery_id.clone().unwrap_or_default();
        let mut changed = false;
        for watch in self.watches_of(id)? {
            if watch.skip_anchor.as_deref() == Some(anchor) {
                continue;
            }
            let delivery_id = format!("{base}:{}", watch.watcher_id);
            if self.exists(&delivery_id)? {
                continue;
            }
            let mut sent = outcome.addressed(&watch.watcher_id);
            if minicode_sessions::agents::reports::self_stop(&sent)
                && SessionStore::app(self.conn, id).map_err(engine_failed)?
                    == Some(minicode_protocol::AppId::MINICODE)
            {
                sent.policy = Some(DeliveryPolicy::Passive);
            }
            let passive = sent.policy == Some(DeliveryPolicy::Passive);
            let state = if !passive && (wake || !self.subtree_settled(id)?) {
                BatchState::Held
            } else {
                BatchState::Pending
            };
            let mut messages = match &outcome.exchange {
                Some(exchange) => self.fold_notices(id, &watch.watcher_id, exchange)?,
                None => Vec::new(),
            };
            sent.delivery_id = Some(delivery_id.clone());
            messages.push(sent);
            changed |= self.insert(ReportBatch {
                delivery_id: &delivery_id,
                watcher: &watch.watcher_id,
                target: id,
                anchor: Some(anchor),
                kind: BatchKind::Outcome,
                messages: &messages,
                state,
                wake: wake && !passive,
                route: Route::Watch,
            })?;
        }
        changed |= self.reevaluate()?;
        Ok(changed)
    }

    pub(super) fn enqueue_attention(
        &mut self,
        id: &str,
        attention: &Outcome,
    ) -> Result<bool, rusqlite::Error> {
        let base = attention.message.delivery_id.clone().unwrap_or_default();
        let mut changed = false;
        for watch in self.watches_of(id)? {
            let delivery_id = format!("{base}:{}", watch.watcher_id);
            let mut sent = attention.addressed(&watch.watcher_id);
            sent.delivery_id = Some(delivery_id.clone());
            changed |= self.insert(ReportBatch {
                delivery_id: &delivery_id,
                watcher: &watch.watcher_id,
                target: id,
                anchor: None,
                kind: BatchKind::Attention,
                messages: &[sent],
                state: BatchState::Pending,
                wake: false,
                route: Route::Watch,
            })?;
        }
        changed |= self.reevaluate()?;
        Ok(changed)
    }

    pub(super) fn fold_notices(
        &mut self,
        id: &str,
        watcher: &str,
        exchange: &str,
    ) -> Result<Vec<AgentMessage>, rusqlite::Error> {
        let mut folded = Vec::new();
        for batch in self.batches_for_target(id, &[BatchState::Held, BatchState::Pending])? {
            let message = batch
                .report()
                .filter(|message| message.kind == AgentMessageKind::Notice);
            if batch.kind != BatchKind::Notice
                || batch.watcher_id != watcher
                || batch.anchor_id.as_deref() != Some(exchange)
            {
                continue;
            }
            let Some(message) = message.cloned() else {
                continue;
            };
            self.set_one(&batch.delivery_id, BatchState::Superseded)?;
            folded.push(message);
        }
        Ok(folded)
    }

    pub(super) fn exists(&self, delivery_id: &str) -> Result<bool, rusqlite::Error> {
        self.conn
            .prepare_cached("SELECT 1 FROM agent_batches WHERE delivery_id = ?1")?
            .exists([delivery_id])
    }

    pub(super) fn insert(&mut self, batch: ReportBatch<'_>) -> Result<bool, rusqlite::Error> {
        let ReportBatch {
            delivery_id,
            watcher,
            target,
            anchor,
            kind,
            messages,
            state,
            wake,
            route,
        } = batch;
        let policy = match messages.last().and_then(|message| message.policy) {
            Some(DeliveryPolicy::Passive) => "passive",
            _ => "wake",
        };
        let messages = serde_json::to_string(messages)
            .map_err(|error| decode_failed(format!("report {delivery_id}"), error))?;
        Ok(self
            .conn
            .prepare_cached(concat!(
                "INSERT OR IGNORE INTO agent_batches (delivery_id, watcher_id, target_id, \
                 anchor_id, kind, messages, state, wake, policy, route, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ",
                now_ms!(),
                ", ",
                now_ms!(),
                ")"
            ))?
            .execute(params![
                delivery_id,
                watcher,
                target,
                anchor,
                kind.as_str(),
                messages,
                state.as_str(),
                wake,
                policy,
                route.as_str()
            ])?
            > 0)
    }

    pub(crate) fn action_committed(
        &mut self,
        fact: &ActionFact,
    ) -> Result<Vec<NoticeChange>, rusqlite::Error> {
        let mut notices = Vec::new();
        if !fact.actor.is_user() {
            return Ok(notices);
        }
        let id = fact.subject.as_str();
        let notice = |to: &str, action: AgentAction, body: String| AgentMessage {
            version: 1,
            kind: AgentMessageKind::Notice,
            from: id.to_owned(),
            to: to.to_owned(),
            body,
            origin: Some(fact.actor.clone()),
            policy: Some(DeliveryPolicy::Passive),
            action: Some(action),
            ..AgentMessage::default()
        };
        match &fact.action {
            ActionDetail::Configure { changes, boundary } => {
                for watch in self.watches_of(id)? {
                    for change in changes {
                        self.configured(fact, &watch.watcher_id, change, boundary, &mut notices)?;
                    }
                }
                return Ok(notices);
            }
            ActionDetail::Discard { messages, .. } | ActionDetail::Edited { messages } => {
                if matches!(fact.action, ActionDetail::Discard { .. }) {
                    self.mark_discarded(messages)?;
                }
                for message in messages {
                    let sender = message.from.as_str();
                    if sender == id || !self.can_deliver(sender, id)? {
                        continue;
                    }
                    let request = message.request_id.as_deref();
                    let body = match &fact.action {
                        ActionDetail::Discard { uncertain, .. } => {
                            discard_notice(id, request, *uncertain)
                        }
                        _ => edited_notice(id, request),
                    };
                    let mut sent = notice(sender, AgentAction::Discard, body);
                    sent.request_id.clone_from(&message.request_id);
                    sent.generation = message.generation;
                    sent.exchange_id.clone_from(&message.exchange_id);
                    notices.extend(self.notify(fact, sender, None, sent, Route::Watch)?);
                }
                return Ok(notices);
            }
            _ => {}
        }
        let (anchor, action, body) = match &fact.action {
            ActionDetail::Message {
                text,
                exchange_id,
                steered,
            } => (
                Some(exchange_id.as_str()),
                AgentAction::Message,
                message_notice(id, text, *steered),
            ),
            ActionDetail::Archive { archived, affected } => (
                None,
                if *archived {
                    AgentAction::Archive
                } else {
                    AgentAction::Unarchive
                },
                archive_notice(id, *archived, *affected),
            ),
            ActionDetail::Resume { exchange_id } => (
                Some(exchange_id.as_str()),
                AgentAction::Resume,
                format!("The user resumed session {id}'s stopped turn."),
            ),
            ActionDetail::Reset => (
                None,
                AgentAction::Reset,
                format!(
                    "The user reset session {id}'s conversation; its next turn starts without \
                     what came before."
                ),
            ),
            ActionDetail::NativeMessage { agent_id, name } => {
                let body = format!("The user sent a message to your subagent {name} ({agent_id}).");
                let sent = AgentMessage {
                    action: None,
                    ..notice(id, AgentAction::Unknown, body)
                };
                notices.extend(self.notify(fact, id, None, sent, Route::Native)?);
                return Ok(notices);
            }
            ActionDetail::NativeStop { agent_id, name } => {
                let sent = AgentMessage {
                    status: Some(AgentMessageStatus::Stopped),
                    stopped_by: Some(fact.actor.clone()),
                    action: None,
                    ..notice(id, AgentAction::Unknown, native_stop_notice(name, agent_id))
                };
                notices.extend(self.notify(fact, id, None, sent, Route::Native)?);
                return Ok(notices);
            }
            ActionDetail::Configure { .. }
            | ActionDetail::Discard { .. }
            | ActionDetail::Edited { .. } => return Ok(notices),
        };
        for watch in self.watches_of(id)? {
            let mut sent = notice(&watch.watcher_id, action, body.clone());
            if let ActionDetail::Archive { affected, .. } = &fact.action {
                sent.affected = Some(*affected);
            }
            notices.extend(self.notify(fact, &watch.watcher_id, anchor, sent, Route::Watch)?);
        }
        Ok(notices)
    }

    pub(super) fn notify(
        &mut self,
        fact: &ActionFact,
        watcher: &str,
        anchor: Option<&str>,
        mut message: AgentMessage,
        route: Route,
    ) -> Result<Option<NoticeChange>, rusqlite::Error> {
        let action = match route {
            Route::Native if matches!(fact.action, ActionDetail::NativeMessage { .. }) => {
                "native_message"
            }
            Route::Native => "native_stop",
            Route::Watch | Route::Deleted | Route::Linked | Route::Team | Route::Remote => {
                message.action.map_or("unknown", action_name)
            }
        };
        let delivery_id = format!(
            "{}:notice:{}:{action}:{watcher}",
            fact.subject, fact.operation
        );
        message.delivery_id = Some(delivery_id.clone());
        let notice = NoticeChange {
            delivery_id: delivery_id.clone(),
            watcher: watcher.to_owned(),
            subject: fact.subject.clone(),
            action: message.action.unwrap_or(AgentAction::Unknown),
            withdrawn: false,
        };
        let written = self.insert(ReportBatch {
            delivery_id: &delivery_id,
            watcher,
            target: &fact.subject,
            anchor,
            kind: BatchKind::Notice,
            messages: &[message],
            state: BatchState::Pending,
            wake: false,
            route,
        })?;
        Ok(written.then_some(notice))
    }

    pub(super) fn configured(
        &mut self,
        fact: &ActionFact,
        watcher: &str,
        change: &SettingChange,
        boundary: &Option<String>,
        changes: &mut Vec<NoticeChange>,
    ) -> Result<(), rusqlite::Error> {
        let id = fact.subject.as_str();
        let setting = setting_name(change);
        let delivery_id = format!(
            "{id}:notice:{}:configure:{setting}:{watcher}",
            fact.operation
        );
        if self.exists(&delivery_id)? {
            return Ok(());
        }
        let notice = |delivery_id: &str, withdrawn: bool| NoticeChange {
            delivery_id: delivery_id.to_owned(),
            watcher: watcher.to_owned(),
            subject: id.to_owned(),
            action: AgentAction::Configure,
            withdrawn,
        };
        let anchor = format!(
            "configure:{}:{setting}",
            boundary.as_deref().unwrap_or_default()
        );
        let mut from = change.from.clone();
        for batch in self.batches_for_target(id, &[BatchState::Pending])? {
            if batch.kind != BatchKind::Notice
                || batch.watcher_id != watcher
                || batch.anchor_id.as_deref() != Some(anchor.as_str())
            {
                continue;
            }
            if let Some(earlier) = batch.report().and_then(|message| message.change.as_ref()) {
                from.clone_from(&earlier.from);
            }
            if self.set_one(&batch.delivery_id, BatchState::Superseded)? {
                changes.push(notice(&batch.delivery_id, true));
            }
        }
        if from == change.to {
            return Ok(());
        }
        let net = SettingChange {
            from,
            ..change.clone()
        };
        let message = AgentMessage {
            version: 1,
            kind: AgentMessageKind::Notice,
            from: id.to_owned(),
            to: watcher.to_owned(),
            delivery_id: Some(delivery_id.clone()),
            body: configure_notice(id, &setting, &net),
            origin: Some(fact.actor.clone()),
            policy: Some(DeliveryPolicy::Passive),
            action: Some(AgentAction::Configure),
            change: Some(net),
            ..AgentMessage::default()
        };
        if self.insert(ReportBatch {
            delivery_id: &delivery_id,
            watcher,
            target: id,
            anchor: Some(&anchor),
            kind: BatchKind::Notice,
            messages: &[message],
            state: BatchState::Pending,
            wake: false,
            route: Route::Watch,
        })? {
            changes.push(notice(&delivery_id, false));
        }
        Ok(())
    }
}
