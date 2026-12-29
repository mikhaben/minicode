use super::*;

impl Core {
    pub(crate) fn notification(&mut self, method: &str, params: Value, fx: &mut Effects) {
        if method == "item/commandExecution/outputDelta"
            && !self.running()
            && self.live_terminal(&params)
        {
            self.activity(fx);
        }
        let root = protocol::thread_of(method, &params).is_none_or(|thread| thread == self.thread);
        let native = str_field(&params, "turnId").or_else(|| protocol::turn_id(&params));
        if matches!(method, "item/started" | "item/completed")
            && params["item"]["type"] == "userMessage"
            && let (Some(thread), Some(turn), Some(id)) = (
                str_field(&params, "threadId"),
                native,
                str_field(&params["item"], "clientId"),
            )
        {
            if thread == self.thread {
                self.inputs.record(turn, id, fx);
            } else {
                self.record_direct(thread, turn, id);
            }
        }
        if root && turn_scoped(method) && !self.matches_turn(native) {
            if let Some(change) = protocol::terminal_change(method, &params, &self.thread) {
                self.stopped_terminal(native, change, &params, fx);
            }
            return;
        }
        if !root && !self.thread.is_empty() && turn_scoped(method) && method != "turn/started" {
            let current = protocol::thread_of(method, &params)
                .and_then(|thread| self.subagents.running_turn(thread));
            let stopped_terminal =
                str_field(&params, "threadId")
                    .zip(native)
                    .is_some_and(|(thread, turn)| {
                        self.stopped_children
                            .contains_key(&(thread.to_owned(), turn.to_owned()))
                    })
                    && protocol::terminal_change(method, &params, &self.thread).is_some();
            if !stopped_terminal
                && (current.is_some_and(|current| native.is_some_and(|native| native != current))
                    || (current.is_none() && !self.running()))
            {
                return;
            }
        }
        if !self.thread.is_empty() {
            self.subagents.track(&self.thread, method, &params);
            if matches!(method, "turn/completed" | "turn/aborted")
                && let (Some(thread), Some(turn)) = (str_field(&params, "threadId"), native)
            {
                self.direct_ended(thread, turn);
            }
            self.sync_background(fx);
            if !self.approvals.is_empty() || !self.questions.is_empty() {
                self.withdraw_ended(fx);
            }
            self.emit_native(fx);
        }
        if let Some(change) = protocol::terminal_change(method, &params, &self.thread) {
            let stopped_child =
                str_field(&params, "threadId")
                    .zip(native)
                    .and_then(|(thread, turn)| {
                        self.stopped_children
                            .get(&(thread.to_owned(), turn.to_owned()))
                            .copied()
                    });
            if let Some(seq) = stopped_child {
                if self.stopping.as_ref().is_some_and(|stop| stop.seq == seq) {
                    self.note_terminal(change, &params, fx);
                } else if matches!(change, TerminalChange::Started(_)) {
                    self.uncontained_terminal();
                }
                return;
            }
            self.note_terminal(change, &params, fx);
        }
        if self.suppress_wake {
            for child in self.interrupt_children() {
                tracing::info!(event = "harness.wake_suppressed", subsystem = "codex");
                fx.interrupts.push(child);
            }
            if method == "turn/started" {
                self.root_started_after_stop(&params, fx);
            }
        }
        if method == "serverRequest/resolved" {
            self.resolved(&params, fx);
            return;
        }
        let thread = protocol::thread_of(method, &params).map(str::to_owned);
        if let Some(thread) = thread.filter(|t| !self.thread.is_empty() && *t != self.thread) {
            self.child_notification(&thread, method, &params, fx);
            return;
        }
        if protocol::is_compaction(method, &params) {
            self.instructions_compacted = true;
            if let Some(signal) = self.objectives.derive() {
                fx.out.push(Out::Signal(signal));
            }
        }
        match method {
            "turn/started" => self.turn_started(&params, fx),
            "turn/completed" | "turn/aborted" => self.turn_ended(method, &params, fx),
            _ => self.root(method, &params, fx),
        }
    }

    pub(super) fn root_started_after_stop(&mut self, params: &Value, fx: &mut Effects) {
        if str_field(params, "threadId").is_some_and(|t| t != self.thread) {
            return;
        }
        if let (Some(native), Some(seq)) =
            (protocol::turn_id(params), self.turn.as_ref().map(|t| t.seq))
        {
            self.name_turn(seq, native, fx);
        }
    }

