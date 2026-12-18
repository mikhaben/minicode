use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, div, prelude::*, px};
use minicode_app_client::rules::automation_status::{AutomationTone, RunResult, run_place};
use minicode_app_client::rules::automations::{
    format_run_at, format_run_duration, run_trigger_label,
};
use minicode_app_client::rules::time::{clock_times_in, spoken_time};
use minicode_connection::minicode_protocol::automations::{Automation, AutomationRun};
use minicode_theme::MiniTokens;
use minicode_ui::LucideIcon;
use minicode_ui::controls::{
    ListDensity, SettingsGroup, SettingsListRow, SettingsLook, TableHeadLook, table_head_look,
};
use minicode_ui::type_scale::{PX_12, PX_13, TypeScaled};

use super::banner::tone_ink;
use super::{CLOCK, Editor, RoutineLeave, Routines, now_ms};
use crate::settings::cells::{Size, Tone, button, tag};
use crate::settings::ui::caption;

pub const HISTORY_TITLE: &str = "Most recent 100 runs";
pub const NO_RUNS: &str = "This routine has not run yet.";
pub const STOP_RUN: &str = "Stop";
const COL_WHEN: f32 = 150.;
const COL_RESULT: f32 = 190.;
const COL_PLACE: f32 = 220.;
const COL_DURATION: f32 = 72.;
const COL_GAP: f32 = 16.;
const TAG_TINT: f32 = 0.14;

fn result_tag(result: RunResult, look: &MiniTokens) -> impl IntoElement {
    let (ink, fill) = match result.tone() {
        AutomationTone::Neutral => (look.ink2, look.sunk2),
        tone => {
            let ink = tone_ink(tone, look);
            (ink, ink.opacity(TAG_TINT))
        }
    };
    tag(result.label(), ink, fill)
}

impl Routines {
    fn history_row(
        &self,
        index: usize,
        run: &AutomationRun,
        routine: &Automation,
        look: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> SettingsListRow {
        let now = now_ms();
        let text = self.text.as_ref();
        let result = RunResult::of(run, routine.failure.as_ref());
        let place = run_place(run);
        let (_, trigger) = run_trigger_label(run, routine, CLOCK, text);
        let at = spoken_time(
            &format_run_at(run.created_at, now, CLOCK, &self.tz, text),
            false,
        );
        let stop = (result == RunResult::Running)
            .then(|| {
                run.session
                    .as_ref()
                    .map(|session| session.session_id.clone())
            })
            .flatten()
            .map(|session_id| {
                button(
                    format!("routine-run-{index}-stop"),
                    STOP_RUN,
                    Some(LucideIcon::Square),
                    (Tone::Quiet, Size::Small),
                    true,
                    look,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.stop_run(session_id.clone(), cx)
                }))
            });
        let title = if place.reason {
            clock_times_in(&place.title, CLOCK, text)
        } else {
            place.title.clone()
        };
        let row = SettingsListRow::new()
            .density(ListDensity::Table)
            .child(
                div()
                    .flex_none()
                    .w(px(COL_WHEN))
                    .pr(px(COL_GAP))
                    .truncate()
                    .text_color(look.ink3)
                    .child(at.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pr(px(COL_GAP))
                    .truncate()
                    .child(trigger),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .w(px(COL_RESULT))
                    .pr(px(COL_GAP))
                    .items_center()
                    .gap_2()
                    .child(result_tag(result, look))
                    .children(stop),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(px(COL_PLACE))
                    .pr(px(COL_GAP))
                    .min_w_0()
                    .child(div().truncate().child(title))
                    .children(place.hint.map(|hint| {
                        div()
                            .truncate()
                            .text_step(PX_12)
                            .text_color(look.ink3)
                            .child(hint)
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .w(px(COL_DURATION))
                    .justify_end()
                    .text_color(look.ink3)
                    .child(format_run_duration(run, now)),
            );
        match place.opens.filter(|_| self.can_leave()) {
            Some(open) => row.on_click(
                format!("routine-run-{index}"),
                format!("Open {} \u{b7} {at}", place.title),
                look.sunk,
                cx.listener(move |this, _, window, cx| {
                    this.leave_to(
                        RoutineLeave::OpenRun {
                            session_id: open.session_id.clone(),
                            message_id: open.message_id.clone(),
                        },
                        window,
                        cx,
                    )
                }),
            ),
            None => row,
        }
    }

    pub(super) fn history(
        &self,
        editor: &Editor,
        routine: &Automation,
        look: &MiniTokens,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let page = div()
            .debug_selector(|| "routine-history".to_owned())
            .flex()
            .flex_col()
            .gap_2()
            .text_step(PX_13)
            .text_color(look.ink)
            .child(caption(HISTORY_TITLE, look));
        let runs = match &editor.runs {
            None => {
                return page
                    .child(crate::settings::ui::reading(
                        "routine-runs-reading",
                        "Loading runs".to_owned(),
                        look,
                    ))
                    .into_any_element();
            }
            Some(runs) => runs,
        };
        let mut group = SettingsGroup::new(SettingsLook::minibot(look));
        if runs.is_empty() {
            group = group.empty(NO_RUNS);
        } else {
            group = group.child(table_head_look(
                [
                    ("When", Some(px(COL_WHEN))),
                    ("Trigger", None),
                    ("Result", Some(px(COL_RESULT))),
                    ("Ran in", Some(px(COL_PLACE))),
                    ("Duration", Some(px(COL_DURATION))),
                ],
                TableHeadLook::minibot(look),
            ));
            for (index, run) in runs.iter().enumerate() {
                group = group.list_row(self.history_row(index, run, routine, look, cx));
            }
        }
        page.child(group).into_any_element()
    }
}
