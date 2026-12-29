use super::*;
use crate::composer::pill::PILL_RADIUS;
use commands::Action;
use gpui::{Animation, AnimationExt, IntoElement, Render, Window, div, prelude::*, px};
use minicode_app_client::rules::follow_up::{can_steer, force_steerable};
use minicode_app_client::rules::requests::running_turn_harness;
use minicode_connection::minicode_protocol::sessions::{QueuePause, QueueStatus};
use minicode_theme::SHADOW_FLOAT;
use minicode_ui::a11y::Named;
use minicode_ui::tooltip::tooltip;
use minicode_ui::{Icon, IconButton, icon::HugeIcon};

pub(super) use super::button::queue_button;

pub const EDITING_IN_COMPOSER: &str = "Editing in composer";
use minicode_ui::type_scale::{PX_12, PX_12_5, PX_14, TypeScaled};

impl Queue {
    pub(super) fn card_visible(&self) -> bool {
        self.source
            .session
            .queued_messages
            .iter()
            .any(|message| message.agent_messages.is_empty())
            || !self.waiting_rows().is_empty()
            || self.edit.as_ref().is_some_and(|edit| !edit.in_composer)
            || self.note.is_some()
            || self.failures.keys().any(|id| {
                !self
                    .source
                    .session
                    .queued_messages
                    .iter()
                    .any(|row| &row.id == id)
            })
            || (self.source.session.queue_status == Some(QueueStatus::Paused)
                && self.source.session.queued_messages.iter().any(|message| {
                    !message.agent_messages.is_empty()
                        && (self.uncertain_message(&message.id)
                            || !minicode_app_client::rules::session_turns::is_agent_steer(
                                message.follow_up,
                                &message.agent_messages,
                                self.source.session.busy,
                            ))
                }))
    }
}

