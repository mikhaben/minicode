use super::*;
use minicode_app_client::rules::time::format_elapsed;
use minicode_connection::minicode_protocol::sessions::NativeExecutionState;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::type_scale::{PX_12, TypeScaled};

const ROUND: f32 = crate::composer::ACTION_SIZE;
const STOP_AGENT: &str = "Stop only this agent's run";

pub(super) fn approve_params(
    session_id: String,
    agent_id: String,
    execution_id: String,
    request_id: minicode_connection::minicode_protocol::sessions::RequestId,
    decision: ApprovalDecision,
) -> SessionNativeApproveParams {
    SessionNativeApproveParams {
        session_id,
        agent_id,
        execution_id,
        request_id,
        decision,
        app: None,
    }
}

pub(super) fn answer_params(
    session_id: String,
    agent_id: String,
    execution_id: String,
    request_id: minicode_connection::minicode_protocol::sessions::RequestId,
    reply: QuestionReply,
) -> SessionNativeAnswerParams {
    SessionNativeAnswerParams {
        session_id,
        agent_id,
        execution_id,
        request_id,
        reply,
        app: None,
    }
}

pub(super) fn finished_label(agent: &NativeAgent) -> Option<String> {
    let execution = agent.execution.as_ref()?;
    let word = match execution.state {
        NativeExecutionState::Settled => "Finished",
        NativeExecutionState::Stopped => "Stopped",
        NativeExecutionState::Failed => "Failed",
        NativeExecutionState::Interrupted => "Interrupted",
        _ => return None,
    };
    let elapsed = execution
        .started_at
        .zip(execution.ended_at)
        .and_then(|(start, end)| format_elapsed(Some(end - start)));
    Some(match elapsed {
        Some(elapsed) => format!("{word}{SEPARATOR}{elapsed}"),
        None => word.to_owned(),
    })
}

fn round_button(
    id: &'static str,
    name: &'static str,
    tip: &'static str,
    enabled: bool,
    theme: &Theme,
    glyph: AnyElement,
) -> gpui::Stateful<gpui::Div> {
    let (fill, hover) = if enabled {
        (theme.accent, theme.accent_hover)
    } else {
        (theme.accent_off, theme.accent_off)
    };
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .named(gpui::Role::Button, name)
        .tooltip(minicode_ui::tooltip::tooltip(tip))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(ROUND))
        .rounded_full()
        .bg(fill)
        .child(glyph)
        .when(enabled, move |button| {
            button
                .reachable(minicode_outline(theme))
                .cursor_pointer()
                .hover(move |button| button.bg(hover))
        })
}

fn stop_glyph(theme: &Theme) -> AnyElement {
    div()
        .size(px(STOP_SQUARE))
        .rounded(px(STOP_SQUARE_RADIUS))
        .bg(theme.on_accent)
        .into_any_element()
}

pub(super) fn runtime_line(
    theme: &Theme,
    harness: &minicode_connection::minicode_protocol::HarnessId,
    label: &str,
    ink: gpui::Hsla,
) -> impl IntoElement + use<> {
    let mut parts = label.split(SEPARATOR);
    let lead = parts.next().unwrap_or_default().to_owned();
    let rest: Vec<String> = parts.map(str::to_owned).collect();
    let (faint, tertiary) = (theme.text_faint, theme.text_tertiary);
    div()
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(RUNTIME_GAP))
        .child(crate::composer::mono_mark(harness, px(HARNESS_ICON), ink))
        .child(
            div()
                .flex()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .child(
                    div()
                        .flex_none()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_secondary)
                        .child(lead),
                )
                .children(rest.into_iter().map(move |part| {
                    div()
                        .flex()
                        .flex_none()
                        .text_color(tertiary)
                        .child(div().text_color(faint).child(SEPARATOR))
                        .child(part)
                })),
        )
}

pub(crate) fn runtime_dock(
    theme: &Theme,
    harness: &minicode_connection::minicode_protocol::HarnessId,
    label: &str,
    stop: Option<(bool, OnStop)>,
    finished: Option<String>,
    unavailable: bool,
) -> impl IntoElement + use<> {
    let stopping = stop.is_some();
    let stop_button = stop.map(|(enabled, on_stop)| {
        round_button(
            "subagent-stop",
            STOP,
            STOP_AGENT,
            enabled,
            theme,
            stop_glyph(theme),
        )
        .when(enabled, move |button| {
            button.on_click(move |_, window, cx| on_stop(window, cx))
        })
    });
    let done = finished.map(|finished| {
        div()
            .id("subagent-finished")
            .debug_selector(|| "subagent-finished".to_owned())
            .flex_none()
            .text_step(PX_12)
            .text_color(theme.text_faint)
            .child(finished)
    });
    div()
        .debug_selector(|| "subagent-dock".to_owned())
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(GAP))
        .text_step(TEXT)
        .child(
            crate::composer::pill_frame("subagent-pill", false, theme)
                .flex()
                .flex_1()
                .min_w_0()
                .min_h(px(DOCK_HEIGHT))
                .items_center()
                .justify_between()
                .gap(px(DOCK_GAP))
                .pl(px(DOCK_PAD_LEFT))
                .pr(px(if stopping {
                    DOCK_PAD_RIGHT_STOP
                } else {
                    DOCK_PAD_LEFT
                }))
                .child(runtime_line(theme, harness, label, theme.text_secondary))
                .children(done)
                .children(stop_button),
        )
        .when(unavailable, |dock| {
            dock.child(
                div()
                    .flex_none()
                    .text_color(theme.text_tertiary)
                    .child(UNAVAILABLE),
            )
        })
}

