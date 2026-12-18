use super::*;

impl SessionCore {
    async fn rotation_members(
        &mut self,
        request: &RotationRequest,
    ) -> Result<Vec<String>, SessionError> {
        let mut roots = request.session_ids.clone();
        roots.extend(
            self.rotations
                .saved
                .iter()
                .filter(|(_, saved)| saved.request.operation_id == request.operation_id)
                .map(|(id, _)| id.clone()),
        );
        roots.extend(self.state.sessions.iter().filter_map(|(id, state)| {
            let live = state.run.is_some()
                || self
                    .runtime
                    .get(id)
                    .is_some_and(|runtime| runtime.process.is_some());
            (live
                && self
                    .launcher
                    .harness(state.value.session.harness)
                    .and_then(|harness| {
                        harness.rotation_place(&state.value.session.model, request.provider)
                    })
                    == Some(request.place_id.as_str()))
            .then(|| id.clone())
        }));
        let all = SessionStore::read(&self.store, |conn| {
            let mut stmt = conn.prepare("SELECT id, json_extract(body, '$.session.parentSessionId') FROM sessions WHERE json_valid(body) ORDER BY id")?;
            Ok(stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)))?.collect::<Result<Vec<_>, _>>()?)
        }).await?;
        let limited = SessionStore::read(&self.store, |conn| {
            let mut stmt = conn.prepare("SELECT id, json_extract(body, '$.session.harness'), json_extract(body, '$.session.model') FROM sessions WHERE archived = 0 AND json_valid(body) AND json_extract(body, '$.session.usageLimit.resumeAtReset') = 1 AND NOT (COALESCE(json_extract(body, '$.rotationContinuation.error'), '') = ?1 AND json_extract(body, '$.rotationContinuation.runId') IS run_id)")?;
            Ok(stmt.query_map([SUPERSEDED], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?)))?.collect::<Result<Vec<_>, _>>()?)
        }).await?;
        let mut ids = roots;
        for id in self.refused_sessions().await? {
            if self
                .rotation_place_of(&self.state.sessions[&id].value, request.provider)
                .as_deref()
                == Some(request.place_id.as_str())
                && !ids.contains(&id)
            {
                ids.push(id);
            }
        }
        for (id, harness, model) in limited {
            if let Ok(harness_id) = serde_json::from_value(serde_json::Value::String(harness))
                && self
                    .launcher
                    .harness(harness_id)
                    .and_then(|h| h.rotation_place(&model, request.provider))
                    == Some(request.place_id.as_str())
                && !ids.contains(&id)
            {
                ids.push(id);
            }
        }
        loop {
            let before = ids.len();
            for (id, parent) in &all {
                if !ids.contains(id) && parent.as_ref().is_some_and(|parent| ids.contains(parent)) {
                    ids.push(id.clone());
                }
            }
            if before == ids.len() {
                break;
            }
        }
        ids.sort();
        ids.dedup();
        let mut present = Vec::new();
        for id in ids {
            match self.load(&id).await {
                Ok(()) => {
                    let state = &self.state.sessions[&id];
                    let historical = state.value.archived
                        && !request.session_ids.contains(&id)
                        && !self.rotations.saved.get(&id).is_some_and(|saved| {
                            saved.request.operation_id == request.operation_id || saved.holds()
                        })
                        && state.run.is_none()
                        && state.value.status
                            != minicode_protocol::sessions::SessionStatus::Running
                        && !self.lifecycle.retiring.contains(&id)
                        && !self.runtime.get(&id).is_some_and(|runtime| {
                            runtime.process.is_some() || runtime.execution.blocked()
                        });
                    if !historical {
                        present.push(id);
                    }
                }
                Err(SessionError::SessionNotFound(_)) => self.rotations.forget_member(&id),
                Err(error) => return Err(error),
            }
        }
        Ok(present)
    }

    fn rotation_blocker(
        &self,
        id: &str,
        members: &[String],
        request: &RotationRequest,
    ) -> Option<&'static str> {
        let state = self.state.sessions.get(id)?;
        let runtime = self.runtime.get(id);
        if request.session_ids.iter().any(|root| root == id)
            && self
                .launcher
                .harness(state.value.session.harness)
                .and_then(|harness| {
                    harness.rotation_place(&state.value.session.model, request.provider)
                })
                != Some(request.place_id.as_str())
        {
            return Some("credential_provenance_unknown");
        }
        if self.lifecycle.retiring.contains(id) || state.value.archived {
            return Some("session_unavailable");
        }
        if state.value.session.pending_question.is_some()
            || state
                .value
                .session
                .blocks
                .iter()
                .any(|block| match &**block {
                    Block::Tool(tool) => tool
                        .approval
                        .as_ref()
                        .is_some_and(|approval| approval.decided.is_none()),
                    Block::Approval(approval) => approval.decided.is_none(),
                    _ => false,
                })
        {
            return Some("interaction_pending");
        }
        if runtime.is_some_and(|runtime| runtime.execution.blocked()) {
            return Some("execution_running_or_unknown");
        }
        let mut ancestor = state.value.session.parent_session_id.as_deref();
        let mut seen = HashSet::new();
        let mut descendant = false;
        while let Some(parent) = ancestor {
            if !seen.insert(parent) {
                break;
            }
            if members.iter().any(|member| member == parent) {
                descendant = true;
                break;
            }
            ancestor = self
                .state
                .sessions
                .get(parent)
                .and_then(|state| state.value.session.parent_session_id.as_deref());
        }
        if state.run.is_some() && descendant {
            return Some("subagent_running");
        }
        if state.run.as_ref().is_some_and(|run| !run.accepted) {
            return Some("admission_pending");
        }
        if state.run.is_some() && self.open_process(id).is_none() {
            return Some("execution_unknown");
        }
        if let Some(saved) = self.rotations.saved.get(id)
            && saved.error.is_some()
        {
            return Some("superseded");
        }
        None
    }

    pub(super) async fn prepare_rotation(
        &mut self,
        request: RotationRequest,
    ) -> Result<RotationPreparation, SessionError> {
        if self.state.closing {
            return Err(SessionError::Stopping);
        }
        let members = self.rotation_members(&request).await?;
        for id in request.session_ids.iter().chain(&members) {
            if self.lifecycle.retiring.contains(id) {
                return Err(SessionError::Retiring(id.clone()));
            }
        }
        for id in &members {
            if let Some(saved) = self.rotations.saved.get(id) {
                if saved.stage == Stage::Blocked
                    && saved.error.as_deref() == Some(SUPERSEDED)
                    && self
                        .state
                        .sessions
                        .get(id)
                        .is_some_and(|state| state.value.run_id == saved.run_id)
                {
                    return Err(refused("rotation_superseded"));
                }
                if saved.request.operation_id == request.operation_id {
                    if saved.stage == Stage::Blocked {
                        return Err(refused("rotation_superseded"));
                    }
                    continue;
                }
                if saved.holds() {
                    return Err(refused("rotation_superseded"));
                }
            }
            let state = &self.state.sessions[id];
            let saved = Continuation {
                google_target: None,
                request: request.clone(),
                run_id: state.value.run_id.clone(),
                native_id: state.value.session.provider_session_id.clone(),
                harness: state.value.session.harness,
                cwd: state.value.session.cwd.clone(),
                stage: Stage::Waiting,
                interrupted: false,
                run_stopped: false,
                error: None,
            };
            self.save_continuation(id, Some(saved)).await?;
        }
        self.rotations
            .admissions
            .insert(request.operation_id.clone(), request.clone());
        let blockers: Vec<_> = members
            .iter()
            .filter_map(|id| {
                self.rotation_blocker(id, &members, &request)
                    .map(|reason| RotationBlocker {
                        session_id: id.clone(),
                        reason: reason.into(),
                    })
            })
            .collect();
        if !blockers.is_empty() {
            return Ok(RotationPreparation {
                blockers,
                ..Default::default()
            });
        }
        testing::pause("sessions.rotation.before_recheck");
        let mut ready = true;
        for id in &members {
            if self.rotation_blocker(id, &members, &request).is_some() {
                return Ok(RotationPreparation::default());
            }
            let state = &self.state.sessions[id];
            if let Some(run) = &state.run {
                let mut saved = self.rotations.saved[id].clone();
                if saved.stage == Stage::Waiting {
                    let run_id = run.id.clone();
                    saved.interrupted = true;
                    saved.run_stopped = !self.rotations.refused(&state.value);
                    saved.run_id = state.value.run_id.clone();
                    saved.native_id = state.value.session.provider_session_id.clone();
                    if saved.native_id.is_none() {
                        return Err(refused("rotation_resume_unavailable"));
                    }
                    saved.stage = Stage::Switching;
                    self.save_continuation(id, Some(saved)).await?;
                    testing::pause("sessions.rotation.before_interrupt");
                    if let Some((process, harness)) = self.open_process(id) {
                        crate::run::interrupt(
                            harness,
                            id.clone(),
                            process,
                            Some(run_id),
                            self.outbox.clone(),
                        );
                    }
                }
                ready = false;
            } else {
                let mut saved = self.rotations.saved[id].clone();
                if saved.stage == Stage::Waiting
                    && (self.rotations.refused(&state.value)
                        || state
                            .value
                            .session
                            .usage_limit
                            .as_ref()
                            .is_some_and(|limit| limit.resume_at_reset))
                {
                    saved.interrupted = true;
                    saved.stage = Stage::Switching;
                    self.save_continuation(id, Some(saved)).await?;
                }
                if self
                    .runtime
                    .get(id)
                    .is_some_and(|runtime| runtime.process.is_some())
                {
                    self.park(id);
                    ready = false;
                }
            }
        }
        Ok(RotationPreparation {
            ready,
            ..Default::default()
        })
    }

    pub(super) async fn finish_rotation(
        &mut self,
        request: RotationRequest,
        outcome: RotationOutcome,
    ) -> Result<RotationPreparation, SessionError> {
        let members = self.rotation_members(&request).await?;
        let mut result = RotationPreparation {
            ready: true,
            ..Default::default()
        };
        for id in members {
            let Some(mut saved) = self
                .rotations
                .saved
                .get(&id)
                .cloned()
                .filter(|saved| saved.request.operation_id == request.operation_id)
            else {
                continue;
            };
            if matches!(
                outcome,
                RotationOutcome::Superseded | RotationOutcome::Unknown
            ) {
                saved.stage = Stage::Blocked;
                saved
                    .error
                    .get_or_insert_with(|| "rotation_abandoned".into());
                self.save_continuation(&id, Some(saved)).await?;
                continue;
            }
            let not_switched = outcome == RotationOutcome::NotSwitched;
            if not_switched && saved.stage == Stage::Blocked {
                continue;
            }
            if saved.stage == Stage::Blocked {
                result.blockers.push(RotationBlocker {
                    session_id: id,
                    reason: saved.error.unwrap_or_else(|| "rotation_blocked".into()),
                });
                continue;
            }
            if saved.stage == Stage::Dispatched {
                let state = &self.state.sessions[&id];
                if state.run.as_ref().is_some_and(|run| !run.accepted) {
                    result.ready = false;
                } else {
                    let accepted = state.value.session.blocks.iter().any(|block| matches!(&**block, Block::User(user) if user.id == command_id(&saved, &id) && user.turn.as_ref().is_some_and(|turn| turn.accepted_at.is_some())));
                    if !accepted {
                        saved.stage = Stage::Blocked;
                        saved.error = Some("rotation_dispatch_uncertain".into());
                        let run_id = saved.run_id.clone();
                        self.save_continuation(&id, Some(saved)).await?;
                        self.continue_failed(&id, run_id.as_deref()).await?;
                        result.blockers.push(RotationBlocker {
                            session_id: id,
                            reason: "rotation_dispatch_uncertain".into(),
                        });
                    }
                }
                continue;
            }
            let value = &self.state.sessions[&id].value;
            if !saved.interrupted || (not_switched && !saved.run_stopped) {
                self.save_continuation(&id, None).await?;
                continue;
            }
            if value.archived
                || self.lifecycle.retiring.contains(&id)
                || value.session.harness != saved.harness
                || value.session.cwd != saved.cwd
                || value.session.provider_session_id != saved.native_id
                || value.run_id != saved.run_id
                || saved.native_id.is_none()
            {
                saved.stage = Stage::Blocked;
                saved.error = Some("rotation_superseded".into());
                let run_id = saved.run_id.clone();
                self.save_continuation(&id, Some(saved)).await?;
                if !not_switched {
                    self.continue_failed(&id, run_id.as_deref()).await?;
                }
                result.blockers.push(RotationBlocker {
                    session_id: id,
                    reason: "rotation_superseded".into(),
                });
                continue;
            }
            saved.stage = Stage::PendingResume;
            self.save_continuation(&id, Some(saved.clone())).await?;
            if let Some(due) = self
                .rotations
                .next_admission
                .filter(|due| *due > Instant::now())
            {
                result.ready = false;
                result.next_resume_at = Some(
                    self.clock.now_ms().saturating_add(
                        i64::try_from(due.saturating_duration_since(Instant::now()).as_millis())
                            .unwrap_or(i64::MAX),
                    ),
                );
                continue;
            }
            if self.running(&id).is_some()
                || self
                    .runtime
                    .get(&id)
                    .is_some_and(|runtime| runtime.process.is_some())
            {
                if not_switched && self.running(&id).is_none() {
                    self.park(&id);
                }
                result.ready = false;
                continue;
            }
            saved.stage = Stage::Dispatched;
            if outcome == RotationOutcome::Switched
                && request.provider == AccountProvider::Antigravity
                && saved.harness.as_str() == "antigravity"
            {
                let target = match self.launcher.gate() {
                    Some(gate) => gate.google_resume_account().await?,
                    None => None,
                };
                let Some(target) = target.filter(|stamp| stamp.id == request.to_account_id) else {
                    saved.stage = Stage::Blocked;
                    saved.error = Some("rotation_superseded".into());
                    let run_id = saved.run_id.clone();
                    self.save_continuation(&id, Some(saved)).await?;
                    self.continue_failed(&id, run_id.as_deref()).await?;
                    result.blockers.push(RotationBlocker {
                        session_id: id,
                        reason: "rotation_superseded".into(),
                    });
                    continue;
                };
                saved.google_target = Some(target);
            }
            self.save_continuation(&id, Some(saved.clone())).await?;
            testing::pause("sessions.rotation.before_dispatch");
            let params = SessionSendParams {
                session_id: id.clone(),
                text: CONTINUE_PROMPT.to_owned(),
                ..Default::default()
            };
            let ctx =
                CommandContext::system(CommandId(command_id(&saved, &id)), self.app_of(&id).await?);
            match super::super::boxed(|| self.command(ParsedCommand::Send(Box::new(params)), ctx))
                .await
            {
                Ok(_) => {
                    self.rotations.next_admission = Some(Instant::now() + RESUME_SPACING);
                    result.ready = false;
                }
                Err(error) if not_switched && super::super::sending::passing(&error) => {
                    saved.stage = Stage::PendingResume;
                    self.save_continuation(&id, Some(saved)).await?;
                    result.ready = false;
                }
                Err(error) if not_switched => {
                    tracing::warn!(
                        error_kind = %error.cause(),
                        event = "sessions.rotation_resume",
                        subsystem = "sessions",
                        outcome = "error",
                        session = %id,
                        "cannot continue a session after a rotation that did not switch: {error}"
                    );
                    self.save_continuation(&id, None).await?;
                    result.blockers.push(RotationBlocker {
                        session_id: id,
                        reason: "rotation_resume_failed".into(),
                    });
                }
                Err(error) => {
                    saved.stage = Stage::Blocked;
                    saved.error = Some(error.code().as_str().to_owned());
                    let run_id = saved.run_id.clone();
                    self.save_continuation(&id, Some(saved)).await?;
                    self.continue_failed(&id, run_id.as_deref()).await?;
                    result.blockers.push(RotationBlocker {
                        session_id: id,
                        reason: "rotation_resume_failed".into(),
                    });
                }
            }
        }
        if !self
            .rotations
            .saved
            .values()
            .any(|saved| saved.request.operation_id == request.operation_id && saved.holds())
        {
            self.rotations.admissions.remove(&request.operation_id);
        }
        Ok(result)
    }
}
