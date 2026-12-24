use super::*;

impl Core {
    pub(super) fn root(&mut self, method: &str, params: &Value, fx: &mut Effects) {
        let mapped = protocol::map_notification(method, params);
        if let Some(diagnostic) = &mapped.diagnostic {
            tracing::debug!(
                event = "harness.codex.diagnostic",
                subsystem = "codex",
                method,
                "{diagnostic}"
            );
        }
        if let Some(update) = &mapped.rate_limits {
            self.note_rate_limits(update);
        }
        if matches!(method, "configWarning" | "warning") {
            for event in mapped.events {
                self.session_event(event, fx);
            }
            return;
        }
        if !self.running() {
            if method == "thread/tokenUsage/updated" {
                for event in mapped.events {
                    if matches!(event, HarnessEvent::Context { .. }) {
                        self.session_event(event, fx);
                    }
                }
            }
            return;
        }
        if let Some(turn) = self.turn.as_mut() {
            turn.note_progress(method, params);
        }
        if let Some(text) = mapped.retry {
            if let Some(turn) = self.turn.as_mut() {
                turn.retrying = true;
            }
            self.turn_event(HarnessEvent::RetryUpdated { text: Some(text) }, fx);
        } else if method.starts_with("item/")
            && let Some(turn) = self.turn.as_mut().filter(|t| t.retrying)
        {
            turn.retrying = false;
            self.turn_event(HarnessEvent::RetryUpdated { text: None }, fx);
        }
        let item = params.get("item").filter(|item| item.is_object());
        let (duplicate, models) = item.map_or_else(
            || (false, Vec::new()),
            |item| self.subagents.bind(&self.thread, method, item),
        );
        for update in models {
            self.turn_event(update, fx);
        }
        let snapshot = method == "item/completed";
        let item_id = if snapshot {
            item.and_then(|item| str_field(item, "id"))
        } else {
            str_field(params, "itemId")
        };
        for event in mapped.events {
            if duplicate && duplicate_agent_row(&event) {
                continue;
            }
            match event {
                HarnessEvent::ImageGenerated {
                    item_id,
                    name,
                    alt,
                    image: GeneratedImage::Inline { data },
                } => self.image(item_id, name, alt, data, fx),
                HarnessEvent::MessageDelta { text } => {
                    self.publish(Role::Assistant, &text, false, item_id, fx);
                }
                HarnessEvent::ReasoningDelta { text } => {
                    self.publish(Role::Reasoning, &text, false, item_id, fx);
                }
                HarnessEvent::MessageSnapshot { text } => {
                    self.publish(Role::Assistant, &text, true, item_id, fx);
                }
                HarnessEvent::ReasoningSnapshot { text } => {
                    self.publish(Role::Reasoning, &text, true, item_id, fx);
                }
                event => {
                    if let HarnessEvent::Error { message, .. } = &event
                        && let Some(turn) = self.turn.as_mut()
                    {
                        turn.reported_error = Some(message.clone());
                    }
                    self.subagents.note_row(&event);
                    self.note_paths(&event);
                    self.turn_event(event, fx);
                }
            }
        }
        if let Some(item) = item {
            for (owner, method, params) in self.subagents.replay(item) {
                self.steps(&owner, &method, &params, fx);
            }
            for settled in self.subagents.settle(item) {
                self.turn_event(settled, fx);
            }
        }
        if method == "thread/tokenUsage/updated"
            && let Some(metrics) = self
                .turn
                .as_mut()
                .and_then(|turn| turn.usage.add(&mut self.thread_total, params))
        {
            self.turn_event(HarnessEvent::TurnMetrics(metrics), fx);
        }
        if let Some(turn) = self.turn.as_mut() {
            turn.note_refusal(mapped.usage_limited, mapped.account_block);
        }
    }
}