impl Render for Queue {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.watch_editor_visibility(window, cx);
        let look = *minicode_ui::theme(cx);
        let now = self.settle_drag(cx);
        let messages = self.shown_messages();
        let paused = self.source.session.queue_status == Some(QueueStatus::Paused);
        let uncertain = !self.source.session.uncertain_queue_ids.is_empty();
        let ids: Vec<_> = messages.iter().map(|message| message.id.clone()).collect();
        let steering = self.steering_rows();
        let compacting = is_compacting_session(&self.source);
        let own: Vec<_> = messages
            .iter()
            .filter(|message| message.agent_messages.is_empty())
            .cloned()
            .collect();
        let draggable = self.draggable(cx);
        let online = self.online(cx);
        let mut card = div()
            .id("backend-message-queue")
            .debug_selector(|| "backend-message-queue".into())
            .pb(px(6.))
            .text_step(PX_12)
            .text_color(look.text_tertiary)
            .flex()
            .flex_col()
            .gap(drag::ROW_GAP)
            .children(self.drag_listeners(cx));
        if paused {
            let label = if uncertain {
                "Queue paused: discard the uncertain message to resume"
            } else {
                match self.source.session.queue_pause {
                    Some(QueuePause::Edit) => "Queue paused",
                    Some(QueuePause::Refused) => {
                        "Queue paused because the harness didn’t take a message"
                    }
                    _ => "Queue paused because you interrupted",
                }
            };
            let mut row = div()
                .flex()
                .min_h(px(32.))
                .items_center()
                .gap(px(8.))
                .border_b_1()
                .border_color(look.stroke_control)
                .child(Icon::new(HugeIcon::Pause, px(14.), look.text_tertiary))
                .child(div().flex_1().min_w_0().truncate().child(label));
            if !uncertain {
                row = row.child(
                    queue_button(
                        "resume-backend-queue",
                        "Resume",
                        Some(HugeIcon::Play),
                        false,
                        !online || self.resume_blocked() || self.pending.contains("resume"),
                        cx,
                    )
                    .tooltip(self.resume_tooltip())
                    .on_click(cx.listener(|queue, _, window, cx| {
                        queue.act(Action::Resume, window.window_handle(), cx)
                    })),
                );
            }
            card = card.child(row);
        }
        card = card.children(self.render_sending(true, &look, window, cx));
        for message in &own {
            let id = message.id.clone();
            if let Some(edit) = self.edit.as_ref().filter(|edit| edit.message.id == id)
                && !edit.in_composer
            {
                card = card.child(edit.input.clone());
                continue;
            }
            let forcing = self.forcing.contains(&id);
            let marked = steering.contains(&id) || forcing;
            let sending = forcing || (marked && !compacting);
            let status = if sending { "Steering…" } else { "Queued" };
            let pending = self.pending.contains(&id);
            let movable = draggable.contains(&id);
            let lifted = self.drag.list.lifted() == Some(&id);
            let key = id.clone();
            let pressed = id.clone();
            let gripped = id.clone();
            let mut lead = div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(10.))
                .when(movable, |lead| {
                    lead.cursor_grab()
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(move |queue, event: &gpui::MouseDownEvent, window, cx| {
                                queue.press_row(
                                    &pressed,
                                    event.position.y,
                                    window.window_handle(),
                                    cx,
                                )
                            }),
                        )
                        .on_mouse_up(
                            gpui::MouseButton::Left,
                            cx.listener(|queue, _, window, cx| {
                                queue.drag_released(window.window_handle(), cx)
                            }),
                        )
                })
                .child(
                    div()
                        .id(gpui::SharedString::from(format!("queued-text-{id}")))
                        .debug_selector({
                            let id = id.clone();
                            move || format!("queued-text-{id}")
                        })
                        .min_w_0()
                        .truncate()
                        .when(!message.text.trim().is_empty(), |text| {
                            text.tooltip(tooltip(
                                minicode_app_client::rules::automation_mentions::readable_text(
                                    &message.text,
                                ),
                            ))
                        })
                        .text_step(PX_14)
                        .text_color(look.text_secondary)
                        .child(if message.text.trim().is_empty() {
                            gpui::StyledText::new(format!(
                                "{} attachment{}",
                                message.attachments.len(),
                                if message.attachments.len() == 1 {
                                    ""
                                } else {
                                    "s"
                                }
                            ))
                        } else {
                            first_line_with_mentions(&message.text, look.needs)
                        }),
                );
            if message.attachments.len() > 1 {
                lead = lead.child(files::file_count(&id, &message.attachments, &look));
            } else if let Some(file) = message.attachments.first() {
                lead = lead.child(self.file_chip(&format!("queued-file-{id}-0"), file, window, cx));
            }
            let mut row = div()
                .id(format!("backend-queued-{id}"))
                .debug_selector(move || format!("backend-queued-{key}"))
                .group("backend-queued")
                .relative()
                .flex()
                .min_h(px(40.))
                .items_center()
                .gap(px(10.))
                .pl(px(12.))
                .pr(px(8.))
                .py(px(6.))
                .rounded(px(PILL_RADIUS))
                .border_1()
                .border_color(look.stroke_control)
                .bg(look.surface_raise)
                .when(lifted, |row| {
                    row.bg(look.bg.blend(look.fill_selected))
                        .border_color(look.stroke_strong)
                        .shadow(vec![SHADOW_FLOAT])
                })
                .child(lead)
                .when(movable, |row| {
                    row.child(
                        drag::grip(&id, lifted, &look)
                            .on_mouse_down(
                                gpui::MouseButton::Left,
                                cx.listener(
                                    move |queue, event: &gpui::MouseDownEvent, window, cx| {
                                        queue.press_row(
                                            &gripped,
                                            event.position.y,
                                            window.window_handle(),
                                            cx,
                                        )
                                    },
                                ),
                            )
                            .on_mouse_up(
                                gpui::MouseButton::Left,
                                cx.listener(|queue, _, window, cx| {
                                    queue.drag_released(window.window_handle(), cx)
                                }),
                            ),
                    )
                });
            let recalled = self.edit.as_ref().is_some_and(|edit| edit.message.id == id);
            if recalled {
                row = row.child(
                    div()
                        .id(format!("queue-recalled-{id}"))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(6.))
                        .text_step(PX_12_5)
                        .text_color(look.accent)
                        .child(Icon::new(HugeIcon::Pencil, px(12.), look.accent))
                        .child(EDITING_IN_COMPOSER),
                );
            } else if self.uncertain_message(&id) {
                let saved = message.clone();
                let empty = self
                    .composer
                    .upgrade()
                    .is_some_and(|composer| composer.read(cx).is_empty(cx));
                let count = message.attachments.len();
                let label = if empty {
                    "Discard".into()
                } else if count == 0 {
                    "Copy and discard".into()
                } else if message.text.trim().is_empty() {
                    format!(
                        "Discard {count} attachment{}",
                        if count == 1 { "" } else { "s" }
                    )
                } else {
                    format!(
                        "Copy text, drop {count} attachment{}",
                        if count == 1 { "" } else { "s" }
                    )
                };
                row = row.child("Delivery uncertain").child(
                    queue_button(
                        format!("discard-backend-{id}"),
                        label,
                        None,
                        false,
                        pending || !online,
                        cx,
                    )
                    .on_click(cx.listener(move |queue, _, window, cx| {
                        queue.act(
                            Action::Discard(Box::new(saved.clone())),
                            window.window_handle(),
                            cx,
                        )
                    })),
                );
            } else {
                let steer = id.clone();
                let force = id.clone();
                let remove = id.clone();
                let edited = message.clone();
                let focus = window
                    .use_keyed_state(format!("queue-controls-{id}"), cx, |_, cx| {
                        cx.focus_handle()
                    })
                    .read(cx)
                    .clone();
                let state_key = id.clone();
                let edit_blocked = pending || !online || self.edit.is_some();
                row = row.child(
                    div()
                        .id(format!("queue-state-{id}"))
                        .debug_selector(move || format!("queue-state-{state_key}"))
                        .named(gpui::Role::Status, status)
                        .tooltip(tooltip(format!(
                            "Queue position {} of {}",
                            ids.iter()
                                .position(|queued| queued == &id)
                                .expect("listed queue row")
                                + 1,
                            ids.len()
                        )))
                        .flex_none()
                        .text_step(PX_12_5)
                        .text_color(look.text_faint)
                        .child(status),
                );
                let mut controls = div()
                    .id(format!("backend-controls-{id}"))
                    .track_focus(&focus)
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when(!sending, |controls| {
                        controls.child(
                            div()
                                .when(edit_blocked, |pencil| {
                                    pencil.on_mouse_down(gpui::MouseButton::Left, |_, window, _| {
                                        window.prevent_default()
                                    })
                                })
                                .child(
                                    IconButton::new(
                                        format!("edit-backend-{id}"),
                                        HugeIcon::Pencil,
                                        px(14.),
                                        "Edit queued message",
                                    )
                                    .size(minicode_ui::IconButtonSize::Medium)
                                    .disabled(edit_blocked)
                                    .on_click(cx.listener(
                                        move |queue, _, window, cx| {
                                            queue.begin_edit(
                                                edited.clone(),
                                                window.window_handle(),
                                                cx,
                                            )
                                        },
                                    )),
                                ),
                        )
                    });
                let harness =
                    running_turn_harness(&self.source).unwrap_or(&self.source.session.harness);
                if compacting {
                    if !sending {
                        controls = controls.children(self.front_button(&id, &ids, &steering, cx));
                    }
                } else if self.source.session.busy
                    && !paused
                    && can_steer(harness)
                    && (!marked || !force_steerable(harness))
                {
                    controls = controls.child(
                        queue_button(
                            format!("steer-backend-{id}"),
                            "Steer",
                            None,
                            false,
                            pending || marked || !online,
                            cx,
                        )
                        .filled(true)
                        .tooltip("Send this message into the running turn now")
                        .on_click(cx.listener(
                            move |queue, _, window, cx| {
                                queue.act(Action::Steer(steer.clone()), window.window_handle(), cx)
                            },
                        )),
                    );
                }
                if marked && force_steerable(harness) {
                    controls = controls.child(
                        div()
                            .text_color(look.failed)
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .child(
                                queue_button(
                                    format!("force-backend-{id}"),
                                    if self.forcing.contains(&id) {
                                        "Sending now…"
                                    } else if compacting {
                                        "Stop and send"
                                    } else {
                                        "Force steer"
                                    },
                                    None,
                                    false,
                                    pending || !self.forcing.is_empty() || !online,
                                    cx,
                                )
                                .when(!self.forcing.contains(&id), |button| {
                                    button.tooltip(if compacting {
                                        "Stop compacting and send this message now"
                                    } else {
                                        "Stop the running turn and send this message next"
                                    })
                                })
                                .on_click(cx.listener(
                                    move |queue, _, window, cx| {
                                        queue.act(
                                            Action::Force(force.clone()),
                                            window.window_handle(),
                                            cx,
                                        )
                                    },
                                )),
                            ),
                    );
                }
                if !sending {
                    controls = controls.child(
                        IconButton::new(
                            format!("remove-backend-{id}"),
                            HugeIcon::X,
                            px(14.),
                            "Remove queued message",
                        )
                        .size(minicode_ui::IconButtonSize::Medium)
                        .disabled(pending || !online)
                        .on_click(cx.listener(
                            move |queue, _, window, cx| {
                                queue.act(
                                    Action::Remove(remove.clone()),
                                    window.window_handle(),
                                    cx,
                                )
                            },
                        )),
                    );
                }
                row = row.child(controls);
            }
            let row =
                if self.saved.as_deref() == Some(&id) && minicode_ui::motion::still(cx).is_none() {
                    row.with_animation(
                        format!("queue-saved-{id}"),
                        Animation::new(std::time::Duration::from_millis(1400)),
                        move |row, phase| {
                            let fade = ((phase - 0.3) / 0.7).clamp(0., 1.);
                            let eased =
                                minicode_ui::motion::CubicBezier::new(0., 0., 0.58, 1.).at(fade);
                            row.bg(look.accent.opacity(0.14 * (1. - eased)))
                        },
                    )
                    .into_any_element()
                } else {
                    row.into_any_element()
                };
            let mut unit = div().flex().flex_col().gap(drag::ROW_GAP).child(row);
            if let Some(error) = self.failures.get(&id) {
                let retry = self.uncertain.get(&id).map(|(action, _)| action.clone());
                let mut failure = div()
                    .id(format!("queue-action-error-{id}"))
                    .role(gpui::Role::Alert)
                    .text_color(look.failed)
                    .child(error.clone());
                if let Some(action) = retry {
                    failure = failure.child(
                        queue_button(
                            format!("retry-backend-{id}"),
                            "Retry",
                            None,
                            false,
                            pending || !online,
                            cx,
                        )
                        .on_click(cx.listener(
                            move |queue, _, window, cx| {
                                queue.act(action.clone(), window.window_handle(), cx)
                            },
                        )),
                    );
                }
                unit = unit.child(failure);
            }
            card = card.child(self.drag_unit(&id, unit, now, window));
        }
        card = card.children(self.render_sending(false, &look, window, cx));
        if let Some(edit) = &self.edit
            && edit.gone
            && !edit.in_composer
        {
            card = card.child(edit.input.clone());
        }
        for (id, error) in &self.failures {
            if ids.contains(id) {
                continue;
            }
            let mut failure = div()
                .id(format!("queue-action-error-{id}"))
                .role(gpui::Role::Alert)
                .text_color(look.failed)
                .child(error.clone());
            if let Some((action, _)) = self.uncertain.get(id) {
                let action = action.clone();
                failure = failure.child(
                    queue_button(
                        format!("retry-backend-{id}"),
                        "Retry",
                        None,
                        false,
                        self.pending.contains(id) || !online,
                        cx,
                    )
                    .on_click(cx.listener(move |queue, _, window, cx| {
                        queue.act(action.clone(), window.window_handle(), cx)
                    })),
                );
            }
            card = card.child(failure);
        }
        if let Some(note) = &self.note {
            card = card.child(
                div()
                    .id("queue-notice")
                    .role(gpui::Role::Status)
                    .min_h(px(32.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(Icon::new(HugeIcon::Info, px(14.), look.text_tertiary))
                    .child(note.clone()),
            );
        }
        let visible = self.card_visible();
        div().when(visible, |body| body.child(card))
    }
}