    pub(super) fn turn_started(&mut self, params: &Value, fx: &mut Effects) {
        let Some(native) = protocol::turn_id(params) else {
            return;
        };
        if self.interrupted.contains(native) {
            return;
        }
        let Some(turn) = self.turn.as_ref() else {
            self.started_by_codex(native, fx);
            return;
        };
        if turn.native.as_deref().is_some_and(|known| known != native) {
            return;
        }
        let seq = turn.seq;
        self.name_turn(seq, native, fx);
    }

    pub(super) fn started_by_codex(&mut self, native: &str, fx: &mut Effects) {
        if !self.bound || self.text_run || !self.known_turns.insert(native.to_owned()) {
            return;
        }
        if self.suppress_wake {
            tracing::info!(event = "harness.wake_suppressed", subsystem = "codex");
            self.interrupted.insert(native.to_owned());
            fx.interrupts.push((self.thread.clone(), native.to_owned()));
            return;
        }
        let seq = self.open_turn(false, self.runtime_mode);
        fx.out.push(Out::Signal(HarnessSignal::TurnStarted {
            wake: Wake {
                reason: WakeReason::Harness,
                summary: None,
            },
        }));
        self.sync_background(fx);
        self.name_turn(seq, native, fx);
    }

    pub(super) fn turn_ended(&mut self, method: &str, params: &Value, fx: &mut Effects) {
        let native = protocol::turn_id(params);
        let Some(turn) = self.turn.as_ref() else {
            return;
        };
        match (&turn.native, native) {
            (Some(known), Some(native)) if known != native => return,
            (None, Some(native)) if self.interrupted.contains(native) => return,
            _ => {}
        }
        if turn.cancelled {
            if let Some(stop) = self.stopping.as_mut() {
                stop.completed = true;
            }
            return;
        }
        let mapped = protocol::map_notification(method, params);
        let reported = turn.reported_error.clone();
        for event in mapped.events {
            if matches!(&event, HarnessEvent::Error { message, .. } if Some(message) == reported.as_ref())
            {
                continue;
            }
            self.turn_event(event, fx);
        }
        if let Some(turn) = self.turn.as_mut() {
            turn.note_refusal(mapped.usage_limited, mapped.account_block);
        }
        let outcome = match mapped.turn_completed {
            Some(end) if end.status == TurnStatus::Failed => {
                let message = end.error.unwrap_or_else(|| protocol::TURN_FAILED.into());
                if !self.text_run
                    && protocol::routing_timed_out(&params["turn"]["error"])
                    && self.turn.as_ref().is_some_and(Turn::unanswered)
                {
                    TurnOutcome::failed_by(HarnessError::Unanswered { message })
                } else {
                    TurnOutcome::failed_as(message, end.unauthorized)
                        .with_unavailable(end.unavailable)
                }
            }
            Some(end) if matches!(end.status, TurnStatus::Interrupted | TurnStatus::Cancelled) => {
                TurnOutcome::Cancelled
            }
            _ => TurnOutcome::Completed,
        };
        self.close_turn(outcome, fx);
    }

    pub(super) fn note_terminal(
        &mut self,
        change: TerminalChange,
        params: &Value,
        fx: &mut Effects,
    ) {
        if let Some(stop) = &self.stopping
            && self.finishing.contains(&stop.seq)
            && matches!(change, TerminalChange::Started(_))
        {
            self.finishing.retain(|seq| *seq != stop.seq);
            self.uncontained_terminal();
        }
        if let Some(stop) = self.stopping.as_mut() {
            if stop.cleaned && matches!(change, TerminalChange::Started(_)) {
                stop.deadline = None;
                stop.cleaned = false;
            }
            update_terminals(&mut stop.terminals, change);
            return;
        }
        let current = self.turn.as_ref().filter(|t| !t.cancelled).map(|t| t.seq);
        match change {
            TerminalChange::Started(terminal) => {
                let known = self
                    .terminals
                    .iter()
                    .any(|(_, t)| t.thread == terminal.thread && t.item == terminal.item);
                if !known {
                    self.terminals.push((current.unwrap_or(0), terminal));
                }
            }
            TerminalChange::Ended { thread, item } => {
                let Some(at) = self
                    .terminals
                    .iter()
                    .position(|(_, t)| t.thread == thread && t.item == item)
                else {
                    return;
                };
                let (seq, terminal) = self.terminals.remove(at);
                if Some(seq) != current && terminal.thread == self.thread {
                    if self.suppress_wake {
                        tracing::info!(event = "harness.wake_suppressed", subsystem = "codex");
                    } else {
                        let summary =
                            protocol::background_news(params, terminal.command.as_deref());
                        fx.out
                            .push(Out::Signal(HarnessSignal::BackgroundFinished { summary }));
                    }
                }
            }
        }
        self.sync_background(fx);
    }

