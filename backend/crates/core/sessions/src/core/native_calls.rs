use super::*;

impl SessionCore {
    pub(super) async fn native_call(
        &mut self,
        session_id: &str,
        call: native::NativeCall,
    ) -> Result<(), SessionError> {
        if call.action != NativeAction::Stop
            && (self.stopping(session_id)
                || self.running(session_id).is_some_and(|run| run.cancelled))
        {
            let refused = NativeAdmission::Refused {
                reason: NativeRefusal::Unavailable,
                message: "The session is stopping. Wait for it to finish before sending.".into(),
            };
            boxed(|| self.native_admitted(session_id, &call.operation_id, &refused, None)).await;
            return Ok(());
        }
        let target = self
            .runtime
            .get(session_id)
            .and_then(|runtime| runtime.process.as_ref())
            .and_then(|process| {
                process
                    .native
                    .target(&call.submitted.agent_id, &call.execution_id)
            });
        let harness = self
            .open_process(session_id)
            .map(|(_, harness)| harness)
            .filter(|harness| harness.native_agents().is_some());
        let (Some(harness), Some((agent_key, execution_key))) = (harness, target) else {
            if call.action == NativeAction::Stop {
                return Err(native::unreachable(&call.submitted.agent_id));
            }
            let refused = NativeAdmission::Refused {
                reason: NativeRefusal::Unavailable,
                message: "the session's process no longer reaches the subagent".to_owned(),
            };
            boxed(|| self.native_admitted(session_id, &call.operation_id, &refused, None)).await;
            return Ok(());
        };
        let operation = NativeAgentOperation {
            operation_id: call.operation_id,
            agent_key,
            execution_key,
            action: call.action,
        };
        run::native(
            harness,
            session_id.to_owned(),
            operation,
            call.submitted,
            self.outbox.clone(),
        );
        Ok(())
    }

    pub(super) async fn native_admitted(
        &mut self,
        session_id: &str,
        operation_id: &str,
        admission: &NativeAdmission,
        record: Option<native::AdmissionRecord>,
    ) {
        let (outcome, reason) = match admission {
            NativeAdmission::Accepted | NativeAdmission::Delivered { .. } => ("ok", None),
            NativeAdmission::Refused { reason, .. } => ("refused", Some(reason.reason())),
            NativeAdmission::Uncertain { .. } => ("uncertain", None),
        };
        tracing::info!(
            event = "sessions.native_control",
            subsystem = "sessions",
            outcome,
            reason = reason.unwrap_or_default(),
            session = %session_id,
            operation = %operation_id,
            "native subagent operation admitted"
        );
        let (record, fact) = match record {
            Some(native::AdmissionRecord::Answer(answer)) => (Some(answer), None),
            Some(native::AdmissionRecord::Operation(submitted)) => (
                None,
                submitted.daemon_notice(session_id, operation_id, admission),
            ),
            None => (None, None),
        };
        let qa_block_id = record.as_ref().map(|anchored| anchored.block_id.clone());
        if let Err(error) = self.load(session_id).await {
            if let Some(block_id) = qa_block_id {
                tracing::error!(
                    event = "sessions.question_answer",
                    subsystem = "sessions",
                    outcome = "error",
                    session = %session_id,
                    block_id = %block_id,
                    "cannot load session to save accepted native question answer: {error}"
                );
            }
            return;
        }
        let now = self.clock.now_ms();
        let Some(state) = self.state.sessions.get_mut(session_id) else {
            return;
        };
        let updated_op = native::admitted(&mut state.value.session, operation_id, admission);
        if updated_op {
            state.pending.fields = true;
        }
        let mut qa_rollback = None;
        if matches!(admission, NativeAdmission::Accepted)
            && state.value.app == AppId::MINICODE
            && let Some(mut anchored) = record
        {
            anchored.answer.answered_at = now;
            let snapshot = (state.value.session.blocks.clone(), state.pending.clone());
            let changed = minicode_transcript::apply::insert_question_answer(
                &mut state.value.session,
                anchored.block_id,
                anchored.after_block_id.as_deref(),
                anchored.answer,
            );
            if !changed.is_empty() {
                state.pending.merge(changed);
                qa_rollback = Some(snapshot);
            }
        }
        if !updated_op && qa_rollback.is_none() && fact.is_none() {
            return;
        }
        let (Some(fact), Some(agents)) = (fact, self.agents.clone()) else {
            if let Err(error) = self.apply(session_id, decide::saves_now()).await
                && let Some((blocks, pending)) = qa_rollback
            {
                tracing::error!(
                    event = "sessions.question_answer",
                    subsystem = "sessions",
                    outcome = "error",
                    session = %session_id,
                    block_id = qa_block_id.as_deref().unwrap_or(""),
                    "cannot save accepted native question answer: {error}"
                );
                if let Some(state) = self.state.sessions.get_mut(session_id) {
                    state.value.session.blocks = blocks;
                    state.pending = pending;
                }
            }
            return;
        };
        let changed = state.pending.clone();
        let also: effects::AlsoWrite = Box::new(move |tx| Ok(agents.action_committed(tx, &fact)?));
        let now = self.clock.now_ms();
        match Box::pin(effects::persist_with(
            &self.store,
            state,
            &changed,
            now,
            &self.agents,
            also,
        ))
        .await
        {
            Ok(notices) => {
                effects::publish(&self.events, state);
                agents::noticed(&notices);
                self.reports_dirty = true;
            }
            Err(error) => self.save_failed(session_id, &error),
        }
    }

    pub(super) async fn native_observed(
        &mut self,
        session_id: &str,
        process: u64,
        observation: &NativeAgentObservation,
    ) {
        let Some((_, harness)) = self.serving(session_id, process) else {
            return;
        };
        if self.elsewhere(session_id, process) {
            return;
        }
        let policy = self
            .state
            .harnesses
            .get(&harness)
            .map(|descriptor| descriptor.native_agents)
            .unwrap_or_default();
        let now = self.clock.now_ms();
        let (
            Some(state),
            Some(Process {
                native: bindings, ..
            }),
        ) = (
            self.state.sessions.get_mut(session_id),
            self.runtime
                .get_mut(session_id)
                .and_then(|runtime| runtime.process.as_mut()),
        )
        else {
            return;
        };
        state.native_policy = Some(policy);
        let changed = native::observe(
            &mut state.value.session,
            observation,
            &policy,
            bindings,
            now,
        );
        if changed.is_empty() {
            return;
        }
        state.pending.merge(changed);
        let _ = self.apply(session_id, decide::saves_now()).await;
    }
}