pub(super) fn first_line_mentions(text: &str) -> (String, Vec<std::ops::Range<usize>>) {
    let first = text.lines().next().unwrap_or_default();
    crate::transcript::mentioned(first).map_or_else(
        || (first.to_owned(), Vec::new()),
        |mentioned| {
            let names = mentioned.mentions.into_iter().map(|(range, _)| range);
            (mentioned.display, names.collect())
        },
    )
}

fn first_line_with_mentions(text: &str, mention: gpui::Hsla) -> gpui::StyledText {
    let (shown, names) = first_line_mentions(text);
    gpui::StyledText::new(shown).with_highlights(names.into_iter().map(|range| {
        (
            range,
            gpui::HighlightStyle {
                color: Some(mention),
                ..gpui::HighlightStyle::default()
            },
        )
    }))
}

#[cfg(test)]
mod style_tests {
    use super::*;
    use crate::settings::flow_tests::{Fixture, until};
    use gpui::TestAppContext;
    use minicode_connection::minicode_protocol::sessions::Attachment;
    use std::rc::Rc;

    #[gpui::test]
    fn queued_attachment_follows_text_and_stays_inside_row(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let input = cx.new(|cx| Composer::new(None, false, fixture.machine.clone(), cx));
        let _view = cx.new(|cx| {
            crate::session_view::SessionView::new(
                crate::drafts::DraftKey {
                    environment_id: "local".into(),
                    session_id: "session-rich".into(),
                },
                "session-rich".into(),
                input.clone(),
                fixture.machine.clone(),
                Rc::new(crate::listing::Clock::system()),
                cx,
            )
        });
        until(cx, "queue arrives", |cx| {
            input.read(cx).backend_queue.queue.is_some()
        });
        let queue = input.read_with(cx, |input, _| {
            input.backend_queue.queue.clone().expect("queue")
        });
        let file = serde_json::from_value::<Attachment>(serde_json::json!({
            "path": "/synthetic/note.txt", "name": "note.txt", "kind": "file",
            "mimeType": "text/plain", "size": 3
        }))
        .expect("synthetic attachment");
        queue.update(cx, |queue, cx| {
            queue.source.session.queued_messages[0].text = "Short note".into();
            queue.source.session.queued_messages[0].attachments = vec![file.clone()];
            cx.notify();
        });
        let (_, cx) = cx.add_window_view(|_, _| CountHost(input));
        cx.simulate_a11y_activation();
        minicode_launch::testing::render_frame(cx);
        let text = cx
            .debug_bounds("queued-text-queued-demo")
            .expect("queued text");
        let file = cx
            .debug_bounds("queued-file-queued-demo-0")
            .expect("file face");
        let row = cx
            .debug_bounds("backend-queued-queued-demo")
            .expect("queue row");
        assert!(
            text.size.width <= px(120.),
            "short text must not fill the row: {text:?}"
        );
        assert!(
            file.left() > text.left() && file.left() - text.right() <= px(12.),
            "file must follow text: text={text:?}, file={file:?}"
        );
        assert!(
            file.right() <= row.right(),
            "file must fit row: file={file:?}, row={row:?}"
        );
        queue.update(cx, |queue, cx| {
            queue.outgoing.push(crate::composer::SendingRow {
                id: "outgoing-test".into(),
                text: "Sending a short note".into(),
                attachments: queue.source.session.queued_messages[0].attachments.clone(),
                place: minicode_app_client::rules::follow_up::SentPlace::QueueFirst,
            });
            cx.notify();
        });
        minicode_launch::testing::render_frame(cx);
        let text = cx
            .debug_bounds("sending-text-outgoing-test")
            .expect("sending text");
        let file = cx
            .debug_bounds("sending-file-outgoing-test-0")
            .expect("sending file");
        assert!(
            text.size.width <= px(180.),
            "short sending text must not fill row: {text:?}"
        );
        assert!(
            file.left() - text.right() <= px(12.),
            "sending file must follow text: text={text:?}, file={file:?}"
        );

        queue.update(cx, |queue, cx| {
            queue.source.session.queued_messages[0].text = "A long queued message that must truncate before its attached file rather than pushing that file beyond the queue row at narrower widths. ".repeat(4);
            cx.notify();
        });
        minicode_launch::testing::render_frame(cx);
        let text = cx
            .debug_bounds("queued-text-queued-demo")
            .expect("long text");
        let file = cx
            .debug_bounds("queued-file-queued-demo-0")
            .expect("file face");
        let row = cx
            .debug_bounds("backend-queued-queued-demo")
            .expect("queue row");
        assert!(
            file.left() - text.right() <= px(12.),
            "file must follow truncated text: text={text:?}, file={file:?}"
        );
        assert!(
            file.right() <= row.right(),
            "file must fit row: file={file:?}, row={row:?}"
        );
    }

