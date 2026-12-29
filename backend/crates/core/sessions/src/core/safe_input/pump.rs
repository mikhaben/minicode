use super::*;

impl SessionCore {
    pub(in crate::core) async fn begin_safe_input(
        &mut self,
        session_id: &str,
        queue_id: &str,
        block_id: Option<String>,
    ) {
        let explicit = block_id.is_some();
        if !self.safe_allowed(session_id, explicit).await {
            return;
        }
        let Some(run_id) = self.running(session_id).map(|r| r.id.clone()) else {
            return;
        };
        let Ok(mut deliveries) = self.deliveries(session_id).await else {
            return;
        };
        if deliveries
            .iter()
            .any(|d| d.queue_id == queue_id || (!explicit && d.phase == Phase::Uncertain))
        {
            return;
        }
        deliveries.push(Delivery {
            queue_id: queue_id.into(),
            id: Uuid::new_v4().to_string(),
            block_id: block_id.unwrap_or_else(|| queue::drain_command_id(session_id, queue_id).0),
            process: None,
            run_id,
            explicit,
            phase: Phase::Waiting,
        });
        if self.save_deliveries(session_id, deliveries).await.is_ok() {
            self.pump_safe_input(session_id).await;
        }
    }

    pub(in crate::core) async fn pump_safe_input(&mut self, session_id: &str) {
        let Ok(mut deliveries) = self.deliveries(session_id).await else {
            return;
        };
        if deliveries
            .iter()
            .any(|d| matches!(d.phase, Phase::Preparing | Phase::Writing | Phase::Sent))
        {
            return;
        }
        let reports_held = self.report_handoff_held(session_id);
        let queued = self
            .state
            .sessions
            .get(session_id)
            .map(|state| &state.value.session.queued_messages);
        let Some(index) = deliveries.iter().position(|d| {
            d.phase == Phase::Waiting
                && !(reports_held
                    && queued.is_some_and(|queue| {
                        queue.iter().any(|message| {
                            message.id == d.queue_id
                                && super::super::report_dispatch::has_report(
                                    &message.agent_messages,
                                )
                        })
                    }))
        }) else {
            return;
        };
        let delivery = deliveries[index].clone();
        if !delivery.explicit && deliveries.iter().any(|d| d.phase == Phase::Uncertain) {
            return;
        }
        if !self.safe_allowed(session_id, delivery.explicit).await {
            deliveries.remove(index);
            let _ = self.save_deliveries(session_id, deliveries).await;
            return;
        }
        if !self.running(session_id).is_some_and(|r| r.accepted) {
            return;
        }
        if !self.state.native_safe_ready.contains(session_id)
            && !self.state.sessions.get(session_id).is_some_and(|state| {
                self.state
                    .retained_steers
                    .contains(&state.value.session.harness)
            })
        {
            return;
        }
        let Some((process, _)) = self.open_process(session_id) else {
            return;
        };
        let Some(message) = self
            .state
            .sessions
            .get(session_id)
            .and_then(|s| {
                s.value
                    .session
                    .queued_messages
                    .iter()
                    .find(|m| m.id == delivery.queue_id)
            })
            .cloned()
        else {
            return;
        };
        let message = match self.refresh_queue_report(session_id, message).await {
            Ok(Some(updated)) => updated,
            Ok(None) => {
                Box::pin(self.drain_safe_inputs(session_id)).await;
                return;
            }
            Err(error) => {
                self.save_failed(session_id, &error);
                return;
            }
        };
        let raw = self.state.sessions.get(session_id).is_some_and(|state| {
            super::super::intents::raw_command(&self.state, &state.value.session, &message.text)
        });
        let text = if raw {
            message.text.clone()
        } else {
            compose_note_message(message.note_card.as_ref(), &message.text)
        };
        deliveries[index].phase = Phase::Preparing;
        deliveries[index].process = Some(process);
        if self.save_deliveries(session_id, deliveries).await.is_err() {
            return;
        }
        let preparer = self.preparer.clone();
        let context = self.prompt_context(session_id);
        let outbox = self.outbox.clone();
        let session_id = session_id.to_owned();
        tokio::spawn(async move {
            let prepared = match (preparer, context) {
                (Some(preparer), Some(context)) => {
                    preparer
                        .prepare(
                            &minicode_kernel::SessionId(session_id.clone()),
                            &text,
                            &context,
                        )
                        .await
                }
                _ => Ok(text),
            };
            let _ = outbox
                .send(CoreMsg::SafeInputPrepared {
                    session_id,
                    id: delivery.id,
                    prepared,
                })
                .await;
        });
    }

