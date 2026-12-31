use super::*;
use crate::transcript::{
    Discard, PendingAgentState, Talk, UNREAD, has_pending_agent_messages, is_incoming_message,
    queued_bubble_id, sticky_note_delivery_id, talk_heading,
};
use gpui::Pixels;
use minicode_app_client::rules::{
    agent_rows::report_status,
    session_turns::{is_agent_steer, is_report},
};
use minicode_connection::minicode_protocol::sessions::{
    AgentMessage, AgentMessageKind, DeliveryPolicy, QueueStatus,
};
use minicode_ui::markdown::Markdown;
use minicode_ui::type_scale::{PX_12, TypeScaled};
use std::cell::Cell;
use std::collections::HashSet;

const QUEUE_PAUSED: &str = "Queue paused";
const PAUSED_DISCARD: &str = "discard-paused-agents";

fn discard_label(count: usize) -> SharedString {
    if count > 1 {
        format!("Discard all {count}").into()
    } else {
        "Discard".into()
    }
}

impl SessionView {
    pub(super) fn pending_backend_messages(
        &self,
        theme: &Theme,
        look: &Rc<MarkdownLook>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let Some(host) = self.live.value() else {
            return Vec::new();
        };
        if !has_pending_agent_messages(&host.session) {
            return Vec::new();
        }
        let paused = host.session.queue_status == Some(QueueStatus::Paused);
        let actions = self.reply_actions(cx);
        let photos = files_look(theme);
        let paint = Paint {
            live_height: Pixels::ZERO,
            owner: cx.entity_id(),
            now: cx.background_executor().now(),
            theme,
            look,
            actions: &actions,
            clock: &self.clock,
            ticked: None,
            native_ticked: &HashMap::new(),
            photos: &photos,
            editing: false,
            find: None,
            layout: self.chat.layout,
            anchor: None,
            rise: None,
            user_accent: false,
            reconnecting: false,
            history: false,
            appear: minicode_ui::motion::still(cx).is_none(),
            shown_tasks: None,
        };
        let uncertain_ids: HashSet<&str> = host
            .session
            .uncertain_queue_ids
            .iter()
            .map(String::as_str)
            .collect();
        let mut seen = HashSet::new();
        let mut rows = Vec::new();
        let mut talks = Vec::new();
        let mut discards = HashMap::new();
        let mut held: Vec<(String, usize)> = Vec::new();
        for message in host.session.queued_messages.iter() {
            let id = message.id.clone();
            let uncertain = uncertain_ids.contains(id.as_str());
            let steering = is_agent_steer(
                message.follow_up,
                &message.agent_messages,
                host.session.busy,
            ) && !uncertain;
            let shown: Vec<_> = message
                .agent_messages
                .iter()
                .enumerate()
                .filter(|(_, envelope)| {
                    if let Some(delivery) = envelope.delivery_id.as_deref()
                        && (self.transcript.has_agent_delivery(delivery, true)
                            || !seen.insert(delivery))
                    {
                        return false;
                    }
                    let waits_unhindered = !uncertain && !paused;
                    let on_its_row = steering
                        || (waits_unhindered && envelope.kind == AgentMessageKind::Attention);
                    !(!is_incoming_message(envelope)
                        && sticky_note_delivery_id(envelope).is_none()
                        && on_its_row
                        && is_report(envelope.kind)
                        && self.transcript.has_child_row(&envelope.from))
                })
                .collect();
            if shown.is_empty() {
                continue;
            }
            let queued_state = if uncertain {
                PendingAgentState::Uncertain
            } else if paused && !steering {
                PendingAgentState::Paused
            } else if !steering {
                PendingAgentState::Queued
            } else {
                PendingAgentState::AwaitingAcceptance
            };
            let mut talked = false;
            for (index, envelope) in shown {
                if let Some(note_id) = sticky_note_delivery_id(envelope) {
                    rows.extend(self.transcript.unplaced_sticky_answer(note_id, &paint));
                    continue;
                }
                let message_id = queued_bubble_id(&id, index, envelope);
                if !is_incoming_message(envelope) {
                    rows.push(self.pending_agent_envelope(&message_id, envelope, look, window, cx));
                    continue;
                }
                talked = true;
                talks.push(Talk {
                    id: message_id,
                    message: envelope,
                    turn: None,
                    state: Some(
                        if queued_state == PendingAgentState::Queued
                            && envelope.policy == Some(DeliveryPolicy::Passive)
                        {
                            PendingAgentState::PassiveNextTurn
                        } else {
                            queued_state
                        },
                    ),
                    alone: uncertain.then(|| id.clone()),
                });
            }
            let count = message.agent_messages.len();
            if uncertain {
                let discard = self.discard_queued(
                    format!("discard-pending-agent-{id}"),
                    &[(id.clone(), count)],
                    theme,
                    cx,
                );
                if talked {
                    discards.insert(id, discard);
                } else {
                    rows.push(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(16.))
                            .text_step(PX_12)
                            .text_color(theme.text_tertiary)
                            .child(PendingAgentState::Uncertain.label())
                            .children(discard.button)
                            .children(discard.error)
                            .into_any_element(),
                    );
                }
            } else if paused && !steering {
                held.push((id, count));
            }
        }
        for message in &host.session.pending_agent_messages {
            let Some(delivery) = message.delivery_id.as_deref() else {
                continue;
            };
            if self.transcript.has_agent_delivery(delivery, false) || !seen.insert(delivery) {
                continue;
            }
            if let Some(note_id) = sticky_note_delivery_id(message) {
                rows.extend(self.transcript.unplaced_sticky_answer(note_id, &paint));
                continue;
            }
            if !is_incoming_message(message) {
                continue;
            }
            talks.push(Talk {
                id: format!("agent-message:{delivery}"),
                message,
                turn: None,
                state: Some(if message.policy == Some(DeliveryPolicy::Passive) {
                    PendingAgentState::PassiveNextTurn
                } else if paused {
                    PendingAgentState::Paused
                } else if host.session.busy {
                    PendingAgentState::AwaitingAcceptance
                } else {
                    PendingAgentState::Queued
                }),
                alone: None,
            });
        }
        let unread = talks
            .iter()
            .any(|talk| talk.state != Some(PendingAgentState::Uncertain));
        let heading = if paused && (unread || !held.is_empty()) {
            let discard = (!held.is_empty())
                .then(|| self.discard_queued(PAUSED_DISCARD.to_owned(), &held, theme, cx));
            let (button, error) =
                discard.map_or((None, None), |discard| (discard.button, discard.error));
            Some(
                div()
                    .child(talk_heading(QUEUE_PAUSED, button, theme))
                    .children(error)
                    .into_any_element(),
            )
        } else {
            (unread && !self.transcript.ends_with_waiting_talks())
                .then(|| talk_heading(UNREAD, None, theme))
        };
        let (above, heading) = if talks.is_empty() {
            (heading, None)
        } else {
            (None, heading)
        };
        let talks = self
            .transcript
            .agent_talks(talks, heading, &mut discards, &paint);
        let mut shown = Vec::new();
        shown.extend(above.map(|heading| div().px(px(16.)).child(heading).into_any_element()));
        shown.extend(rows);
        shown.extend(talks.map(|talks| {
            div()
                .debug_selector(|| "pending-agent-messages".to_owned())
                .child(talks)
                .into_any_element()
        }));
        shown
    }

    fn discard_queued(
        &self,
        selector: String,
        queued: &[(String, usize)],
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Discard {
        let own = self.composer.clone();
        let (mut pending, mut errors) = (false, Vec::new());
        for (id, _) in queued {
            let (sending, error) = own.read(cx).pending_queue_status(id, cx);
            pending |= sending;
            errors.extend(error.filter(|error| !errors.contains(error)));
        }
        let disabled = pending || !crate::settings::remaining::online(&self.machine, cx);
        let ids: Vec<String> = queued.iter().map(|(id, _)| id.clone()).collect();
        let count = queued.iter().map(|(_, count)| count).sum();
        let error = (!errors.is_empty()).then(|| {
            div()
                .id(format!("{selector}-error"))
                .role(gpui::Role::Alert)
                .text_step(PX_12)
                .text_color(theme.failed)
                .child(errors.join(" "))
                .into_any_element()
        });
        let button =
            crate::notice::cards::button(selector, discard_label(count), false, disabled, cx)
                .on_click(move |_, window, cx| {
                    let window = window.window_handle();
                    own.update(cx, |composer, cx| {
                        for id in &ids {
                            composer.discard_pending_queue(id, window, cx);
                        }
                    })
                })
                .into_any_element();
        Discard {
            button: Some(button),
            error,
        }
    }

    fn pending_agent_envelope(
        &self,
        id: &str,
        envelope: &AgentMessage,
        look: &Rc<MarkdownLook>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let colors = *minicode_ui::theme(cx);
        let theme = &colors;
        let report = is_report(envelope.kind);
        let sender = self.transcript.senders().get(&envelope.from);
        let title = envelope
            .automation
            .as_ref()
            .map(|automation| automation.name.clone())
            .or_else(|| sender.map(|sender| sender.title.clone()))
            .unwrap_or_else(|| crate::transcript::ANOTHER_SESSION.into());
        let open = window.use_keyed_state(SharedString::from(format!("{id}-open")), cx, |_, _| {
            Cell::new(false)
        });
        let expanded = open.read(cx).get();
        let session = sender.map(|sender| sender.row_id.clone());
        let automation = envelope
            .automation
            .as_ref()
            .map(|automation| automation.id.clone());
        let mut signature = div()
            .id(SharedString::from(format!("{id}-sender")))
            .group(SharedString::from(id))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_step(PX_12)
            .text_color(theme.text_tertiary)
            .child(crate::activity::signature_pill(
                id,
                None,
                Some(title),
                report || session.is_some() || automation.is_some(),
                theme,
            ));
        if report && let Some(status) = report_status(envelope) {
            signature = signature.child(
                div()
                    .text_color(if status.failed {
                        theme.failed
                    } else {
                        theme.text_tertiary
                    })
                    .child(status.label),
            );
        }
        signature = signature
            .cursor_pointer()
            .on_click(cx.listener(move |_, _, _, cx| {
                if let Some(id) = &automation {
                    cx.emit(SessionEvent::OpenAutomation(id.clone()));
                } else if let Some(id) = &session {
                    cx.emit(SessionEvent::OpenSession(id.clone()));
                } else if report {
                    open.update(cx, |state, cx| {
                        state.set(!state.get());
                        cx.notify();
                    });
                }
            }));
        let mut row = div()
            .flex()
            .flex_col()
            .items_start()
            .px(px(16.))
            .gap(px(4.))
            .child(signature);
        if !report || expanded {
            let mut body = div()
                .max_w(px(576.))
                .min_w_0()
                .rounded(RADIUS_DESKTOP.lg)
                .px(px(12.))
                .py(px(8.))
                .text_color(theme.text)
                .bg(if report {
                    theme.fill_control
                } else {
                    theme.link_tint
                });
            if report {
                body = body.border_1().border_color(theme.stroke_control).child(
                    Markdown::new(
                        SharedString::from(format!("{id}-body")),
                        minicode_markdown::Document::new(&envelope.body)
                            .blocks()
                            .to_vec(),
                        look.clone(),
                    )
                    .on_code_path(cx.listener(|_, path: &CodePath, _, cx| {
                        cx.emit(SessionEvent::OpenFile(path.clone()))
                    }))
                    .on_inline_code_path(cx.listener(|view, path: &CodePath, _, cx| {
                        view.open_inline_file(path, cx);
                    }))
                    .on_path_menu({
                        let view = cx.weak_entity();
                        move |path: &CodePath, position, window, cx| {
                            let _ = view.update(cx, |view, cx| {
                                view.file_menu = Some((path.clone(), position, window.focused(cx)));
                                cx.notify();
                            });
                        }
                    })
                    .link_root(self.transcript.link_root().0, self.transcript.link_root().1),
                );
            } else {
                body = body
                    .rounded_tl(RADIUS_DESKTOP.xs)
                    .child(envelope.body.clone());
            }
            row = row.child(body);
        }
        row.into_any_element()
    }
}

#[cfg(test)]
impl SessionView {
    pub(crate) fn stage_agent_delivery(
        &mut self,
        edit: impl FnOnce(&mut minicode_connection::minicode_protocol::sessions::HostSession),
        cx: &mut Context<Self>,
    ) {
        let mut host = self.live.value().expect("served conversation").clone();
        edit(&mut host);
        self.step(
            Ok(Step::Snapshot {
                data: minicode_connection::minicode_protocol::sessions::SessionSync::Snapshot {
                    value: host,
                    window: None,
                },
                cursor: "agent-delivery-fixture".into(),
            }),
            cx,
        );
    }
}

#[cfg(test)]
mod tests;
