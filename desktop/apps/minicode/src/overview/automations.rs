use super::*;
use minicode_app_client::rules::automation_status::{
    AutomationTone, StatusFacts, StatusRow, automation_status_look,
};
use minicode_connection::minicode_protocol::automations::{
    Automation, AutomationPauseCause, AutomationStatus,
};
use minicode_ui::a11y::Named;
use minicode_ui::icon::AUTOMATION_ICON;
use minicode_ui::type_scale::{PX_11_5, PX_13};
use minicode_ui::{Button, ButtonSize};

use crate::automations::{AutomationAction, FIX, OPEN_RUN, UNARCHIVE_AND_RESUME, tone_colour};

pub const PAUSED: &str = "Paused";
const ROW_X: f32 = 10.;
const ROW_Y: f32 = 6.;
const ROW_GAP: f32 = 4.;
const LINE_GAP: f32 = 8.;
const SECOND_INDENT: f32 = 22.;
const SECOND_LINE: f32 = 16.;

pub fn needs_attention(rows: &[Automation]) -> bool {
    rows.iter().any(|row| {
        matches!(
            row.status,
            AutomationStatus::BrokenDeleted
                | AutomationStatus::BrokenArchived
                | AutomationStatus::Failed
        ) || row.pause_cause == Some(AutomationPauseCause::RepeatedFailures)
    })
}

fn second_line(row: &Automation, look_row: StatusRow) -> Option<(&'static str, AutomationAction)> {
    let id = row.definition.id.clone();
    match look_row {
        StatusRow::TargetArchived => row.definition.target_session_id.clone().map(|session_id| {
            (
                UNARCHIVE_AND_RESUME,
                AutomationAction::UnarchiveAndResume { session_id },
            )
        }),
        StatusRow::TargetDeleted => Some((FIX, AutomationAction::Open(id))),
        StatusRow::PausedAfterFailures | StatusRow::Failed => Some(
            match row
                .failure
                .as_ref()
                .and_then(|failure| failure.session_id.clone())
            {
                Some(session_id) => (
                    OPEN_RUN,
                    AutomationAction::OpenRun {
                        session_id,
                        message_id: None,
                    },
                ),
                None => (FIX, AutomationAction::Fix(vec![id])),
            },
        ),
        _ => None,
    }
}

impl SessionOverview {
    fn act(&self, action: AutomationAction, cx: &mut gpui::App) {
        if let Some(view) = &self.view {
            view.update(cx, |_, cx| cx.emit(SessionEvent::Automation(action)));
        }
    }

    pub(super) fn render_automations(
        &self,
        view: &Entity<SessionView>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let session = view.read(cx);
        let rows = session.linked_automations(cx);
        let clock = session.clock();
        let now = minicode_app_client::rules::automation_status::Now {
            at_ms: crate::automations::now_ms(),
            clock: clock.format,
            tz: &clock.tz,
            text: clock.text.as_ref(),
        };
        let looks: Vec<_> = rows
            .iter()
            .map(|row| {
                let schedule = automation_status_look(
                    &StatusFacts {
                        status: AutomationStatus::Ok,
                        ..StatusFacts::of(row)
                    },
                    &now,
                )
                .line;
                (
                    automation_status_look(&StatusFacts::of(row), &now),
                    schedule,
                )
            })
            .collect();
        let hover = theme.fill_hover;
        div()
            .flex()
            .flex_col()
            .children(rows.iter().zip(looks).map(|(row, (look, schedule))| {
                let id = row.definition.id.clone();
                let name = row.definition.name.clone();
                let paused = look.pause.is_some();
                let second = second_line(row, look.row);
                let end = if paused {
                    PAUSED.to_owned()
                } else if second.is_some() {
                    schedule
                } else {
                    look.line.clone()
                };
                let second = second.map(|(label, action)| {
                    let weak = cx.weak_entity();
                    let colour = if look.tone == AutomationTone::Error {
                        theme.failed
                    } else {
                        tone_colour(AutomationTone::Warning, theme)
                    };
                    div()
                        .flex()
                        .items_center()
                        .gap(px(LINE_GAP))
                        .min_w_0()
                        .pl(px(SECOND_INDENT))
                        .text_step(PX_11_5)
                        .line_height(px(SECOND_LINE))
                        .text_color(colour)
                        .child(div().min_w_0().truncate().child(look.line.clone()))
                        .child(
                            div().ml_auto().child(
                                Button::secondary(
                                    SharedString::from(format!("overview-automation-{id}-act")),
                                    label,
                                )
                                .size(ButtonSize::Compact)
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    let _gone = weak.update(cx, |overview, cx| {
                                        overview.act(action.clone(), cx)
                                    });
                                }),
                            ),
                        )
                });
                let open = AutomationAction::Open(id.clone());
                let selector = format!("overview-automation-{id}");
                div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .named(gpui::Role::Button, format!("Open {name}"))
                    .reachable(minicode_ui::focus::minicode_outline(theme))
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .gap(px(ROW_GAP))
                    .w_full()
                    .px(px(ROW_X))
                    .py(px(ROW_Y))
                    .rounded(RADIUS_DESKTOP.sm)
                    .hover(move |style| style.bg(hover))
                    .on_click(cx.listener(move |overview, _: &ClickEvent, _, cx| {
                        overview.act(open.clone(), cx)
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(LINE_GAP))
                            .min_w_0()
                            .child(Icon::new(AUTOMATION_ICON, px(ICON), theme.text_tertiary))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_step(PX_13)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if paused {
                                        theme.text_tertiary
                                    } else {
                                        theme.text
                                    })
                                    .child(name),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_step(PX_11)
                                    .text_color(theme.text_faint)
                                    .child(end),
                            ),
                    )
                    .children(second)
            }))
    }
}