    pub(in crate::core) async fn safe_input_prepared(
        &mut self,
        session_id: &str,
        id: &str,
        prepared: Result<String, BackendError>,
    ) {
        let Ok(mut deliveries) = self.deliveries(session_id).await else {
            return;
        };
        let Some(index) = deliveries
            .iter()
            .position(|d| d.id == id && d.phase == Phase::Preparing)
        else {
            return;
        };
        let delivery = deliveries[index].clone();
        let current = self
            .running(session_id)
            .is_some_and(|r| r.id == delivery.run_id);
        let open = self
            .open_process(session_id)
            .filter(|(process, _)| Some(*process) == delivery.process);
        let text = match prepared {
            Ok(text) => text,
            Err(error) => {
                self.safe_input_written(
                    session_id,
                    id,
                    InputWrite::Refused {
                        reason: error.message,
                    },
                )
                .await;
                return;
            }
        };
        if !current || open.is_none() || !self.safe_allowed(session_id, delivery.explicit).await {
            deliveries.remove(index);
            let _ = self.save_deliveries(session_id, deliveries).await;
            return;
        }
        let Some(message) = self
            .state
            .sessions
            .get(session_id)
            .and_then(|s| {
                s.value
                    .session
                    .queued_messages
                    .iter()
                    .find(|m| m.id == delivery.queue_id)
            })
            .cloned()
        else {
            return;
        };
        let prior = message.text.clone();
        if super::super::report_dispatch::has_report(&message.agent_messages)
            && self.report_handoff_held(session_id)
        {
            deliveries[index].phase = Phase::Waiting;
            deliveries[index].process = None;
            if self.save_deliveries(session_id, deliveries).await.is_ok() {
                Box::pin(self.pump_safe_input(session_id)).await;
            }
            return;
        }
        let message = match self.refresh_queue_report(session_id, message).await {
            Ok(Some(updated)) => updated,
            Ok(None) => {
                Box::pin(self.drain_safe_inputs(session_id)).await;
                return;
            }
            Err(error) => {
                self.save_failed(session_id, &error);
                return;
            }
        };
        if prior != message.text {
            deliveries[index].phase = Phase::Waiting;
            if self.save_deliveries(session_id, deliveries).await.is_ok() {
                Box::pin(self.pump_safe_input(session_id)).await;
            }
            return;
        }
        if self.defer_report_input(session_id, &message).await {
            return;
        }
        let attachments = match decide::turn_attachments(&self.state.uploads, &message.attachments)
        {
            Ok(attachments) => attachments,
            Err(_) => {
                deliveries.remove(index);
                let _ = self.save_deliveries(session_id, deliveries).await;
                let decision = queue::drain_refused(&self.state, session_id);
                let _ = self.apply(session_id, decision).await;
                return;
            }
        };
        deliveries[index].phase = Phase::Writing;
        if self.save_deliveries(session_id, deliveries).await.is_err() {
            return;
        }
        let Some((_, harness)) = open else {
            return;
        };
        if let Some(process) = delivery.process {
            self.idle_input_sent(session_id, id, process);
            if !message.agent_messages.is_empty() {
                self.report_writes
                    .insert(id.to_owned(), (session_id.to_owned(), process));
            }
        }
        let outbox = self.outbox.clone();
        let session_id = session_id.to_owned();
        let id = id.to_owned();
        crate::run::safe_input(
            harness,
            id,
            SteerInput { text, attachments },
            session_id,
            outbox,
        );
    }

