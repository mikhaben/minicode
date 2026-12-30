use gpui::{
    AnyElement, Context, FontWeight, IntoElement, ParentElement, SharedString, Styled, div,
    prelude::*, px,
};
use minicode_app_client::rules::automation_status::{RunResult, run_place};
use minicode_app_client::rules::automations::{format_run_at, format_run_duration};
use minicode_connection::minicode_protocol::automations::{Automation, AutomationRun};
use minicode_connection::minicode_protocol::sessions::{SessionCancelParams, SessionsCancel};
use minicode_theme::Theme;
use minicode_ui::controls::{ListDensity, SettingsGroup, SettingsListRow, table_head};
use minicode_ui::icon::HugeIcon;
use minicode_ui::type_scale::{PX_11, PX_12, TypeScaled};
use minicode_ui::{Button, ButtonSize};

use super::{AutomationAction, AutomationsView, now_ms, run_trigger, tone_colour};
use minicode_app_core::problem::problem;

pub const HISTORY_TITLE: &str = "Most recent 100 runs";
pub const NO_RUNS: &str = "This automation has not run yet.";
pub const STOP_RUN: &str = "Stop";
const COL_WHEN: f32 = 146.;
const COL_RESULT: f32 = 166.;
const COL_PLACE: f32 = 236.;
const COL_DURATION: f32 = 76.;
const COL_GAP: f32 = 16.;
const PILL_HEIGHT: f32 = 20.;
const PILL_X: f32 = 8.;
const PILL_TINT: f32 = 0.12;
const CELL_GAP: f32 = 6.;
const EMPTY_Y: f32 = 24.;

impl AutomationsView {
    pub(super) fn stop_run(&mut self, session_id: String, cx: &mut Context<Self>) {
        let request = self.machine.request::<SessionsCancel>(
            SessionCancelParams {
                session_id,
                run_id: None,
                agents: Some(true),
                app: None,
            },
            cx,
        );
        cx.spawn(async move |view, cx| {
            if let Err(error) = request.await {
                let _gone = view.update(cx, |view, cx| view.report(problem(error), cx));
            }
        })
        .detach();
    }

    fn result_cell(
        &self,
        index: usize,
        run: &AutomationRun,
        result: RunResult,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colour = tone_colour(result.tone(), theme);
        let fill = match result.tone() {
            minicode_app_client::rules::automation_status::AutomationTone::Neutral => {
                theme.fill_control
            }
            _ => colour.opacity(PILL_TINT),
        };
        let pill = div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(PILL_HEIGHT))
            .px(px(PILL_X))
            .rounded_full()
            .bg(fill)
            .text_step(PX_11)
            .font_weight(FontWeight::MEDIUM)
            .text_color(if fill == theme.fill_control {
                theme.text_tertiary
            } else {
                colour
            })
            .child(result.label());
        let stop = (result == RunResult::Running)
            .then(|| {
                run.session
                    .as_ref()
                    .map(|session| session.session_id.clone())
            })
            .flatten()
            .map(|session_id| {
                Button::secondary(
                    SharedString::from(format!("automation-run-{index}-stop")),
                    STOP_RUN,
                )
                .size(ButtonSize::Compact)
                .icon(HugeIcon::Square)
                .on_click(cx.listener(move |view, _, _, cx| {
                    cx.stop_propagation();
                    view.stop_run(session_id.clone(), cx)
                }))
            });
        div()
            .flex()
            .flex_none()
            .w(px(COL_RESULT))
            .pr(px(COL_GAP))
            .items_center()
            .gap(px(CELL_GAP))
            .child(pill)
            .children(stop)
            .into_any_element()
    }

    pub(super) fn history(
        &self,
        automation: &Automation,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let look = crate::settings::remaining::look(cx);
        let title = div()
            .px(px(4.))
            .text_step(PX_12)
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text_tertiary)
            .child(HISTORY_TITLE);
        if self.runs.is_empty() {
            return div()
                .debug_selector(|| "automation-history".to_owned())
                .child(title)
                .child(
                    div()
                        .py(px(EMPTY_Y))
                        .text_center()
                        .text_step(PX_12)
                        .text_color(theme.text_faint)
                        .child(NO_RUNS),
                )
                .into_any_element();
        }
        let now = now_ms();
        let mut group = SettingsGroup::new(look).child(table_head(
            [
                ("When", Some(px(COL_WHEN))),
                ("Trigger", None),
                ("Result", Some(px(COL_RESULT))),
                ("Ran in", Some(px(COL_PLACE))),
                ("Duration", Some(px(COL_DURATION))),
            ],
            theme,
        ));
        for (index, run) in self.runs.iter().enumerate() {
            let result = RunResult::of(run, automation.failure.as_ref());
            let place = run_place(run);
            let (_, trigger) = run_trigger(run, automation, self.clock.format);
            let at = super::spoken_time(
                &format_run_at(
                    run.created_at,
                    now,
                    self.clock.format,
                    &self.clock.tz,
                    self.clock.text.as_ref(),
                ),
                false,
            );
            let ran_in = div()
                .flex()
                .flex_col()
                .flex_none()
                .w(px(COL_PLACE))
                .pr(px(COL_GAP))
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_step(PX_12)
                        .text_color(theme.text)
                        .child(if place.reason {
                            minicode_app_client::rules::time::clock_times_in(
                                &place.title,
                                self.clock.format,
                                self.clock.text.as_ref(),
                            )
                        } else {
                            place.title.clone()
                        }),
                )
                .children(place.hint.map(|hint| {
                    div()
                        .truncate()
                        .text_step(PX_11)
                        .text_color(theme.text_faint)
                        .child(hint)
                }));
            let mut row = SettingsListRow::new()
                .density(ListDensity::Table)
                .child(
                    div()
                        .flex_none()
                        .w(px(COL_WHEN))
                        .pr(px(COL_GAP))
                        .truncate()
                        .text_step(PX_12)
                        .text_color(theme.text_tertiary)
                        .child(at.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .pr(px(COL_GAP))
                        .truncate()
                        .text_step(PX_12)
                        .text_color(theme.text)
                        .child(trigger),
                )
                .child(self.result_cell(index, run, result, theme, cx))
                .child(ran_in)
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .w(px(COL_DURATION))
                        .justify_end()
                        .text_step(PX_12)
                        .text_color(theme.text_tertiary)
                        .child(format_run_duration(run, now)),
                );
            if let Some(open) = place.opens {
                row = row.on_click(
                    format!("automation-run-{index}"),
                    format!("Open {} \u{b7} {}", place.title, at),
                    theme.fill_hover,
                    cx.listener(move |view, _, _, cx| {
                        view.act(
                            AutomationAction::OpenRun {
                                session_id: open.session_id.clone(),
                                message_id: open.message_id.clone(),
                            },
                            cx,
                        )
                    }),
                );
            }
            group = group.list_row(row);
        }
        div()
            .debug_selector(|| "automation-history".to_owned())
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(title)
            .child(group)
            .into_any_element()
    }
}
