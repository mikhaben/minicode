use gpui::{
    AnyElement, App, ClickEvent, Div, FontWeight, IntoElement, Role, SharedString, Window, div,
    prelude::*, px,
};
use minicode_connection::minicode_protocol::jobs::Job;
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::badge::BadgeTone;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::tooltip::tooltip;
use minicode_ui::type_scale::{PX_11, PX_12, PX_13, TypeScaled};
use minicode_ui::{
    Orb, OrbColors, OrbPalette, OrbPaletteMode, OrbState, OrbStatusColors, TaskMark, orb_family,
    theme,
};

use super::state::{JobDisplayState, StopRequests, classify_job, queue_removed, stop_label};

pub(crate) const SESSION_JOB_ROW_HEIGHT: f32 = 40.;

pub fn job_status_label(job: &Job, state: &JobDisplayState) -> String {
    if queue_removed(job) {
        return "Removed from queue".into();
    }
    state.label()
}

fn status_mark(
    id: &str,
    state: &JobDisplayState,
    footer: bool,
    look: &Theme,
    cx: &App,
) -> AnyElement {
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
        JobDisplayState::Running if footer => orb.task_mark(TaskMark::Working).into_any_element(),
        JobDisplayState::Running => orb.state(OrbState::Working).into_any_element(),
        JobDisplayState::SendingSource => orb.state(OrbState::Sending).into_any_element(),
        JobDisplayState::MachineOffline { .. } if !footer => {
            orb.state(OrbState::Reconnect).into_any_element()
        }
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
    pub machine_name: Option<&'a str>,
    pub offline: bool,
    pub selected: bool,
    pub footer: bool,
}

impl JobRow<'_> {
    pub fn render(
        self,
        cx: &App,
        select: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        stop: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Div {
        let job = self.job;
        self.render_in_composer(cx, &job.id, None, select, stop)
    }

    pub(crate) fn render_in_composer(
        self,
        cx: &App,
        key: &str,
        agent: Option<&str>,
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
        let prefix = if self.footer { "chat-job" } else { "jobs-row" };
        let id = SharedString::from(format!("{prefix}-{key}"));
        let error = self.actions.error(job);
        let mut label = match error {
            Some(error) if self.footer => format!("{} · {status} · {error}", job.title),
            _ => format!("{} · {status}", job.title),
        };
        if let Some(agent) = agent {
            label.push_str(" · ");
            label.push_str(agent);
        }
        let mark = div()
            .flex()
            .items_center()
            .justify_center()
            .flex_none()
            .w(px(if self.footer { 18. } else { 23. }))
            .child(status_mark(id.as_ref(), &state, self.footer, &look, cx))
            .into_any_element();
        let (leading, trailing) = if self.footer {
            (Some(mark), None)
        } else {
            (None, Some(mark))
        };
        let supporting = if self.footer {
            error
                .map(str::to_owned)
                .or_else(|| match (&state, self.machine_name) {
                    (JobDisplayState::Running, name)
                    | (JobDisplayState::Waiting { position: Some(_) }, name) => {
                        name.map(str::to_owned)
                    }
                    (_, Some(name)) => Some(format!("{name} · {status}")),
                    (_, None) => Some(status.clone()),
                })
        } else {
            None
        };
        let supporting = match (agent, supporting) {
            (Some(agent), Some(text)) => Some(format!("{agent} · {text}")),
            (Some(agent), None) => Some(agent.to_owned()),
            (None, text) => text,
        };
        let selector = id.clone();
        let hover = look.fill_subtle;
        let danger = look.failed;
        let supporting_ink = if error.is_some() || self.offline || state.tone() == BadgeTone::Bad {
            danger
        } else {
            look.text_tertiary
        };
        div()
            .flex()
            .flex_col()
            .w_full()
            .child(
                div()
                    .group(id.clone())
                    .w_full()
                    .h(px(if self.footer {
                        SESSION_JOB_ROW_HEIGHT - 2.
                    } else {
                        30.
                    }))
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
                            .pr(px(if self.footer { 3. } else { 6. }))
                            .rounded(RADIUS_DESKTOP.sm)
                            .on_click(select)
                            .children(leading)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .truncate()
                                            .text_step(PX_13)
                                            .line_height(px(18.))
                                            .text_color(look.text)
                                            .when(self.selected, |title| {
                                                title.font_weight(FontWeight::MEDIUM)
                                            })
                                            .child(job.title.clone()),
                                    )
                                    .children(supporting.map(|supporting| {
                                        div()
                                            .truncate()
                                            .text_step(PX_11)
                                            .line_height(px(15.))
                                            .text_color(supporting_ink)
                                            .child(supporting)
                                    })),
                            ),
                    )
                    .children(self.actions.can_request(job).then(|| {
                        let prefix = if self.footer {
                            "chat-job-stop"
                        } else {
                            "jobs-stop"
                        };
                        let selector = format!("{prefix}-{key}");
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
                            .when(!self.footer, |action| {
                                action
                                    .opacity(0.)
                                    .group_hover(id, |style| style.opacity(1.))
                                    .focus_visible(|style| style.opacity(1.))
                            })
                            .hover(move |style| style.bg(hover))
                            .on_click(stop)
                            .child(verb)
                    }))
                    .children(trailing),
            )
            .children(error.filter(|_| !self.footer).map(|error| {
                div()
                    .px(px(6.))
                    .truncate()
                    .text_step(PX_11)
                    .text_color(danger)
                    .child(error.to_owned())
            }))
    }
}