    pub(in crate::core) async fn safe_input_written(
        &mut self,
        session_id: &str,
        id: &str,
        outcome: InputWrite,
    ) {
        self.reports_dirty = true;
        let written = self.report_writes.remove(id);
        let Ok(mut deliveries) = self.deliveries(session_id).await else {
            return;
        };
        if let Some(index) = deliveries.iter().position(|d| d.id == id) {
            let mut outcome = outcome;
            if matches!(
                outcome,
                InputWrite::BoundaryClosed | InputWrite::Refused { .. }
            ) && self.agents.is_some()
                && self.load(session_id).await.is_ok()
                && let Some(message) =
                    reports::report_row(&self.state.sessions[session_id].value, &deliveries[index])
                        .cloned()
            {
                if self.tree_paused(session_id) {
                    if matches!(outcome, InputWrite::BoundaryClosed)
                        && let Some(run) = self.running_mut(session_id)
                        && run.id == deliveries[index].run_id
                    {
                        run.safe_input_closed = true;
                    }
                    if let Some(process) = deliveries[index].process {
                        self.idle_input_resolved(session_id, id, process);
                    }
                    self.return_report_input(session_id, &message).await;
                    super::super::boxed(|| self.drain(session_id)).await;
                    return;
                }
                outcome = InputWrite::BoundaryClosed;
            }
            match outcome {
                InputWrite::Written => {
                    if deliveries[index].phase == Phase::Writing {
                        deliveries[index].phase = Phase::Sent;
                    }
                }
                InputWrite::BoundaryClosed => {
                    if let Some(process) = deliveries[index].process {
                        self.idle_input_resolved(session_id, id, process);
                    }
                    let was_uncertain = deliveries[index].phase == Phase::Uncertain;
                    let missed = deliveries.remove(index);
                    let same_run = self
                        .running(session_id)
                        .is_some_and(|run| run.id == missed.run_id);
                    let mut dropped_queue_ids = vec![missed.queue_id.clone()];
                    if same_run {
                        if let Some(run) = self.running_mut(session_id) {
                            run.safe_input_closed = true;
                        }
                        deliveries.retain(|delivery| {
                            let drop_waiting = delivery.run_id == missed.run_id
                                && matches!(delivery.phase, Phase::Waiting | Phase::Preparing);
                            if drop_waiting {
                                dropped_queue_ids.push(delivery.queue_id.clone());
                            }
                            !drop_waiting
                        });
                    }
                    let any_uncertain = deliveries.iter().any(|d| d.phase == Phase::Uncertain);
                    if was_uncertain {
                        let _ = self.load(session_id).await;
                        let changed = self
                            .uncertainty_resolved(session_id, &missed.id, any_uncertain)
                            .0;
                        if self.save_deliveries(session_id, deliveries).await.is_err() {
                            return;
                        }
                        if changed
                            && self
                                .state
                                .sessions
                                .get(session_id)
                                .is_some_and(|state| !state.pending.is_empty())
                        {
                            let _ = self.apply(session_id, decide::saves_now()).await;
                        }
                    } else if self.save_deliveries(session_id, deliveries).await.is_err() {
                        return;
                    }
                    self.safe_input_boundary_closed(session_id, &dropped_queue_ids, same_run)
                        .await;
                    return;
                }
                InputWrite::Refused { reason } => {
                    if let Some(process) = deliveries[index].process {
                        self.idle_input_resolved(session_id, id, process);
                    }
                    let stopping = deliveries[index].phase == Phase::Stopping;
                    let refused = deliveries.remove(index);
                    if self.save_deliveries(session_id, deliveries).await.is_ok()
                        && !stopping
                        && !self.running(session_id).is_some_and(|run| run.cancelled)
                    {
                        self.safe_input_refused(session_id, &refused.queue_id, &reason)
                            .await;
                    }
                    return;
                }
                InputWrite::Unknown { .. } => {
                    self.safe_inputs_lost(session_id).await;
                    return;
                }
            }
            if self.save_deliveries(session_id, deliveries).await.is_err() {
                return;
            }
        } else if matches!(
            outcome,
            InputWrite::BoundaryClosed | InputWrite::Refused { .. }
        ) {
            if let Some((_, process)) = written {
                self.late_report(session_id, process, id, false).await;
            }
            return;
        }
        self.pump_safe_input(session_id).await;
        super::super::boxed(|| self.drain_safe_inputs(session_id)).await;
    }