    pub(super) fn matches_turn(&self, native: Option<&str>) -> bool {
        let Some(native) = native else { return true };
        match self.turn.as_ref().and_then(|turn| turn.native.as_deref()) {
            Some(active) => active == native,
            None => !self.interrupted.contains(native),
        }
    }

    pub(super) fn owns_request(&self, method: &str, params: &Value) -> bool {
        let item = method.starts_with("item/");
        if !item && method != approvals::ELICITATION {
            return true;
        }
        let turn = str_field(params, "turnId");
        match str_field(params, "threadId") {
            Some(thread) if !item || turn.is_some() => self.owns(thread, turn),
            _ => false,
        }
    }

    pub(super) fn owns(&self, thread: &str, turn: Option<&str>) -> bool {
        if thread == self.thread {
            return self.matches_turn(turn);
        }
        self.subagents.running_turn(thread).is_some_and(|running| {
            turn.is_none_or(|turn| turn == running)
                && !self
                    .stopped_children
                    .contains_key(&(thread.to_owned(), running.to_owned()))
        })
    }

    pub(super) fn withdraw_ended(&mut self, fx: &mut Effects) {
        let (ended, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.approvals)
            .into_iter()
            .partition(|a| !self.owns(&a.thread, a.turn.as_deref()));
        self.approvals = kept;
        for approval in ended {
            self.turn_event(
                HarnessEvent::ApprovalResolved {
                    request_id: approval.request,
                    decision: ApprovalDecision::Cancelled,
                },
                fx,
            );
        }
        let (ended, kept): (VecDeque<_>, VecDeque<_>) = std::mem::take(&mut self.questions)
            .into_iter()
            .partition(|q| !self.owns(&q.thread, q.turn.as_deref()));
        self.questions = kept;
        let mut shown = false;
        for question in ended.into_iter().filter(|q| q.shown) {
            shown = true;
            self.turn_event(
                HarnessEvent::QuestionResolved {
                    request_id: question.request,
                    decision: QuestionDecision::Cancelled,
                },
                fx,
            );
        }
        if shown {
            self.show_question(fx);
        }
    }

    pub(super) fn stopped_terminal(
        &mut self,
        native: Option<&str>,
        change: TerminalChange,
        params: &Value,
        fx: &mut Effects,
    ) {
        let Some(native) = native else { return };
        if self
            .stopping
            .as_ref()
            .is_some_and(|stop| stop.native.as_deref() == Some(native))
        {
            self.note_terminal(change, params, fx);
        } else if self.interrupted.contains(native) && matches!(change, TerminalChange::Started(_))
        {
            self.uncontained_terminal();
        } else if matches!(change, TerminalChange::Ended { .. }) {
            self.note_terminal(change, params, fx);
        }
    }

    pub(super) fn uncontained_terminal(&mut self) {
        self.failure = Some(HarnessError::Protocol {
            message: "Codex announced a terminal after Stop cleanup; containment is uncertain"
                .into(),
        });
    }

    pub(super) fn note_paths(&mut self, event: &HarnessEvent) {
        let (HarnessEvent::ToolStarted { call_id, paths, .. }
        | HarnessEvent::ToolUpdated { call_id, paths, .. }) = event
        else {
            return;
        };
        if let Some(turn) = self.turn.as_mut().filter(|_| !paths.is_empty()) {
            turn.paths
                .insert(call_id.clone(), paths.iter().map(PathBuf::from).collect());
        }
    }

    pub(super) fn publish(
        &mut self,
        role: Role,
        text: &str,
        snapshot: bool,
        item: Option<&str>,
        fx: &mut Effects,
    ) {
        let Some(turn) = self.turn.as_mut() else {
            return;
        };
        let emitted = match role {
            Role::Assistant => &mut turn.assistant,
            Role::Reasoning => &mut turn.reasoning,
        };
        let already = emitted
            .entry(item.unwrap_or_default().to_owned())
            .or_default();
        let emit = if snapshot {
            minicode_harness::api::stream_text::snapshot_remainder(already, text)
        } else {
            text
        };
        if emit.is_empty() {
            return;
        }
        already.push_str(emit);
        let text = emit.to_owned();
        let event = match role {
            Role::Assistant => HarnessEvent::MessageDelta { text },
            Role::Reasoning => HarnessEvent::ReasoningDelta { text },
        };
        self.turn_event(event, fx);
    }