    #[gpui::test]
    fn three_queued_attachments_render_one_count_instead_of_chips(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let input = cx.new(|cx| Composer::new(None, false, fixture.machine.clone(), cx));
        let _view = cx.new(|cx| {
            crate::session_view::SessionView::new(
                crate::drafts::DraftKey {
                    environment_id: "local".into(),
                    session_id: "session-rich".into(),
                },
                "session-rich".into(),
                input.clone(),
                fixture.machine.clone(),
                Rc::new(crate::listing::Clock::system()),
                cx,
            )
        });
        until(cx, "queue arrives", |cx| {
            input.read(cx).backend_queue.queue.is_some()
        });
        let queue = input.read_with(cx, |input, _| {
            input.backend_queue.queue.clone().expect("queue")
        });
        queue.update(cx, |queue, cx| {
            queue.source.session.queued_messages[0].attachments = (0..3)
                .map(|i| {
                    serde_json::from_value::<Attachment>(serde_json::json!({
                        "path": format!("/synthetic/file-{i}.txt"), "name": format!("file-{i}.txt"),
                        "kind": "file", "mimeType": "text/plain", "size": 3
                    }))
                    .expect("synthetic attachment")
                })
                .collect();
            cx.notify();
        });
        let (_, cx) = cx.add_window_view(|_, _| CountHost(input));
        cx.simulate_a11y_activation();
        minicode_launch::testing::render_frame(cx);
        assert!(cx.debug_bounds("queued-files-queued-demo").is_some());
        for i in 0..3 {
            assert!(
                cx.debug_bounds(format!("queued-file-queued-demo-{i}").leak())
                    .is_none()
            );
        }
        let controls = cx
            .update(|window, _| minicode_ui::a11y::Tree::read(window))
            .expect("queue tree")
            .controls();
        assert_eq!(
            controls
                .iter()
                .filter(|control| control.name == "3 files")
                .count(),
            1
        );
        let text = cx
            .debug_bounds("queued-text-queued-demo")
            .expect("queued text");
        let count = cx
            .debug_bounds("queued-files-queued-demo")
            .expect("file count");
        assert!(
            count.left() - text.right() <= px(12.),
            "count must follow text: text={text:?}, count={count:?}"
        );
    }

