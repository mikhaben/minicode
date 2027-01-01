use gpui::{
    AnyElement, App, ClickEvent, Div, FontWeight, IntoElement, Role, SharedString, Window, div,
    prelude::*, px,
};
use minicode_connection::minicode_protocol::jobs::Job;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::tooltip::tooltip;
use minicode_ui::type_scale::{PX_11, PX_12, PX_13, TypeScaled};
use minicode_ui::{
    Orb, OrbColors, OrbPalette, OrbPaletteMode, OrbState, OrbStatusColors, TaskMark, orb_family,
    theme,
};

use super::state::{JobDisplayState, StopRequests, classify_job, queue_removed, stop_label};

pub fn job_status_label(job: &Job, state: &JobDisplayState) -> String {
    if queue_removed(job) {
        return "Removed from queue".into();
    }
    state.label()
}

fn status_mark(id: &str, state: &JobDisplayState, look: &Theme, cx: &App) -> AnyElement {
    let element_id = SharedString::from(format!("{id}-mark"));
    let orb = Orb::new(element_id)
        .size(px(16.))
        .family(orb_family(cx))
        .flat()
        .in_step_with(id);
    match state {
        JobDisplayState::Waiting {
            position: Some(position),
        } => div()
            .text_step(PX_11)
            .text_color(look.text_secondary)
            .child(format!("#{position}"))
            .into_any_element(),
        JobDisplayState::Waiting { position: None } | JobDisplayState::StopPending => {
            orb.task_mark(TaskMark::Pending).into_any_element()
        }
        JobDisplayState::Running => orb.state(OrbState::Working).into_any_element(),
        JobDisplayState::SendingSource => orb.state(OrbState::Sending).into_any_element(),
        JobDisplayState::MachineOffline { .. } => orb.state(OrbState::Reconnect).into_any_element(),
        JobDisplayState::Passed => orb.task_mark(TaskMark::Completed).into_any_element(),
        JobDisplayState::Stopped { .. } => {
            let gray = look.text_secondary.to_rgb();
            orb.palette(OrbPalette::new(
                OrbPaletteMode::Tinted,
                OrbStatusColors::Palette,
                OrbColors::new(gray, gray, gray),
            ))
            .state(OrbState::Stopped)
            .into_any_element()
        }
        _ => orb.task_mark(TaskMark::Cancelled).into_any_element(),
    }
}

pub struct JobRow<'a> {
    pub job: &'a Job,
    pub actions: &'a StopRequests,
    pub offline: bool,
    pub selected: bool,
    pub key: &'a str,
    pub agent: Option<&'a str>,
}

impl JobRow<'_> {
    pub fn render(
        self,
        cx: &App,
        select: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        stop: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Div {
        let look = *theme(cx);
        let job = self.actions.job(self.job);
        let state = if self.actions.pending(job) {
            JobDisplayState::StopPending
        } else {
            classify_job(job, self.offline)
        };
        let status = job_status_label(job, &state);
        let key = self.key;
        let id = SharedString::from(format!("jobs-row-{key}"));
        let error = self.actions.error(job);
        let mut label = format!("{} · {status}", job.title);
        if let Some(agent) = self.agent {
            label.push_str(" · ");
            label.push_str(agent);
        }
        let selector = id.clone();
        let hover = look.fill_subtle;
        let danger = look.failed;
        div()
            .flex()
            .flex_col()
            .w_full()
            .child(
                div()
                    .group(id.clone())
                    .w_full()
                    .h(px(30.))
                    .flex()
                    .items_center()
                    .rounded(RADIUS_DESKTOP.sm)
                    .when(self.selected, |row| row.bg(look.fill_control))
                    .hover(move |row| row.bg(hover))
                    .child(
                        div()
                            .id(id.clone())
                            .debug_selector(move || selector.to_string())
                            .named(Role::Button, label.clone())
                            .reachable(minicode_outline(&look))
                            .tooltip(tooltip(label))
                            .flex()
                            .flex_1()
                            .h_full()
                            .min_w_0()
                            .items_center()
                            .gap(px(5.))
                            .pl(px(6.))
                            .pr(px(6.))
                            .rounded(RADIUS_DESKTOP.sm)
                            .on_click(select)
                            .child(
                                div().flex_1().min_w_0().child(
                                    div()
                                        .truncate()
                                        .text_step(PX_13)
                                        .line_height(px(18.))
                                        .text_color(look.text)
                                        .when(self.selected, |title| {
                                            title.font_weight(FontWeight::MEDIUM)
                                        })
                                        .child(job.title.clone()),
                                ),
                            ),
                    )
                    .children(self.actions.can_request(job).then(|| {
                        let selector = format!("jobs-stop-{key}");
                        let verb = stop_label(job);
                        div()
                            .id(SharedString::from(selector.clone()))
                            .debug_selector(move || selector.clone())
                            .named(Role::Button, format!("{verb} {}", job.title))
                            .reachable(minicode_outline(&look))
                            .tooltip(tooltip(if verb == "Unqueue" {
                                "Cancel this job even if it starts before the request arrives"
                            } else {
                                "Stop this job"
                            }))
                            .flex_none()
                            .mr(px(3.))
                            .px(px(5.))
                            .py(px(2.))
                            .rounded(RADIUS_DESKTOP.sm)
                            .text_step(PX_12)
                            .text_color(danger)
                            .opacity(0.)
                            .group_hover(id.clone(), |style| style.opacity(1.))
                            .focus_visible(|style| style.opacity(1.))
                            .hover(move |style| style.bg(hover))
                            .on_click(stop)
                            .child(verb)
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_none()
                            .w(px(23.))
                            .child(status_mark(id.as_ref(), &state, &look, cx)),
                    ),
            )
            .children(error.map(|error| {
                div()
                    .px(px(6.))
                    .truncate()
                    .text_step(PX_11)
                    .text_color(danger)
                    .child(error.to_owned())
            }))
    }
}
