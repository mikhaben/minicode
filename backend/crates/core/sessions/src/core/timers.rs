use super::*;

pub(super) fn is_leaf(value: &minicode_protocol::sessions::HostSession) -> bool {
    let remote_child = value
        .attributes
        .get("module:remote-agents")
        .and_then(|attrs| attrs.get("remote_child"))
        == Some(&minicode_protocol::sessions::AttrValue::Bool(true));
    (value.session.parent_session_id.is_some() || remote_child)
        && !matches!(
            value.agent_mode,
            Some(AgentModeSetting::Orchestrate | AgentModeSetting::Operator)
        )
}

impl SessionCore {
    pub(super) async fn sending_due(&mut self, session_id: &str, id: &str, attempt: u32) {
        match self.load(session_id).await {
            Ok(()) => {}
            Err(SessionError::SessionNotFound(_)) => return,
            Err(error) => {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "sessions.undo_send",
                    subsystem = "sessions",
                    outcome = "retry",
                    session = %session_id,
                    "cannot load the session whose message's Undo window ended: {error}"
                );
                self.retry_sending(session_id, id, attempt);
                return;
            }
        }
        let Some((value, message)) = self.state.sessions.get(session_id).and_then(|state| {
            let message = state
                .value
                .session
                .sending
                .iter()
                .find(|message| message.id == id && message.refused.is_none())?;
            Some((state.value.clone(), message.clone()))
        }) else {
            return;
        };
        let left = message.until.saturating_sub(self.clock.now_ms());
        if left > 0 {
            let due = CoreMsg::SendingDue {
                session_id: session_id.to_owned(),
                id: id.to_owned(),
                attempt,
            };
            after(
                Duration::from_millis(left.unsigned_abs()),
                self.outbox.clone(),
                due,
            );
            return;
        }
        let command = sending::due_command(&self.state, &value, &message);
        let ctx = CommandContext {
            user_origin: true,
            sending_id: Some(id.to_owned()),
            ..CommandContext::system(CommandId(id.to_owned()), value.app)
        };
        match self.command(command, ctx).await {
            Ok(_) => {}
            Err(error) if sending::passing(&error) => self.retry_sending(session_id, id, attempt),
            Err(error) => {
                let decision = sending::refused(&self.state, session_id, id, error.into());
                let _ = self.apply(session_id, decision).await;
            }
        }
        self.release_if_idle(session_id);
    }

    pub(super) async fn ring_held_banner(&mut self, session_id: &str) {
        let Some(held) = self.held_banners.get(session_id) else {
            return;
        };
        let Some(saved) = self
            .state
            .sessions
            .get(session_id)
            .map(|state| &state.saved)
        else {
            self.held_banners.remove(session_id);
            return;
        };
        let facts = HeldFacts {
            started: saved.status == SessionStatus::Running
                || saved.run_id.as_deref() != Some(held.run_id.as_str()),
            archived: saved.archived,
            sending: saved
                .session
                .sending
                .iter()
                .any(|message| message.refused.is_none()),
            background: self.background_work(session_id) > 0,
            stopping: self.state.closing,
        };
        let background_running = match held_banner::step(held, facts) {
            HeldStep::Wait => {
                self.keep_holding(session_id, facts.background);
                return;
            }
            HeldStep::Drop => {
                self.held_banners.remove(session_id);
                self.release_if_idle(session_id);
                return;
            }
            HeldStep::Announce { background_running } => background_running,
        };
        let saved = saved.clone();
        self.held_banners.remove(session_id);
        let now = self.clock.now_ms();
        let settled = Arc::clone(&self.settled);
        let stopping = self.state.closing;
        let projected = effects::project_held(
            &self.store,
            saved,
            settled,
            &self.agents,
            now,
            stopping,
            background_running,
        )
        .await;
        self.release_if_idle(session_id);
        if let Err(error) = projected {
            tracing::warn!(
                error_kind = %error.cause(),
                event = "sessions.undo_send",
                subsystem = "sessions",
                outcome = "error",
                session = %session_id,
                "cannot announce the turn whose held message was taken back or refused: {error}"
            );
        }
    }

    fn keep_holding(&mut self, session_id: &str, background: bool) {
        let timer = self.next_id();
        let Some(hold) = self
            .held_banners
            .get_mut(session_id)
            .and_then(|held| held.background.as_mut())
        else {
            return;
        };
        if background {
            hold.background_again();
        } else if hold.needs_wake_grace() {
            hold.wake_grace_started(timer);
            let due = CoreMsg::HeldBannerDue {
                session_id: session_id.to_owned(),
                timer,
            };
            after(BACKGROUND_WAKE_GRACE, self.outbox.clone(), due);
        }
    }

    fn retry_sending(&self, session_id: &str, id: &str, attempt: u32) {
        let due = CoreMsg::SendingDue {
            session_id: session_id.to_owned(),
            id: id.to_owned(),
            attempt: attempt.saturating_add(1),
        };
        after(sending::retry_after(attempt), self.outbox.clone(), due);
    }

    pub(super) fn arm_park(&mut self, session_id: &str, delay: Duration) {
        if self.open_process(session_id).is_none() {
            return;
        }
        let timer = self.next_id();
        let due = CoreMsg::ParkDue {
            session_id: session_id.to_owned(),
            timer,
        };
        self.runtime
            .entry(session_id.to_owned())
            .or_default()
            .park_timer = Some(Timer::arm(timer, delay, self.outbox.clone(), due));
    }

    pub(crate) fn leaf(&self, session_id: &str) -> bool {
        self.state
            .sessions
            .get(session_id)
            .is_some_and(|state| is_leaf(&state.value))
    }

    pub(super) fn arm_wake_grace(&mut self, session_id: &str) {
        self.state.awaiting_wake.insert(session_id.to_owned());
        let timer = self.next_id();
        let due = CoreMsg::WakeGraceDue {
            session_id: session_id.to_owned(),
            timer,
        };
        self.runtime
            .entry(session_id.to_owned())
            .or_default()
            .wake_timer = Some(Timer::arm(timer, WAKE_GRACE, self.outbox.clone(), due));
    }

    pub(super) fn end_wake(&mut self, session_id: &str) {
        self.state.awaiting_wake.remove(session_id);
        if self.agents.is_some() {
            self.wake_ends.insert(session_id.to_owned());
            self.reports_dirty = true;
        }
    }

    pub(super) fn wake_started(&mut self, session_id: &str) {
        self.state.awaiting_wake.remove(session_id);
        self.wake_ends.remove(session_id);
        if let Some(runtime) = self.runtime.get_mut(session_id) {
            runtime.wake_timer = None;
        }
    }

    pub(super) async fn park_idle(&mut self, session_id: &str) {
        if self.rotation_holds(session_id) {
            return;
        }
        if let Some(work) = &self.active_jobs
            && work.has_active_work(session_id).await
        {
            self.arm_park(session_id, HARNESS_IDLE_PARK);
            return;
        }
        let tasks = self.background_work(session_id);
        if tasks > 0 {
            let silent = self
                .runtime
                .get(session_id)
                .and_then(|runtime| runtime.process.as_ref())
                .and_then(|process| process.last_signal)
                .map_or(BACKGROUND_PARK_CAP, |at| at.elapsed());
            if silent < BACKGROUND_PARK_CAP {
                let wait = HARNESS_IDLE_PARK.min(BACKGROUND_PARK_CAP - silent);
                self.arm_park(session_id, wait);
                return;
            }
            tracing::info!(
                event = "sessions.park",
                subsystem = "sessions",
                reason = "background_silent",
                tasks,
                session_id,
            );
            let decision = decide::background_parked(&mut self.state, session_id, silent);
            let _ = self.apply(session_id, decision).await;
        }
        self.park(session_id);
    }
}
