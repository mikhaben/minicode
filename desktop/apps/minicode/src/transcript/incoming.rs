use super::*;
use minicode_app_client::rules::agent_talk::without_model_suffix;
use minicode_app_client::rules::labels::session_display_title;
use minicode_app_client::rules::session_turns::is_report;
use minicode_connection::minicode_protocol::sessions::{AgentMessageKind, Coordination, TurnState};
use minicode_ui::type_scale::{PX_11, TypeScaled};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PendingAgentState {
    Uncertain,
    Paused,
    PassiveNextTurn,
    Queued,
    AwaitingAcceptance,
}

pub(super) fn bubble_surface(
    from_agent: bool,
    ghost: bool,
    tinted: bool,
    pending: f32,
    theme: &Theme,
) -> (gpui::Hsla, gpui::Hsla) {
    let stroke = if from_agent && ghost {
        theme.stroke_strong
    } else if tinted {
        theme.accent_line
    } else {
        theme.stroke_control
    };
    let fill = if from_agent && ghost {
        theme.link_tint.opacity(0.35)
    } else if from_agent {
        theme.link_tint
    } else if tinted {
        theme.accent_soft
    } else {
        theme.fill_control
    }
    .opacity(if from_agent && ghost {
        1.
    } else {
        1. - pending
    });
    (stroke, fill)
}

impl PendingAgentState {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Uncertain => "Delivery uncertain",
            Self::Paused => "Paused",
            Self::PassiveNextTurn => "Passive \u{b7} next turn",
            Self::Queued => "Queued for next turn",
            Self::AwaitingAcceptance => "Awaiting acceptance",
        }
    }
}

pub(crate) fn is_incoming_message(message: &AgentMessage) -> bool {
    message.automation.is_none()
        && message.job.is_none()
        && (!is_report(message.kind)
            || message.kind == AgentMessageKind::Outcome
            || matches!(
                message.coordination,
                Some(
                    Coordination::Finding
                        | Coordination::Question
                        | Coordination::Answer
                        | Coordination::Followup
                )
            ))
}

pub(crate) fn has_pending_agent_messages(session: &Session) -> bool {
    !session.pending_agent_messages.is_empty()
        || session
            .queued_messages
            .iter()
            .any(|message| !message.agent_messages.is_empty())
}

pub(super) fn agent_bubble_id(delivery: &str) -> String {
    format!("agent-message:{delivery}")
}

pub(crate) fn queued_bubble_id(queue: &str, index: usize, message: &AgentMessage) -> String {
    message.delivery_id.as_deref().map_or_else(
        || format!("pending-envelope-{queue}-{index}"),
        agent_bubble_id,
    )
}

pub(super) fn incoming_bubble_id(
    turn: &str,
    index: usize,
    count: usize,
    message: &AgentMessage,
) -> String {
    match message.delivery_id.as_deref() {
        Some(delivery) => agent_bubble_id(delivery),
        None if count == 1 => turn.to_owned(),
        None => format!("{turn}-message-{index}"),
    }
}

pub(super) fn acknowledged(block: &UserBlock) -> bool {
    block.accepted_at.is_some()
        || block
            .turn
            .as_ref()
            .is_some_and(|turn| turn.accepted_at.is_some())
}

pub(super) fn block_is_uncertain(block: &UserBlock, owning_turn_terminal: bool) -> bool {
    if acknowledged(block) {
        return false;
    }
    match &block.turn {
        Some(turn) => !matches!(turn.state, TurnState::Submitted | TurnState::Running),
        None => block.id.ends_with(":context") || owning_turn_terminal,
    }
}

#[derive(Default)]
pub(super) struct AgentDeliveries {
    blocks: HashMap<String, (String, bool)>,
    queued: HashSet<String>,
    pending_sticky: HashSet<String>,
    uncertain_blocks: HashSet<String>,
}

impl AgentDeliveries {
    pub(super) fn knows(&self, delivery: &str) -> bool {
        self.blocks.contains_key(delivery)
            || self.queued.contains(delivery)
            || self.pending_sticky.contains(delivery)
    }

    pub(super) fn sync(&mut self, session: &Session) {
        self.queued.clear();
        self.queued.extend(
            session
                .queued_messages
                .iter()
                .flat_map(|row| &row.agent_messages)
                .filter_map(|message| message.delivery_id.clone()),
        );
        self.pending_sticky.clear();
        self.pending_sticky.extend(
            session
                .pending_agent_messages
                .iter()
                .filter(|message| sticky_note_delivery_id(message).is_some())
                .filter_map(|message| message.delivery_id.clone()),
        );
    }