    pub(super) fn image(
        &mut self,
        item_id: String,
        name: String,
        alt: Option<String>,
        data: String,
        fx: &mut Effects,
    ) {
        let Some(turn) = self.turn.as_mut().filter(|t| !t.cancelled) else {
            return;
        };
        if !turn.images.insert(item_id.clone()) {
            return;
        }
        fx.out.push(Out::Image(ImageJob {
            seq: turn.seq,
            item_id,
            name,
            alt,
            data,
        }));
    }

    pub(crate) fn image_current(&self, seq: u64) -> bool {
        self.turn
            .as_ref()
            .is_some_and(|t| t.seq == seq && !t.cancelled)
    }

    pub(crate) fn image_saved(
        &mut self,
        job: ImageJob,
        saved: &SavedImage,
    ) -> Option<Vec<HarnessSignal>> {
        if !self.image_current(job.seq) {
            return None;
        }
        let mut fx = Effects::default();
        self.turn_event(
            HarnessEvent::ImageGenerated {
                item_id: job.item_id,
                name: job.name,
                alt: job.alt,
                image: GeneratedImage::Saved {
                    blob_id: saved.blob_id.clone(),
                    mime_type: saved.mime_type.to_owned(),
                    size: saved.size,
                },
            },
            &mut fx,
        );
        Some(signals(fx))
    }

    pub(crate) fn image_failed(&mut self, job: &ImageJob, reason: &str) -> Vec<HarnessSignal> {
        let mut fx = Effects::default();
        if self.image_current(job.seq) {
            self.turn_event(
                HarnessEvent::Error {
                    message: format!("Could not save generated image: {reason}"),
                    continues: true,
                    auth_required: false,
                    unavailable: None,
                },
                &mut fx,
            );
        }
        signals(fx)
    }

    pub(super) fn child_notification(
        &mut self,
        thread: &str,
        method: &str,
        params: &Value,
        fx: &mut Effects,
    ) {
        let native = str_field(params, "turnId").or_else(|| protocol::turn_id(params));
        let current = self
            .subagents
            .running_turn(thread)
            .is_some_and(|current| native.is_none_or(|native| native == current));
        if !self.running() {
            if current && !protocol::map_notification(method, params).events.is_empty() {
                self.activity(fx);
            }
            return;
        }
        match self.subagents.child(thread, method, params, true) {
            Child::Owned(owner) => self.steps(&owner, method, params, fx),
            Child::Banked | Child::Dropped => {}
            Child::BankFull => tracing::warn!(
                event = "harness.codex.subagent_bank_full",
                subsystem = "codex",
                method,
                "Codex subagent thread {thread} sent more before its row was known than it may \
                 keep; codex_pending_subagent={MAX_PENDING_SUBAGENT}, asked for {}",
                MAX_PENDING_SUBAGENT + 1
            ),
        }
    }

    pub(super) fn steps(&mut self, owner: &str, method: &str, params: &Value, fx: &mut Effects) {
        let image = protocol::map_notification(method, params)
            .events
            .into_iter()
            .find_map(|event| match event {
                HarnessEvent::ImageGenerated {
                    item_id,
                    name,
                    alt,
                    image: GeneratedImage::Inline { data },
                } => Some((item_id, name, alt, data)),
                _ => None,
            });
        if let Some((item_id, name, alt, data)) = image {
            self.image(item_id, name, alt, data, fx);
            return;
        }
        let known = self
            .turn
            .as_ref()
            .is_some_and(|turn| turn.calls.contains(owner));
        for step in protocol::map_subagent_steps(owner, method, params) {
            if known || matches!(step, HarnessEvent::ToolUpdated { .. }) {
                self.turn_event(step, fx);
            }
        }
    }

    pub(super) fn note_rate_limits(&mut self, update: &Value) {
        let id = str_field(update, "limitId").unwrap_or_default().to_owned();
        let current = self.rate_limits.remove(&id).unwrap_or_default();
        let window = |key: &str, old: Value| {
            update
                .get(key)
                .filter(|w| !w.is_null())
                .cloned()
                .unwrap_or(old)
        };
        let next = (window("primary", current.0), window("secondary", current.1));
        self.rate_limits.insert(id, next);
    }
}
