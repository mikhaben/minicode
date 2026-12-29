use super::*;
use crate::transcript::{
    PendingAgentState, has_pending_agent_messages, is_incoming_message, queued_bubble_id,
    sticky_note_delivery_id,
};
use gpui::Pixels;
use minicode_app_client::rules::{
    agent_rows::report_status,
    session_turns::{is_agent_steer, is_report},
};
use minicode_connection::minicode_protocol::sessions::{AgentMessage, DeliveryPolicy, QueueStatus};
use minicode_ui::markdown::Markdown;
use minicode_ui::type_scale::{PX_12, PX_14, TypeScaled};
use std::cell::Cell;
use std::collections::HashSet;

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
                    !(!is_incoming_message(envelope)
                        && sticky_note_delivery_id(envelope).is_none()
                        && steering
                        && is_report(envelope.kind)
                        && self.transcript.has_child_row(&envelope.from))
                })
                .collect();
            if shown.is_empty() {
                continue;
            }
            let has_non_incoming_report = shown.iter().any(|(_, envelope)| {
                !is_incoming_message(envelope) && sticky_note_delivery_id(envelope).is_none()
            });
            let has_incoming_packet = shown.iter().any(|(_, envelope)| {
                sticky_note_delivery_id(envelope).is_none() && is_incoming_message(envelope)
            });
            let queued_state = if uncertain {
                PendingAgentState::Uncertain
            } else if paused && !steering {
                PendingAgentState::Paused
            } else if !steering {
                PendingAgentState::Queued
            } else {
                PendingAgentState::AwaitingAcceptance
            };
            let discardable = uncertain || (paused && !steering);
            let has_sticky_answer = shown
                .iter()
                .any(|(_, envelope)| sticky_note_delivery_id(envelope).is_some());
            let mut rendered_items: Vec<gpui::AnyElement> = Vec::new();
            for (index, envelope) in shown {
                if let Some(note_id) = sticky_note_delivery_id(envelope) {
                    if let Some(qa) = self.transcript.unplaced_sticky_answer(note_id, &paint) {
                        rendered_items.push(qa);
                    }
                    continue;
                }
                let message_id = queued_bubble_id(&id, index, envelope);
                let message_state = if queued_state == PendingAgentState::Queued
                    && envelope.policy == Some(DeliveryPolicy::Passive)
                {
                    PendingAgentState::PassiveNextTurn
                } else {
                    queued_state
                };
                rendered_items.push(if is_incoming_message(envelope) {
                    self.transcript.pending_agent_message(
                        &message_id,
                        envelope,
                        message_state,
                        &paint,
                    )
                } else {
                    self.pending_agent_envelope(&message_id, envelope, !steering, look, window, cx)
                });
            }
            if rendered_items.is_empty() && !(discardable && has_sticky_answer) {
                continue;
            }
            let selector = format!("pending-agent-message-{id}");
            let mut row = div()
                .id(selector.clone())
                .debug_selector(move || selector.clone())
                .flex()
                .flex_col()
                .when(has_non_incoming_report, |row| row.gap(px(6.)).py(px(6.)))
                .text_step(PX_14)
                .text_color(theme.text_secondary)
                .children(rendered_items);
            if discardable {
                let own = self.composer.clone();
                let (pending, error) = own.read(cx).pending_queue_status(&id, cx);
                let disabled = pending || !crate::settings::remaining::online(&self.machine, cx);
                let discard = id.clone();
                let footer = div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(16.))
                    .text_step(PX_12)
                    .text_color(theme.text_tertiary)
                    .when(uncertain && !has_incoming_packet, |row| {
                        row.child("Delivery uncertain")
                    })
                    .child(
                        crate::notice::cards::button(
                            format!("discard-pending-agent-{id}"),
                            "Discard",
                            false,
                            disabled,
                            cx,
                        )
                        .on_click(move |_, window, cx| {
                            let window = window.window_handle();
                            own.update(cx, |composer, cx| {
                                composer.discard_pending_queue(&discard, window, cx)
                            })
                        }),
                    );
                row = row.child(footer).children(error.map(|error| {
                    div()
                        .id(format!("pending-agent-error-{id}"))
                        .role(gpui::Role::Alert)
                        .px(px(16.))
                        .text_color(theme.failed)
                        .child(error)
                }));
            }
            rows.push(row.into_any_element());
        }
        rows.extend(
            host.session
                .pending_agent_messages
                .iter()
                .filter_map(|message| {
                    let delivery = message.delivery_id.as_deref()?;
                    if self.transcript.has_agent_delivery(delivery, false) || !seen.insert(delivery)
                    {
                        return None;
                    }
                    if let Some(note_id) = sticky_note_delivery_id(message) {
                        return self.transcript.unplaced_sticky_answer(note_id, &paint);
                    }
                    if !is_incoming_message(message) {
                        return None;
                    }
                    let state = if message.policy == Some(DeliveryPolicy::Passive) {
                        PendingAgentState::PassiveNextTurn
                    } else if paused {
                        PendingAgentState::Paused
                    } else if host.session.busy {
                        PendingAgentState::AwaitingAcceptance
                    } else {
                        PendingAgentState::Queued
                    };
                    Some(self.transcript.pending_agent_message(
                        &format!("agent-message:{delivery}"),
                        message,
                        state,
                        &paint,
                    ))
                }),
        );
        rows
    }

    fn pending_agent_envelope(
        &self,
        id: &str,
        envelope: &AgentMessage,
        queued: bool,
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
        if report {
            if let Some(status) = report_status(envelope) {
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
            if queued {
                signature = signature.child("Queued");
            }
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
mod tests {
    use super::*;
    use crate::settings::flow_tests::{Fixture, until};
    use minicode_connection::minicode_protocol::sessions::SessionSync;
    use std::sync::Arc;

    struct PendingHost(Entity<SessionView>);
    impl Render for PendingHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }

    #[gpui::test]
    fn an_incoming_uncertain_message_draws_above_an_empty_composer_with_only_discard(
        cx: &mut gpui::TestAppContext,
    ) {
        let fixture = Fixture::new(cx);
        cx.update(minicode_ui::locator::start_locating);
        let input = cx.new(|cx| Composer::new(None, false, fixture.machine.clone(), cx));
        let view = cx.new(|cx| {
            SessionView::new(
                crate::drafts::DraftKey {
                    environment_id: "local".into(),
                    session_id: "session-rich".into(),
                },
                "session-rich".into(),
                input,
                fixture.machine.clone(),
                Rc::new(Clock::system()),
                cx,
            )
        });
        until(cx, "served conversation", |cx| {
            view.read(cx).live.value().is_some()
        });
        view.update(cx, |view, cx| {
            let mut host = view.live.value().expect("served session").clone();
            host.session.blocks.clear();
            host.session.queued_messages[0].agent_messages = vec![serde_json::from_value(serde_json::json!({
                "version": 1, "kind": "task", "from": "unknown-sender", "to": "session-rich", "body": "Review the waiting work"
            })).expect("incoming task")];
            host.session.uncertain_queue_ids = vec!["queued-demo".into()];
            view.step(Ok(Step::Snapshot { data: SessionSync::Snapshot { value: host, window: None }, cursor: "incoming-fixture".into() }), cx);
        });
        let (_, cx) = cx.add_window_view(|_, _| PendingHost(view));
        cx.run_until_parked();
        minicode_launch::testing::render_frame(cx);
        let pending = cx
            .debug_bounds("pending-agent-message-queued-demo")
            .expect("incoming message is drawn even without transcript blocks");
        let composer = cx.read(|cx| {
            minicode_ui::locator::find(
                minicode_ui::locator::located(cx),
                &minicode_ui::locator::Find::Label(crate::composer::PLACEHOLDER.trim_end().into()),
                None,
            )
            .expect("empty conversation composer")
            .bounds
        });
        assert!(pending.bottom() <= composer.top());
        cx.read(|cx| {
            for id in [
                "edit-backend-queued-demo",
                "steer-backend-queued-demo",
                "remove-backend-queued-demo",
                "resume-backend-queue",
            ] {
                assert!(
                    minicode_ui::locator::find(
                        minicode_ui::locator::located(cx),
                        &minicode_ui::locator::Find::Id(id.into()),
                        None
                    )
                    .is_none(),
                    "incoming uncertain messages cannot use {id}"
                );
            }
        });
        let discard = cx
            .debug_bounds("discard-pending-agent-queued-demo")
            .expect("explicit uncertain-agent discard");
        cx.simulate_click(discard.center(), gpui::Modifiers::none());
        until(cx, "incoming discard reaches the machine", |_| {
            !fixture.calls("sessions.queue.remove").is_empty()
        });
        assert_eq!(
            fixture.calls("sessions.queue.remove")[0]["params"]["queueId"],
            "queued-demo"
        );
        assert!(fixture.calls("sessions.queue.update").is_empty());
        assert!(fixture.calls("sessions.queue.steer").is_empty());
    }

    #[gpui::test]
    fn an_incoming_task_uses_the_user_ghost_outline_and_a_child_outcome_stays_on_its_row(
        cx: &mut gpui::TestAppContext,
    ) {
        let fixture = Fixture::new(cx);
        let input = cx.new(|cx| Composer::new(None, false, fixture.machine.clone(), cx));
        let view = cx.new(|cx| {
            SessionView::new(
                crate::drafts::DraftKey {
                    environment_id: "local".into(),
                    session_id: "session-rich".into(),
                },
                "session-rich".into(),
                input,
                fixture.machine.clone(),
                Rc::new(Clock::system()),
                cx,
            )
        });
        until(cx, "served conversation", |cx| {
            view.read(cx).live.value().is_some()
        });
        view.update(cx, |view, cx| {
            let mut host = view.live.value().expect("served session").clone();
            host.session.blocks.clear();
            host.session.busy = true;
            let mut steer = host.session.queued_messages[0].clone();
            steer.id = "queued-steer".into();
            steer.follow_up = Some(minicode_connection::minicode_protocol::settings::FollowUpBehavior::Steer);
            steer.agent_messages = vec![serde_json::from_value(serde_json::json!({
                "version": 1, "kind": "outcome", "status": "settled", "from": "child-1",
                "to": "session-rich", "body": "Finished the review"
            })).expect("a report")];
            host.session.queued_messages[0].agent_messages = vec![serde_json::from_value(serde_json::json!({
                "version": 1, "kind": "task", "from": "unknown-sender", "to": "session-rich", "body": "Review the waiting work"
            })).expect("incoming task")];
            host.session.queued_messages.push(steer);
            view.step(Ok(Step::Snapshot { data: SessionSync::Snapshot { value: host, window: None }, cursor: "incoming-fixture".into() }), cx);
            view.transcript.set_child_agents(vec![crate::transcript::ChildAgent {
                row: minicode_app_client::rules::agent_tree::AgentTreeRow {
                    id: "child-1".into(),
                    title: "Reviewer".into(),
                    created_at: 0,
                    parent_session_id: Some("session-rich".into()),
                    mascot: None,
                    cwd: "/tmp".into(),
                    project_id: None,
                    harness: None,
                    fields: Default::default(),
                },
            }]);
        });
        let (_, cx) = cx.add_window_view(|_, _| PendingHost(view));
        cx.run_until_parked();
        minicode_launch::testing::render_frame(cx);
        assert!(
            cx.debug_bounds("pending-agent-message-queued-steer")
                .is_none(),
            "the child's row already carries its steering report"
        );
        let task = cx
            .debug_bounds("pending-agent-message-queued-demo")
            .expect("the incoming task is drawn");
        let ghost = cx
            .debug_bounds("bubble-pending-envelope-queued-demo-0-pending")
            .expect("an incoming task uses the sent-user ghost outline");
        assert!(task.contains(&ghost.center()));
    }

    #[gpui::test]
    fn a_passive_finding_reconciles_queue_and_transcript_by_delivery_id(
        cx: &mut gpui::TestAppContext,
    ) {
        let fixture = Fixture::new(cx);
        cx.update(minicode_ui::locator::start_locating);
        let input = cx.new(|cx| Composer::new(None, false, fixture.machine.clone(), cx));
        let view = cx.new(|cx| {
            SessionView::new(
                crate::drafts::DraftKey {
                    environment_id: "local".into(),
                    session_id: "session-rich".into(),
                },
                "session-rich".into(),
                input,
                fixture.machine.clone(),
                Rc::new(Clock::system()),
                cx,
            )
        });
        until(cx, "served conversation", |cx| {
            view.read(cx).live.value().is_some()
        });
        let finding: AgentMessage = serde_json::from_value(serde_json::json!({
            "version": 1, "kind": "notice", "coordination": "finding", "deliveryId": "finding", "policy": "passive",
            "from": "worker", "to": "session-rich", "body": "Found the missing retry."
        })).expect("passive finding");
        let question: AgentMessage = serde_json::from_value(serde_json::json!({
            "version": 1, "kind": "notice", "coordination": "question", "deliveryId": "question",
            "from": "worker", "to": "session-rich", "body": "Which target should I use?"
        }))
        .expect("pending question");
        view.update(cx, |view, cx| {
            view.set_senders(
                HashMap::from([(
                    "worker".into(),
                    crate::transcript::AgentSender {
                        title: "Test worker".into(),
                        harness: "claude".parse().expect("a harness"),
                        row_id: "worker".into(),
                        running: false,
                    },
                )]),
                cx,
            );
            view.stage_agent_delivery(
                |host| {
                    host.session.blocks.clear();
                    host.session.queued_messages.clear();
                    host.session.busy = false;
                    host.session.queue_status = Some(QueueStatus::Paused);
                    host.session.pending_agent_messages = vec![finding.clone(), question];
                },
                cx,
            );
        });
        let (_, cx) = cx.add_window_view(|_, _| PendingHost(view.clone()));
        minicode_launch::testing::render_frame(cx);
        let ghost = "bubble-agent-message:finding-pending";
        assert!(cx.debug_bounds(ghost).is_some());
        assert!(
            cx.debug_bounds("agent-message:finding-pending-status")
                .is_some()
        );
        assert!(
            cx.debug_bounds("bubble-agent-message:question-pending")
                .is_some()
        );
        assert!(
            cx.debug_bounds("agent-message:question-pending-status")
                .is_some()
        );
        cx.simulate_a11y_activation();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let tree = cx
            .update(|window, _| minicode_ui::a11y::Tree::read(window))
            .expect("reader tree");
        assert!(
            tree.controls()
                .iter()
                .any(|c| c.role == "Status" && c.name == "Passive \u{b7} next turn")
        );
        assert!(
            tree.controls()
                .iter()
                .any(|c| c.role == "Status" && c.name == "Paused")
        );
        assert!(
            !tree
                .controls()
                .iter()
                .any(|c| c.role == "Status" && c.name == "Queued for next turn")
        );
        assert!(cx.debug_bounds("discard-pending-agent-finding").is_none());
        assert!(cx.debug_bounds("resume-backend-queue").is_none());

        view.update_in(cx, |view, _, cx| {
            view.stage_agent_delivery(
                |host| {
                    host.session.queue_status = None;
                },
                cx,
            )
        });
        minicode_launch::testing::render_frame(cx);
        let unpaused_tree = cx
            .update(|window, _| minicode_ui::a11y::Tree::read(window))
            .expect("reader tree");
        assert!(
            unpaused_tree
                .controls()
                .iter()
                .any(|c| c.role == "Status" && c.name == "Passive \u{b7} next turn")
        );
        assert!(
            unpaused_tree
                .controls()
                .iter()
                .any(|c| c.role == "Status" && c.name == "Queued for next turn")
        );

        view.update_in(cx, |view, _, cx| {
            view.stage_agent_delivery(
                |host| {
                    host.session.queue_status = Some(QueueStatus::Paused);
                },
                cx,
            )
        });
        minicode_launch::testing::render_frame(cx);

        view.update_in(cx, |view, _, cx| {
            view.stage_agent_delivery(
                |host| {
                    host.session.parent_session_id = Some("parent".into());
                    host.session.queued_messages.push(serde_json::from_value(serde_json::json!({
                "id": "real-queue", "text": "raw harness envelope", "agentMessages": [finding]
            })).expect("a queued finding"));
                    host.session.uncertain_queue_ids = vec!["real-queue".into()];
                },
                cx,
            )
        });
        minicode_launch::testing::render_frame(cx);
        assert!(cx.debug_bounds(ghost).is_some());
        let uncertain_tree = cx
            .update(|window, _| minicode_ui::a11y::Tree::read(window))
            .expect("reader tree");
        assert_eq!(
            uncertain_tree
                .controls()
                .iter()
                .filter(|c| c.role == "Status" && c.name == "Delivery uncertain")
                .count(),
            1
        );
        assert!(
            cx.debug_bounds("discard-pending-agent-real-queue")
                .is_some()
        );
        assert!(
            cx.debug_bounds("bubble-agent-message:question-pending")
                .is_some()
        );

        view.update_in(cx, |view, _, cx| {
            view.stage_agent_delivery(
                |host| {
                    host.session.blocks = vec![
                        Arc::new(Block::User(UserBlock {
                            id: "uncertain-steer".into(),
                            text: "an earlier raw envelope".into(),
                            dispatched_at: Some(50),
                            agent_messages: vec![finding.clone()],
                            ..UserBlock::default()
                        })),
                        Arc::new(Block::User(UserBlock {
                            id: "accepted-steer".into(),
                            text: "raw harness envelope".into(),
                            accepted_at: Some(100),
                            agent_messages: vec![finding.clone(), finding],
                            ..UserBlock::default()
                        })),
                    ];
                },
                cx,
            )
        });
        minicode_launch::testing::render_frame(cx);
        assert!(cx.debug_bounds(ghost).is_none());
        assert!(
            cx.debug_bounds("agent-message:finding-pending-status")
                .is_none()
        );
        assert!(
            cx.debug_bounds("discard-pending-agent-real-queue")
                .is_none()
        );
        assert!(cx.debug_bounds("bubble-agent-message:finding").is_some());
        assert!(
            cx.debug_bounds("bubble-agent-message:question-pending")
                .is_some()
        );
        let sender = cx
            .debug_bounds("agent-message:finding-sender")
            .expect("accepted sender");
        let body = cx
            .debug_bounds("bubble-agent-message:finding")
            .expect("accepted finding");
        assert_eq!(sender.left(), body.left());
        assert!(sender.bottom() <= body.top());
        cx.update(|window, cx| {
            let frame = minicode_ui::locator::fresh_frame(window, cx);
            assert!(
                minicode_ui::locator::find(
                    &frame,
                    &minicode_ui::locator::Find::Id("agent-message:finding-sender".into()),
                    None,
                )
                .is_some()
            );
        });
    }

    #[gpui::test]
    fn live_and_after_status_lines_stay_below_pending_and_steered_incoming_agent_messages(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::transcript::{AFTER_LINE, HeadAgent, LIVE_LINE};
        use minicode_connection::minicode_protocol::sessions::{
            LatestTurn, SessionStatus, TurnState,
        };
        use minicode_ui::OrbState;

        let fixture = Fixture::new(cx);
        let input = cx.new(|cx| Composer::new(None, false, fixture.machine.clone(), cx));
        let view = cx.new(|cx| {
            SessionView::new(
                crate::drafts::DraftKey {
                    environment_id: "local".into(),
                    session_id: "session-rich".into(),
                },
                "session-rich".into(),
                input,
                fixture.machine.clone(),
                Rc::new(Clock::system()),
                cx,
            )
        });
        until(cx, "served conversation", |cx| {
            view.read(cx).live.value().is_some()
        });
        let finding: AgentMessage = serde_json::from_value(serde_json::json!({
            "version": 1,
            "kind": "notice",
            "coordination": "finding",
            "deliveryId": "bench-finding",
            "from": "bench-worker",
            "to": "session-rich",
            "body": "spark-dec9-repair status: gateway path restored 07:56Z."
        }))
        .expect("worker finding");
        let running_prompt = Arc::new(Block::User(UserBlock {
            id: "u1".into(),
            text: "Correction review complete.".into(),
            started_at: Some(1_000),
            accepted_at: Some(1_000),
            turn: Some(LatestTurn {
                run_id: "run-1".into(),
                state: TurnState::Running,
                dispatched_at: Some(1_000),
                accepted_at: Some(1_000),
                ..LatestTurn::default()
            }),
            ..UserBlock::default()
        }));
        let running_tool: Arc<Block> = Arc::new(
            serde_json::from_value(serde_json::json!({
                "role": "tool",
                "id": "tool-1",
                "title": "Bash",
                "kind": "execute",
                "status": "running",
                "preview": { "kind": "shell", "command": "pnpm test" }
            }))
            .expect("running tool block"),
        );

        let set_running_worker = |view: &mut SessionView| {
            view.transcript.set_head_agents(vec![HeadAgent {
                target: Some(crate::transcript::AgentTarget::Session(
                    "bench-worker".into(),
                )),
                name: "Spark concurrency benchmarks".into(),
                state: OrbState::Working,
                question: false,
                reason: None,
                failed_at: None,
            }]);
        };

        view.update(cx, |view, cx| {
            view.set_senders(
                HashMap::from([(
                    "bench-worker".into(),
                    crate::transcript::AgentSender {
                        title: "Spark concurrency benchmarks".into(),
                        harness: "codex".parse().expect("a harness"),
                        row_id: "bench-worker".into(),
                        running: true,
                    },
                )]),
                cx,
            );
            view.stage_agent_delivery(
                |host| {
                    host.status = SessionStatus::Running;
                    host.run_id = Some("run-1".into());
                    host.session.busy = true;
                    host.session.background_agents = 1;
                    host.session.queued_messages.clear();
                    host.session.blocks = vec![running_prompt.clone(), running_tool.clone()];
                    host.session.pending_agent_messages = vec![finding.clone()];
                },
                cx,
            );
            set_running_worker(view);
        });
        let (_, cx) = cx.add_window_view(|_, _| PendingHost(view.clone()));
        minicode_launch::testing::render_frame(cx);

        let ghost_selector = "bubble-agent-message:bench-finding-pending";
        let pending_ghost = cx
            .debug_bounds(ghost_selector)
            .expect("queued/pending ghost agent bubble");
        let live_line = cx.debug_bounds(LIVE_LINE).expect("running status line");
        assert!(
            pending_ghost.bottom() <= live_line.top(),
            "pending ghost bubble {pending_ghost:?} should draw above live status line {live_line:?}"
        );

        view.update_in(cx, |view, _, cx| {
            view.stage_agent_delivery(
                |host| {
                    host.session.blocks = vec![
                        running_prompt.clone(),
                        running_tool.clone(),
                        Arc::new(Block::User(UserBlock {
                            id: "steer-1".into(),
                            text: "raw harness envelope".into(),
                            dispatched_at: Some(1_100),
                            accepted_at: None,
                            agent_messages: vec![finding.clone()],
                            ..UserBlock::default()
                        })),
                    ];
                },
                cx,
            );
        });
        minicode_launch::testing::render_frame(cx);
        let steered_ghost = cx
            .debug_bounds(ghost_selector)
            .expect("unacknowledged steered ghost agent bubble");
        let live_line = cx
            .debug_bounds(LIVE_LINE)
            .expect("running status line after unacknowledged steer");
        assert!(
            steered_ghost.bottom() <= live_line.top(),
            "steered ghost bubble {steered_ghost:?} should draw above live status line {live_line:?}"
        );

        view.update_in(cx, |view, _, cx| {
            view.stage_agent_delivery(
                |host| {
                    host.session.blocks = vec![
                        running_prompt.clone(),
                        running_tool.clone(),
                        Arc::new(Block::User(UserBlock {
                            id: "steer-1".into(),
                            text: "raw harness envelope".into(),
                            dispatched_at: Some(1_100),
                            accepted_at: Some(1_150),
                            agent_messages: vec![finding.clone()],
                            ..UserBlock::default()
                        })),
                    ];
                },
                cx,
            );
        });
        minicode_launch::testing::render_frame(cx);
        let accepted_bubble = cx
            .debug_bounds("bubble-agent-message:bench-finding")
            .expect("acknowledged steered agent bubble");
        let live_line = cx
            .debug_bounds(LIVE_LINE)
            .expect("running status line after acknowledged steer");
        assert!(
            accepted_bubble.bottom() <= live_line.top(),
            "acknowledged steer bubble {accepted_bubble:?} should draw above live status line {live_line:?}"
        );

        view.update_in(cx, |view, _, cx| {
            view.stage_agent_delivery(
                |host| {
                    host.status = SessionStatus::Idle;
                    host.run_id = None;
                    host.session.busy = false;
                    host.session.background_agents = 1;
                    host.session.blocks = vec![
                        Arc::new(Block::User(UserBlock {
                            id: "u1".into(),
                            text: "Correction review complete.".into(),
                            started_at: Some(1_000),
                            accepted_at: Some(1_000),
                            duration_ms: Some(900),
                            turn: Some(LatestTurn {
                                run_id: "run-1".into(),
                                state: TurnState::Settled,
                                dispatched_at: Some(1_000),
                                accepted_at: Some(1_000),
                                ended_at: Some(1_900),
                                ..LatestTurn::default()
                            }),
                            ..UserBlock::default()
                        })),
                        Arc::new(
                            serde_json::from_value(serde_json::json!({
                                "role": "assistant",
                                "id": "a1",
                                "text": "Waiting on benchmarks."
                            }))
                            .expect("assistant reply"),
                        ),
                    ];
                    host.session.pending_agent_messages = vec![finding.clone()];
                },
                cx,
            );
            set_running_worker(view);
        });
        minicode_launch::testing::render_frame(cx);
        let passive_ghost = cx
            .debug_bounds(ghost_selector)
            .expect("passive ghost bubble while child works");
        let after_line = cx
            .debug_bounds(AFTER_LINE)
            .expect("working subagent status line after settled turn");
        assert!(
            passive_ghost.bottom() <= after_line.top(),
            "passive ghost bubble {passive_ghost:?} should draw above working-subagent after line {after_line:?}"
        );
    }
}