    pub(super) fn clear_blocks(&mut self) {
        self.blocks.clear();
    }

    pub(super) fn replace_uncertain(&mut self, next: HashSet<String>) -> Vec<String> {
        let changed: Vec<String> = self
            .uncertain_blocks
            .symmetric_difference(&next)
            .cloned()
            .collect();
        self.uncertain_blocks = next;
        changed
    }

    pub(super) fn is_uncertain(&self, block_id: &str) -> bool {
        self.uncertain_blocks.contains(block_id)
    }

    pub(super) fn add_block(&mut self, block: &UserBlock) {
        let accepted = acknowledged(block);
        for id in block
            .agent_messages
            .iter()
            .filter_map(|message| message.delivery_id.as_deref())
        {
            if self
                .blocks
                .get(id)
                .is_none_or(|(_, prior)| accepted && !prior)
            {
                self.blocks
                    .insert(id.to_owned(), (block.id.clone(), accepted));
            }
        }
    }

    pub(super) fn shows_block(&self, delivery: &str, block: &UserBlock) -> bool {
        self.blocks.get(delivery).is_some_and(|(id, accepted)| {
            id == &block.id && (*accepted || !self.queued.contains(delivery))
        })
    }
}

impl Transcript {
    pub(crate) fn has_agent_delivery(&self, delivery: &str, accepted_only: bool) -> bool {
        self.agent_deliveries
            .blocks
            .get(delivery)
            .is_some_and(|(_, accepted)| !accepted_only || *accepted)
    }

    fn sticky_answer(&self, note_id: &str, paint: &Paint) -> Option<AnyElement> {
        let (item, _) = self.answered_notes.get(note_id)?;
        let expanded = self.expanded.contains(&item.key);
        Some(answered_question::render_answered_question(
            item, expanded, paint,
        ))
    }