    pub(in crate::core) async fn safe_input_lifecycle(
        &mut self,
        session_id: &str,
        process: u64,
        id: &str,
        lifecycle: &str,
    ) {
        self.reports_dirty = true;
        let Ok(mut deliveries) = self.deliveries(session_id).await else {
            return;
        };
        let Some(index) = deliveries.iter().position(|d| {
            d.id == id
                && d.process == Some(process)
                && (matches!(
                    d.phase,
                    Phase::Writing | Phase::Sent | Phase::Queued | Phase::Stopping
                ) || (d.phase == Phase::Uncertain
                    && matches!(lifecycle, "started" | "declined" | "refused")))
        }) else {
            if matches!(lifecycle, "started" | "declined" | "refused") {
                self.late_report(session_id, process, id, lifecycle == "started")
                    .await;
            }
            return;
        };
        match lifecycle {
            "declined" => {
                self.safe_input_written(session_id, id, InputWrite::BoundaryClosed)
                    .await;
            }
            "queued" | "admitted" => {
                if deliveries[index].phase != Phase::Stopping {
                    deliveries[index].phase = Phase::Queued;
                }
                let _ = self.save_deliveries(session_id, deliveries).await;
            }
            "started" => {
                if self.load(session_id).await.is_err() {
                    return;
                }
                let was_uncertain = deliveries[index].phase == Phase::Uncertain;
                let any_other_uncertain = deliveries
                    .iter()
                    .enumerate()
                    .any(|(at, delivery)| at != index && delivery.phase == Phase::Uncertain);
                let now = self.clock.now_ms();
                let fact = {
                    let Some(state) = self.state.sessions.get_mut(session_id) else {
                        return;
                    };
                    let fact = (!deliveries[index].explicit)
                        .then(|| queued_user_steer(&state.value.session, &deliveries[index]))
                        .flatten();
                    state
                        .pending
                        .merge(consumed(&mut state.value, &deliveries[index], now));
                    fact
                };
                let lifted = was_uncertain
                    && self
                        .uncertainty_resolved(session_id, id, any_other_uncertain)
                        .1;
                match (fact, self.agents.clone()) {
                    (Some(fact), Some(agents)) => {
                        let Some(state) = self.state.sessions.get_mut(session_id) else {
                            return;
                        };
                        let mut changed = state.pending.clone();
                        changed.fields = true;
                        let also: effects::AlsoWrite =
                            Box::new(move |tx| Ok(agents.action_committed(tx, &fact)?));
                        let saved = Box::pin(effects::persist_with(
                            &self.store,
                            state,
                            &changed,
                            now,
                            &self.agents,
                            also,
                        ))
                        .await;
                        match saved {
                            Ok(notices) => {
                                effects::publish(&self.events, state);
                                super::super::agents::noticed(&notices);
                            }
                            Err(error) => self.save_failed(session_id, &error),
                        }
                    }
                    _ => {
                        let delivered = decide::delivered(deliveries[index].queue_id.clone());
                        let _ = self.apply(session_id, delivered).await;
                    }
                }
                self.reports_dirty = true;
                if lifted
                    && self.running(session_id).is_none()
                    && self
                        .state
                        .sessions
                        .get(session_id)
                        .is_some_and(|state| state.value.status == SessionStatus::Idle)
                {
                    super::super::boxed(|| self.drain(session_id)).await;
                }
            }
            "refused" => {
                self.safe_input_written(
                    session_id,
                    id,
                    InputWrite::Refused {
                        reason: "the native receive policy refused the input".into(),
                    },
                )
                .await;
            }
            "cancelled"
                if deliveries[index].phase == Phase::Stopping
                    || self.running(session_id).is_some_and(|r| r.cancelled) =>
            {
                if self
                    .state
                    .sessions
                    .get(session_id)
                    .is_some_and(|state| reports::report(&state.value, &deliveries[index]))
                {
                    self.safe_input_written(session_id, id, InputWrite::BoundaryClosed)
                        .await;
                    return;
                }
                deliveries.remove(index);
                if self.save_deliveries(session_id, deliveries).await.is_ok() {
                    super::super::boxed(|| self.drain(session_id)).await;
                }
            }
            "cancelled" | "discarded" | "completed" => {
                self.safe_input_lost(session_id, id).await;
            }
            _ => {}
        }
        if matches!(lifecycle, "queued" | "admitted" | "started") {
            self.pump_safe_input(session_id).await;
            super::super::boxed(|| self.drain_safe_inputs(session_id)).await;
        }
    }