impl SubagentTab {
    pub(super) fn no_longer_here(&self, theme: &Theme) -> impl IntoElement + use<> {
        div()
            .debug_selector(|| "subagent-gone".to_owned())
            .p(px(PAD_X))
            .text_color(theme.text_tertiary)
            .child(format!(
                "{} is no longer in its session.",
                self.source.title
            ))
    }

    pub(super) fn native_actions(
        &mut self,
        theme: &Theme,
        agent: &NativeAgent,
        host: &HostSession,
        label: &str,
        window: &mut Window,
        cx: &mut Context<SubagentTab>,
    ) -> AnyElement {
        let controls = native_controls(agent);
        self.sync_cards(agent, &controls.interactions, window, cx);
        let disabled = self.disabled(agent);
        let run = native_run_actions(agent);
        let can_message = controls.steer.is_some() || controls.start.is_some();
        let read_only = disabled || !can_message;
        self.message.update(cx, |field, cx| {
            if field.is_disabled() != read_only {
                field.set_disabled(read_only, cx);
            }
        });
        let has_text = !self.message.read(cx).text().trim().is_empty();
        let cards = controls
            .interactions
            .iter()
            .filter_map(|interaction| {
                let card = self
                    .cards
                    .iter()
                    .find(|card| card.request_id == interaction.request_id.0)?;
                Some(match &card.shown {
                    NativeShown::Actions(actions) => approval_card(
                        &interaction.request_id.0,
                        native_interaction_label(interaction),
                        actions.clone().into_any_element(),
                        None,
                        None,
                        theme,
                    )
                    .into_any_element(),
                    NativeShown::Question(form) => form.clone().into_any_element(),
                })
            })
            .collect::<Vec<_>>();
        let this = cx.weak_entity();
        let stopper = this.clone();
        let mut stop = run.stop.then(|| {
            let on_stop: OnStop = Box::new(move |_, cx| {
                let _gone = stopper.update(cx, |tab, cx| tab.stop(cx));
            });
            (!disabled && controls.stop.is_some(), on_stop)
        });
        let messaging = run.message;
        let message = messaging.then(|| {
            let enabled = !disabled && has_text && can_message;
            let sender = this.clone();
            let name = if run.live { STEER } else { SEND };
            let ink = if enabled {
                theme.on_accent
            } else {
                theme.on_accent_off
            };
            let send = round_button(
                "subagent-send",
                name,
                name,
                enabled,
                theme,
                crate::composer::send_glyph(ink).into_any_element(),
            )
            .when(enabled, move |button| {
                button.on_click(move |_, _, cx| {
                    let _gone = sender.update(cx, |tab, cx| tab.submit(cx));
                })
            });
            let stop = stop.take().map(|(enabled, on_stop)| {
                round_button(
                    "subagent-stop",
                    STOP,
                    STOP_AGENT,
                    enabled,
                    theme,
                    crate::composer::stop_glyph(theme.on_accent),
                )
                .when(enabled, move |button| {
                    button.on_click(move |_, window, cx| on_stop(window, cx))
                })
            });
            let one_line = self
                .pill
                .fits_one_line(self.message.read(cx).text(), false, window);
            let end = div()
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(crate::composer::BUTTON_GAP))
                .child(self.pill.end_probe())
                .children(stop)
                .child(send);
            let pill = self.pill.lay_out(
                crate::composer::pill_frame("subagent-message", false, theme),
                crate::composer::PillParts {
                    one_line,
                    top: Vec::new(),
                    start: None,
                    field: crate::composer::pill_field("subagent-field", one_line, &self.message)
                        .into_any_element(),
                    end: end.into_any_element(),
                },
                theme,
            );
            div().flex().flex_col().child(pill).child(
                crate::composer::footer::footer_row("subagent-runtime")
                    .text_step(PX_12)
                    .child(runtime_line(
                        theme,
                        &host.session.harness,
                        label,
                        theme.text_faint,
                    )),
            )
        });
        div()
            .debug_selector(|| "subagent-native-controls".to_owned())
            .flex()
            .flex_col()
            .gap(px(GAP))
            .children(self.error.clone().map(|error| {
                div()
                    .id("subagent-error")
                    .role(gpui::Role::Alert)
                    .text_color(theme.failed)
                    .child(SharedString::from(error))
            }))
            .children(cards)
            .children(message)
            .when(!messaging, |controls| {
                controls.child(runtime_dock(
                    theme,
                    &host.session.harness,
                    label,
                    stop,
                    finished_label(agent),
                    self.gone,
                ))
            })
            .into_any_element()
    }
}