    struct CountHost(Entity<Composer>);

    impl Render for CountHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.0.clone()
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "off-screen queue scenarios; set QUEUE_CAPTURE_OUT to an isolated directory"]
    fn capture_queue_states() {
        use minicode_connection::link::ConnectInfo;
        use minicode_connection::machines::Machines;
        use minicode_connection::minicode_protocol::{blobs::*, sessions::*};
        use minicode_launch::{Action, headless::Capture};
        use minicode_ui::locator::Find;
        use std::{cell::RefCell, path::PathBuf, sync::Arc};

        let out = PathBuf::from(std::env::var("QUEUE_CAPTURE_OUT").expect("isolated output"));
        std::fs::create_dir_all(&out).expect("capture directory");
        for (name, count, files, edit, inline, steering) in [
            ("one-queued", 1, 0, false, false, false),
            ("three-queued", 3, 0, false, false, false),
            ("one-file", 1, 1, false, false, false),
            ("several-files", 1, 3, false, false, false),
            ("sending-1-file", 1, 1, false, false, false),
            ("long-text", 2, 1, false, false, false),
            ("attachments", 2, 3, false, false, false),
            ("edit-inline", 2, 0, true, true, false),
            ("edit-inline-1-file", 2, 1, true, true, false),
            ("edit-inline-3-files", 2, 3, true, true, false),
            ("edit-in-composer", 2, 0, true, false, false),
            ("edit-in-composer-1-file", 2, 1, true, false, false),
            ("edit-in-composer-3-files", 2, 3, true, false, false),
            ("steering", 2, 0, false, false, true),
        ] {
            let runtime = minicode_connection::runtime().expect("mock runtime");
            let server = crate::support::serve_manual("demo");
            let control = crate::support::mock_fault::FaultControl::open(runtime.handle(), &server);
            let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="40" height="40" fill="steelblue"/></svg>"#;
            let blob = "10000000-0000-4000-8000-000000000041";
            control.call::<BlobsUpload>(BlobUploadParams {
                id: blob.into(),
                offset: 0,
                size: svg.len() as u64,
                name: "pricing-spec.svg".into(),
                mime_type: "image/svg+xml".into(),
                data: minicode_app_client::rules::blobs::encode_base64(svg),
                app: None,
            });
            let attachments: Vec<Attachment> = serde_json::from_value(serde_json::json!([
                {"blobId":blob,"name":"pricing-spec.svg","kind":"image","mimeType":"image/svg+xml","size":svg.len()},
                {"path":"/synthetic/tiers.csv","name":"tiers.csv","kind":"file","mimeType":"text/csv","size":3},
                {"path":"/synthetic/migration-notes.md","name":"migration-notes.md","kind":"file","mimeType":"text/markdown","size":3}
            ])).expect("synthetic attachments");
            let text = if name == "long-text" {
                "Also update the changelog entry for the pricing fix, mention the new Team tier and annual discount, include the migration note for existing seats, and link the gate run so reviewers can see it passed before the queue advances"
            } else {
                "Also update the changelog entry for the pricing fix"
            };
            control.call::<SessionsQueueUpdate>(SessionQueueUpdateParams {
                session_id: "session-rich".into(),
                queue_id: "queued-demo".into(),
                text: text.into(),
                attachments: Some(
                    attachments[..if name == "attachments" { 1 } else { files }].to_vec(),
                ),
                expected: None,
                app: None,
            });
            for index in 1..count {
                control.call::<SessionsQueue>(SessionQueueParams {
                    session_id: "session-rich".into(),
                    text: if name == "long-text" {
                        "Then rerun the native gate on the integrated head, and if any snapshot diff shows up again, regenerate the baselines on the macOS runner before you push anything".into()
                    } else if index == 1 {
                        "Then rerun the native gate on the integrated head".into()
                    } else {
                        "And post the gate link in the PR".into()
                    },
                    attachments: if name == "attachments" {
                        attachments.clone()
                    } else {
                        Vec::new()
                    },
                    presentation: None,
                    follow_up: Some(
                        minicode_connection::minicode_protocol::settings::FollowUpBehavior::Queue,
                    ),
                    undo_ms: None,
                    app: None,
                });
            }
            let root = tempfile::tempdir().expect("isolated settings");
            let mut capture = Capture::new(minicode_ui::IconAssets);
            capture.app().update(|cx| {
                crate::settings::runtime::init(root.path(), cx);
                minicode_ui::screenshot::enter_capture_mode(cx);
            });
            let slot = Rc::new(RefCell::new(None));
            let staged = slot.clone();
            let handle = runtime.handle().clone();
            let source = Arc::new(ConnectInfo {
                url: server.url.clone(),
                ticket: server.ticket.clone(),
            });
            capture.open(gpui::WindowAppearance::Dark, move |_, cx| {
                let machines = cx.new(|_| Machines::new(handle, crate::app::client_options()));
                let machine = Machine::local(machines, source, cx);
                let input = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
                if inline {
                    input.update(cx, |input, cx| {
                        input.set_text("Check the ledger totals too", cx)
                    });
                }
                let view = cx.new(|cx| {
                    crate::session_view::SessionView::new(
                        crate::drafts::DraftKey {
                            environment_id: "local".into(),
                            session_id: "session-rich".into(),
                        },
                        "session-rich".into(),
                        input.clone(),
                        machine,
                        Rc::new(crate::listing::Clock::system()),
                        cx,
                    )
                });
                *staged.borrow_mut() = Some(input.clone());
                CaptureHost { input, _view: view }
            });
            let input: Entity<Composer> = slot.borrow().as_ref().expect("composer").clone();
            capture
                .until(name, |app| {
                    app.update(|cx| {
                        input
                            .read(cx)
                            .backend_queue
                            .queue
                            .as_ref()
                            .is_some_and(|queue| {
                                queue.read(cx).source.session.queued_messages.len() == count
                            })
                    })
                })
                .expect("queue staged");
            let queue = input.read_with(capture.app(), |input, _| {
                input.backend_queue.queue.clone().expect("queue")
            });
            if edit {
                capture
                    .replay(
                        name,
                        vec![Action::Click(Find::Id("edit-backend-queued-demo".into()))],
                    )
                    .expect("open edit");
                capture
                    .until(name, |app| {
                        app.update(|cx| {
                            queue
                                .read(cx)
                                .edit
                                .as_ref()
                                .is_some_and(|edit| matches!(edit.hold, EditHold::Held { .. }))
                        })
                    })
                    .expect("edit held");
            }
            queue.update(capture.app(), |queue, cx| {
                queue.source.session.busy = true;
                if name == "sending-1-file" {
                    queue.outgoing.push(crate::composer::SendingRow {
                        id: "sending-capture".into(),
                        text: "Send the revised pricing note".into(),
                        attachments: attachments[..1].to_vec(),
                        place: minicode_app_client::rules::follow_up::SentPlace::QueueFirst,
                    });
                }
                if !edit {
                    queue.source.session.queue_status = Some(QueueStatus::Active);
                }
                if steering {
                    queue.steering.insert("queued-demo".into());
                }
                cx.notify();
            });
            input.update(capture.app(), |input, cx| {
                input.busy = true;
                cx.notify();
            });
            capture
                .until("attachment previews", |app| {
                    app.update(|cx| {
                        files == 0
                            || queue.read(cx).images.values().any(|image| {
                                matches!(image, minicode_ui::photos::ImageLoad::Ready(_))
                            })
                    })
                })
                .expect("image decoded");
            capture.settle(name);
            if edit {
                queue.read_with(capture.app(), |queue, cx| {
                    let editing = queue.edit.as_ref().expect("editor remains open");
                    assert_eq!(editing.in_composer, !inline);
                    assert_eq!(editing.input.read(cx).files.len(), files);
                });
                capture
                    .replay(name, vec![Action::Wait(Find::Id("queue-edit-save".into()))])
                    .expect("editor save reached");
            } else if steering {
                capture
                    .replay(
                        name,
                        vec![Action::Wait(Find::Id("force-backend-queued-demo".into()))],
                    )
                    .expect("force steer reached");
            }
            capture.save_png(&out.join(format!("{name}.png")));
            capture.save_locators(&out.join(format!("{name}.json")));
        }
    }

    #[cfg(target_os = "macos")]
    struct CaptureHost {
        input: Entity<Composer>,
        _view: Entity<crate::session_view::SessionView>,
    }

    #[cfg(target_os = "macos")]
    impl Render for CaptureHost {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .bg(minicode_ui::theme(cx).bg)
                .flex()
                .items_end()
                .justify_center()
                .p(px(24.))
                .child(div().w(px(760.)).child(self.input.clone()))
        }
    }
}
