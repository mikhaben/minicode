use super::*;
use minicode_app_client::rules::time::format_elapsed;
use minicode_ui::orb::{DEFAULT_SIZE, Orb, OrbState, orb_family};
use minicode_ui::row_fill::{ROW_FILL_GROUP, row_fill};

pub(super) struct RowStatus {
    pub state: OrbState,
    pub word: Option<&'static str>,
    pub finished: bool,
    pub elapsed: Option<i64>,
}

impl RowStatus {
    pub fn child(status: &AgentRowStatus, row: &AgentTreeRow) -> Self {
        let (state, word, finished) = match status {
            AgentRowStatus::Waiting { label }
            | AgentRowStatus::Sub {
                label,
                waiting: true,
            } => {
                if label.contains("question") || label.contains("asking") {
                    (OrbState::Question, Some("Question"), false)
                } else {
                    (OrbState::Attention, Some("Approval"), false)
                }
            }
            AgentRowStatus::Running { .. } => (OrbState::Working, None, false),
            AgentRowStatus::Sending { .. } => (OrbState::Sending, None, false),
            AgentRowStatus::Background { .. } => (OrbState::Background, None, false),
            AgentRowStatus::Sub {
                label,
                waiting: false,
            } => (
                if label.contains("background") {
                    OrbState::Background
                } else {
                    OrbState::Working
                },
                None,
                false,
            ),
            AgentRowStatus::Ended { failed: true, .. } => (OrbState::Error, Some("Failed"), false),
            AgentRowStatus::Ended { .. } => (OrbState::Idle, None, true),
            AgentRowStatus::None => (OrbState::Idle, None, false),
        };
        let elapsed = row.fields.latest_turn.as_ref().and_then(|turn| {
            turn.ended_at
                .zip(turn.started_at)
                .and_then(|(end, start)| (end >= start).then_some(end - start))
        });
        Self {
            state,
            word,
            finished,
            elapsed,
        }
    }

    pub fn builtin(run: &BuiltinRun) -> Self {
        let (state, word, finished) = if let Some(native) = &run.native {
            let status = native_agent_status(native);
            match status.kind {
                NativeStatusKind::Waiting if crate::activity::asks_a_question(&status) => {
                    (OrbState::Question, Some("Question"), false)
                }
                NativeStatusKind::Waiting => (OrbState::Attention, Some("Approval"), false),
                _ if status.failed || run.state == BuiltinRunState::Failed => {
                    (OrbState::Error, Some("Failed"), false)
                }
                NativeStatusKind::Running => (OrbState::Working, None, false),
                NativeStatusKind::Ended => (OrbState::Idle, None, true),
                NativeStatusKind::Unavailable => (
                    OrbState::Idle,
                    None,
                    native.execution.as_ref().is_some_and(|execution| {
                        use minicode_connection::minicode_protocol::sessions::NativeExecutionState;
                        matches!(
                            execution.state,
                            NativeExecutionState::Settled
                                | NativeExecutionState::Stopped
                                | NativeExecutionState::Interrupted
                        )
                    }),
                ),
                NativeStatusKind::Unknown => (OrbState::Idle, None, false),
            }
        } else {
            match run.state {
                BuiltinRunState::Working => (OrbState::Working, None, false),
                BuiltinRunState::Failed => (OrbState::Error, Some("Failed"), false),
                BuiltinRunState::Done | BuiltinRunState::Stopped => (OrbState::Idle, None, true),
            }
        };
        let elapsed = run
            .native
            .as_ref()
            .and_then(|native| native.execution.as_ref())
            .and_then(|execution| {
                execution
                    .ended_at
                    .zip(execution.started_at)
                    .and_then(|(end, start)| (end >= start).then_some(end - start))
            });
        Self {
            state,
            word,
            finished,
            elapsed,
        }
    }
}

pub(super) fn vivid_word(state: OrbState) -> Option<&'static str> {
    match state {
        OrbState::Working => Some("Working"),
        OrbState::Sending => Some("Sending"),
        OrbState::Background => Some("Background"),
        _ => None,
    }
}

pub(super) struct AgentLine {
    pub selector: String,
    pub orb_selector: String,
    pub agent: String,
    pub name: String,
    pub status: RowStatus,
    pub focus: Option<minicode_ui::focus::ButtonFocus>,
}

pub(super) fn agent_line(
    line: AgentLine,
    theme: &Theme,
    window: &Window,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let AgentLine {
        selector,
        orb_selector,
        agent,
        name,
        status,
        focus,
    } = line;
    let vivid = crate::settings::appearance::vivid_status(cx);
    let word = status
        .word
        .or_else(|| vivid.then(|| vivid_word(status.state)).flatten());
    let end = if status.finished {
        format_elapsed(status.elapsed).unwrap_or_default()
    } else {
        word.unwrap_or_default().to_owned()
    };
    let spoken = [name.as_str(), &end]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let hover = theme.fill_subtle;
    let ring_selector = format!("{selector}-ring");
    let ring = focus
        .as_ref()
        .filter(|focus| focus.is_focus_visible(window))
        .map(|_| {
            div()
                .absolute()
                .inset_0()
                .debug_selector(move || ring_selector.clone())
                .child(focus::ring(RADIUS_DESKTOP.sm, px(0.), theme.accent))
        });
    let ink = if status.finished {
        theme.text_tertiary
    } else {
        match status.state {
            OrbState::Attention
            | OrbState::Question
            | OrbState::Error
            | OrbState::Working
            | OrbState::Sending
            | OrbState::Background => {
                minicode_ui::orb::Inks::for_palette(theme, minicode_ui::orb_palette(cx))
                    .state_palette(
                        minicode_ui::orb::OrbMotion::State(status.state),
                        minicode_ui::OrbFamily::Dots,
                    )
                    .main
                    .into()
            }
            _ => theme.text_tertiary,
        }
    };
    let state = status.state;
    let orb = (!status.finished).then(|| {
        let debug = orb_selector.clone();
        div()
            .id(SharedString::from(orb_selector.clone()))
            .relative()
            .flex()
            .flex_none()
            .debug_selector(move || debug.clone())
            .child(
                Orb::new(SharedString::from(orb_selector.clone()))
                    .state(state)
                    .size(px(DEFAULT_SIZE))
                    .family(orb_family(cx))
                    .flat()
                    .in_step_with(&crate::transcript::phase_key(&agent)),
            )
            .children(minicode_ui::locator::surface(
                cx,
                orb_selector,
                format!("{state:?}"),
            ))
    });
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .relative()
        .when_some(focus, |row, focus| {
            row.track_button(&focus)
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .named(gpui::Role::Button, spoken)
                .cursor_pointer()
                .group(ROW_FILL_GROUP)
                .child(
                    row_fill()
                        .rounded(RADIUS_DESKTOP.sm)
                        .group_hover(ROW_FILL_GROUP, move |style| style.bg(hover)),
                )
        })
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .gap(px(2.))
        .rounded(RADIUS_DESKTOP.sm)
        .px(px(8.))
        .text_step(AGENT_TEXT)
        .h(px(CHANGE_ROW))
        .justify_center()
        .child(
            div()
                .flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .text_color(if status.finished {
                            theme.text_tertiary
                        } else {
                            theme.text_secondary
                        })
                        .child(name),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(crate::rail::STATUS_GAP))
                        .text_step(META_TEXT)
                        .text_color(ink)
                        .children(orb)
                        .when(!end.is_empty(), |row| row.child(end)),
                ),
        )
        .children(ring)
}