    pub(in crate::core) async fn safe_inputs_lost(&mut self, session_id: &str) {
        self.mark_safe_inputs_lost(session_id, None).await;
    }

    async fn safe_input_lost(&mut self, session_id: &str, id: &str) {
        self.mark_safe_inputs_lost(session_id, Some(id)).await;
    }

    async fn mark_safe_inputs_lost(&mut self, session_id: &str, only_id: Option<&str>) {
        let Ok(mut deliveries) = self.deliveries(session_id).await else {
            return;
        };
        let mut unknown = Vec::new();
        deliveries.retain_mut(|delivery| {
            if only_id.is_some_and(|id| id != delivery.id) {
                return true;
            }
            if matches!(delivery.phase, Phase::Waiting | Phase::Preparing) && only_id.is_none() {
                return false;
            }
            if delivery.phase != Phase::Uncertain {
                delivery.phase = Phase::Uncertain;
                unknown.push(delivery.clone());
            }
            true
        });
        if self
            .save_deliveries(session_id, deliveries.clone())
            .await
            .is_err()
            || unknown.is_empty()
        {
            return;
        }
        let Some(state) = self.state.sessions.get_mut(session_id) else {
            return;
        };
        if self.agents.is_some() {
            unknown.retain(|d| {
                state
                    .value
                    .session
                    .uncertain_queue_ids
                    .contains(&d.queue_id)
                    && !reports::report(&state.value, d)
            });
            if unknown.is_empty() {
                return;
            }
        }
        let was_paused = state.value.session.queue_status == Some(QueueStatus::Paused);
        let changed = notice(&mut state.value, &unknown);
        let marker = self
            .uncertain_pause
            .entry(session_id.to_owned())
            .or_default();
        marker.auto_paused |= !was_paused;
        marker.notices.retain(|notice| {
            deliveries.iter().any(|delivery| {
                delivery.phase == Phase::Uncertain && notice.deliveries.contains(&delivery.id)
            })
        });
        marker
            .notices
            .extend(changed.ids.first().map(|block_id| UncertainNotice {
                block_id: block_id.clone(),
                deliveries: unknown.into_iter().map(|delivery| delivery.id).collect(),
            }));
        state.pending.merge(changed);
        let _ = self.apply(session_id, decide::saves_now()).await;
    }

    fn uncertainty_resolved(
        &mut self,
        session_id: &str,
        delivery_id: &str,
        others_uncertain: bool,
    ) -> (bool, bool) {
        let Some(marker) = self.uncertain_pause.get_mut(session_id) else {
            return (false, false);
        };
        let mut retired = Vec::new();
        marker.notices.retain_mut(|notice| {
            notice.deliveries.retain(|id| id != delivery_id);
            if notice.deliveries.is_empty() {
                retired.push(std::mem::take(&mut notice.block_id));
                return false;
            }
            true
        });
        let auto_paused = marker.auto_paused;
        if !others_uncertain {
            self.uncertain_pause.remove(session_id);
        }
        let Some(state) = self.state.sessions.get_mut(session_id) else {
            return (false, false);
        };
        let session = &mut state.value.session;
        let before = session.blocks.len();
        session
            .blocks
            .retain(|block| !retired.iter().any(|id| id == block.id()));
        let lifted = !others_uncertain
            && auto_paused
            && session.queue_status == Some(QueueStatus::Paused)
            && session.queue_pause.is_none();
        if lifted {
            session.queue_status =
                (!session.queued_messages.is_empty()).then_some(QueueStatus::Active);
        }
        let changed = lifted || session.blocks.len() != before;
        state.pending.fields |= changed;
        (changed, lifted)
    }
}