    pub(super) fn sticky_answers_before<'a>(
        &'a self,
        row: usize,
        paint: &'a Paint<'_>,
    ) -> impl Iterator<Item = AnyElement> + 'a {
        self.answered_before_row
            .get(&row)
            .into_iter()
            .flatten()
            .filter_map(move |id| self.sticky_answer(id, paint))
    }

    pub(crate) fn unplaced_sticky_answer(
        &self,
        note_id: &str,
        paint: &Paint,
    ) -> Option<AnyElement> {
        let (_, resolved_at) = self.answered_notes.get(note_id)?;
        if resolved_at.is_some() && (!self.row_parts.is_empty() || self.has_older_history) {
            return None;
        }
        self.sticky_answer(note_id, paint)
    }

    pub(super) fn user_turn(
        &self,
        index: usize,
        turn: &UserTurnView,
        stack: stack::StackMeta,
        row: Option<usize>,
        paint: &Paint,
    ) -> AnyElement {
        let block = &turn.block;
        let messages = &block.agent_messages;
        if self.draws_talks(block) == Some(false) {
            return div().into_any_element();
        }
        if !messages.iter().any(|message| {
            is_incoming_message(message) || sticky_note_delivery_id(message).is_some()
        }) {
            return self.user_bubble(turn, paint, None, &turn.id, None, stack, row);
        }

        let mut seen = HashSet::new();
        let rows = messages.iter().enumerate().filter_map(|(index, message)| {
            if let Some(note_id) = sticky_note_delivery_id(message) {
                if let Some(delivery) = message.delivery_id.as_deref()
                    && (!self.agent_deliveries.shows_block(delivery, block)
                        || !seen.insert(delivery))
                {
                    return None;
                }
                return self.unplaced_sticky_answer(note_id, paint);
            }
            if message.automation.is_none() && message.job.is_none() {
                return None;
            }
            if let Some(delivery) = message.delivery_id.as_deref()
                && (!self.agent_deliveries.shows_block(delivery, block) || !seen.insert(delivery))
            {
                return None;
            }
            let id = incoming_bubble_id(&turn.id, index, messages.len(), message);
            let pending_state = self.message_state(block, message);
            Some(self.user_bubble(
                turn,
                paint,
                Some(message),
                &id,
                pending_state,
                stack::StackMeta::default(),
                None,
            ))
        });
        let talks = messages
            .iter()
            .any(is_incoming_message)
            .then(|| self.received_talks(index, paint))
            .flatten();
        let handoff = talks
            .is_some()
            .then(|| self.handoff_line(&turn.id, block, paint.theme))
            .flatten();
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .children(rows)
            .children(handoff)
            .children(talks)
            .into_any_element()
    }

    pub(super) fn sender_header(
        &self,
        id: &str,
        sender_id: &str,
        automation: Option<(&AutomationSender, bool)>,
        job: Option<&JobSender>,
        pending_state: Option<PendingAgentState>,
        paint: &Paint,
    ) -> AnyElement {
        let sender = self.sender_line(id, sender_id, automation, job, (None, None), paint);
        let Some(state) = pending_state else {
            return sender;
        };
        let theme = paint.theme;
        let selector = format!("{id}-pending-status");
        let label = state.label();
        let color = if state == PendingAgentState::Uncertain {
            theme.needs
        } else {
            theme.text_tertiary
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .max_w_full()
            .min_w_0()
            .child(sender)
            .child(
                div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .named(Role::Status, label)
                    .whitespace_nowrap()
                    .text_step(PX_11)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(color)
                    .child(label),
            )
            .into_any_element()
    }

    pub(super) fn sender_line(
        &self,
        id: &str,
        sender_id: &str,
        automation: Option<(&AutomationSender, bool)>,
        job: Option<&JobSender>,
        (mark, sent): (Option<AnyElement>, Option<String>),
        paint: &Paint,
    ) -> AnyElement {
        let theme = paint.theme;
        let known = self.senders.get(sender_id);
        let name = match (job, automation, known) {
            (Some(job), _, _) => format!("{} · {}", job.title, job.machine),
            (None, Some((automation, _)), _) => automation.name.clone(),
            (None, None, Some(known)) if !known.title.is_empty() => {
                session_display_title(&known.title, &known.harness).to_owned()
            }
            (None, None, _) => ANOTHER_SESSION.to_owned(),
        };
        let icon = if job.is_some() {
            Some(
                Icon::new(HugeIcon::Terminal, px(SIGNATURE_ICON), theme.text_tertiary)
                    .into_any_element(),
            )
        } else if automation.is_none() {
            mark
        } else {
            automation.map(|_| {
                Icon::new(
                    minicode_ui::icon::AUTOMATION_ICON,
                    px(SIGNATURE_ICON),
                    theme.text_tertiary,
                )
                .into_any_element()
            })
        };
        let opens = match (job, automation) {
            (Some(_), _) => None,
            (None, Some((automation, true))) if self.automation_ids.contains(&automation.id) => {
                paint
                    .actions
                    .open_automation
                    .clone()
                    .map(|open| (automation.id.clone(), open))
            }
            (None, Some((_, true))) => None,
            (None, None) if sender_id == self.session_id => None,
            (None, Some((_, false)) | None) => {
                known.map(|known| (known.row_id.clone(), paint.actions.open_sender.clone()))
            }
        };
        let selector = format!("{id}-sender");
        let group = SharedString::from(selector.clone());
        let shown = if job.is_none() && automation.is_none() {
            without_model_suffix(&name).to_owned()
        } else {
            name.clone()
        };
        let detail = match sent {
            Some(sent) => Some(format!("{name} \u{b7} {sent}")),
            None => (shown != name).then(|| name.clone()),
        };
        let pill = signature_pill(&selector, icon, Some(shown), opens.is_some(), theme);
        let label = SharedString::from(format!("Message from {name}"));
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector({
                let selector = selector.clone();
                move || selector.clone()
            })
            .group(group.clone())
            .relative()
            .flex()
            .w_auto()
            .min_w_0()
            .max_w_full()
            .items_center()
            .py(px(SIGNATURE_PAD_Y))
            .named(
                if opens.is_some() {
                    Role::Button
                } else {
                    Role::Group
                },
                label.clone(),
            )
            .child(pill)
            .when_some(detail, |line, detail| {
                line.tooltip(minicode_ui::tooltip::tooltip(detail))
            })
            .when_some(opens, |line, (target, open)| {
                line.cursor_pointer()
                    .reachable(minicode_outline(theme))
                    .child(minicode_ui::locator::probe(
                        minicode_ui::locator::Target::Press,
                        Some(group),
                        label,
                    ))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        open(&target, window, cx);
                    })
            })
            .into_any_element()
    }
}
