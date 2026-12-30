use std::path::{Component, Path, PathBuf};

use gpui::{
    AnyElement, App, Context, Div, FontWeight, IntoElement, SharedString, div, prelude::*, px,
};
use minicode_app_client::rules::time::{format_clock, format_date, format_elapsed};
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::jobs::{Job, JobRole};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::badge::BadgeTone;
use minicode_ui::controls::section_label;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::tooltip::tooltip;
use minicode_ui::type_scale::{PX_11, PX_12, PX_13, PX_15, TypeScaled};
use minicode_ui::{Button, ButtonSize, IconButton, IconButtonSize, Note, NoteTone, theme};

use super::row::job_status_label;
use super::state::{JobDisplayState, classify_job, job_machine, queue_removed, stop_label};
use super::view::JobsView;
use crate::scope::Scope;

fn safe_local_file_path(dir: &str, rel: &str) -> Option<PathBuf> {
    let rel_path = Path::new(rel);
    if rel_path.as_os_str().is_empty() {
        return None;
    }
    for comp in rel_path.components() {
        match comp {
            Component::Normal(_) => {}
            _ => return None,
        }
    }
    Some(Path::new(dir).join(rel_path))
}

fn timestamp(at: i64, now: i64, cx: &App) -> String {
    let dates = minicode_app_core::clock::system_dates();
    let tz = jiff::tz::TimeZone::system();
    let date = format_date(at, now, &tz, dates.as_ref());
    let clock = format_clock(
        at,
        crate::settings::accounts::usage_clock(cx),
        &tz,
        dates.as_ref(),
    );
    format!("{date} · {clock}")
}

fn elapsed(start: i64, end: i64) -> String {
    format_elapsed(Some(end.saturating_sub(start))).unwrap_or_default()
}

fn fact(label: &'static str, value: impl IntoElement, look: &Theme) -> Div {
    div()
        .flex()
        .flex_none()
        .w_full()
        .h(px(22.))
        .min_w_0()
        .items_center()
        .gap(px(6.))
        .text_step(PX_12)
        .child(
            div()
                .flex_none()
                .w(px(77.))
                .text_color(look.text_tertiary)
                .child(label),
        )
        .child(div().min_w_0().flex_1().child(value))
}

fn fact_text(label: &'static str, value: String, look: &Theme) -> Div {
    fact(
        label,
        div()
            .id(label)
            .truncate()
            .tooltip(tooltip(value.clone()))
            .child(value),
        look,
    )
}

impl JobsView {
    fn render_job_session(&self, job: &Job, cx: &Context<Self>) -> Option<Div> {
        let session_id = job.session_id.as_ref()?;
        let look = *theme(cx);
        let scope = Scope {
            env: if job.role == JobRole::Runner {
                job.origin_env.clone()
            } else {
                (self.machine.id != MachineId::local()).then(|| self.machine.id.0.clone())
            },
        };
        let row_id = scope.id(session_id);
        let Some(workspace) = self.workspace.clone() else {
            return Some(fact_text("Session", session_id.clone(), &look));
        };
        let Some(title) = workspace
            .upgrade()
            .and_then(|workspace| workspace.read(cx).jobs_session_title(&row_id))
        else {
            return Some(fact_text("Session", session_id.clone(), &look));
        };
        let copy_workspace = workspace.clone();
        let copy_id = row_id.clone();
        let open = div()
            .id("jobs-source-session")
            .debug_selector(|| "source-session".into())
            .named(gpui::Role::Button, format!("Open {title} in its own tab"))
            .reachable(minicode_outline(&look))
            .tooltip(tooltip("Open session in its own tab"))
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(4.))
            .rounded(RADIUS_DESKTOP.sm)
            .text_color(look.accent)
            .hover(move |style| style.bg(look.fill_subtle))
            .child(div().truncate().child(title))
            .child(Icon::new(HugeIcon::ExternalLink, px(11.), look.accent))
            .on_click(move |_, window, cx| {
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.open_agent(&row_id, window, cx)
                });
            });
        Some(fact(
            "Session",
            div()
                .flex()
                .items_center()
                .gap(px(2.))
                .ml(px(-5.))
                .child(
                    IconButton::new(
                        "jobs-copy-session-id",
                        HugeIcon::Copy,
                        px(13.),
                        "Copy session ID",
                    )
                    .size(IconButtonSize::Small)
                    .on_click(move |_, _, cx| {
                        let _ = copy_workspace.update(cx, |workspace, cx| {
                            workspace.copy_session_id(&copy_id, cx);
                        });
                    }),
                )
                .child(open),
            &look,
        ))
    }

    fn render_facts(&self, job: &Job, offline: bool, look: &Theme, cx: &Context<Self>) -> Div {
        let now = jiff::Timestamp::now().as_millisecond();
        let (machine, icon) =
            self.machine_identity(job_machine(job), job.machine_name.as_deref(), cx);
        let machine = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(Icon::new(icon, px(14.), look.text_secondary))
            .child(div().truncate().child(machine));
        let current = if offline { job.updated_at } else { now };
        let end = job.ended_at.unwrap_or(current);
        let elapsed_label = if job.started_at.is_some() {
            if offline {
                "Last runtime"
            } else if job.ended_at.is_some() {
                "Duration"
            } else {
                "Elapsed"
            }
        } else if job.queued_at.is_some() {
            "Queue time"
        } else {
            "Transfer time"
        };
        let start = job.started_at.or(job.queued_at).unwrap_or(job.created_at);
        let (when, at) = if let Some(started) = job.started_at {
            ("Started", started)
        } else if let Some(queued) = job.queued_at {
            ("Queued", queued)
        } else {
            ("Created", job.created_at)
        };
        let queue_time = job
            .started_at
            .zip(job.queued_at)
            .map(|(started, queued)| elapsed(queued, started));
        let sha = job.commit_sha.as_ref().map(|sha| {
            fact(
                "Commit",
                div()
                    .id("jobs-commit")
                    .truncate()
                    .tooltip(tooltip(sha.clone()))
                    .font_family(minicode_ui::font::mono_family(cx))
                    .child(sha.chars().take(12).collect::<String>()),
                look,
            )
        });
        let column = || div().flex().flex_col().flex_1().min_w(px(184.)).gap(px(2.));
        div()
            .debug_selector(|| "job-details".into())
            .flex()
            .flex_none()
            .w_full()
            .flex_wrap()
            .items_start()
            .gap_y(px(4.))
            .gap_x(px(24.))
            .py(px(8.))
            .border_b_1()
            .border_color(look.stroke_separator)
            .child(
                column()
                    .child(fact("Machine", machine, look))
                    .children(self.render_job_session(job, cx))
                    .child(fact_text("Folder", job.cwd.clone(), look))
                    .children(
                        (!job.locks.is_empty())
                            .then(|| fact_text("Locks", job.locks.join(", "), look)),
                    )
                    .children(sha),
            )
            .child(
                column()
                    .child(fact_text(elapsed_label, elapsed(start, end), look))
                    .child(fact_text(when, timestamp(at, now, cx), look))
                    .children(job.ended_at.map(|ended| {
                        fact_text(
                            if queue_removed(job) {
                                "Removed"
                            } else {
                                "Finished"
                            },
                            timestamp(ended, now, cx),
                            look,
                        )
                    }))
                    .children(queue_time.map(|time| fact_text("Queue time", time, look))),
            )
    }

    pub(super) fn render_detail(&self, cx: &Context<Self>) -> AnyElement {
        let look = *theme(cx);
        let Some(job) = self.selected_job() else {
            return div()
                .flex_1()
                .p_4()
                .text_step(PX_13)
                .text_color(look.text_tertiary)
                .children(
                    self.selected_error
                        .as_ref()
                        .map(|error| Note::new("jobs-detail-error", NoteTone::Bad, error.clone())),
                )
                .children(
                    (self.selected_id.is_some() && self.selected_error.is_none())
                        .then_some("Loading job…"),
                )
                .into_any_element();
        };
        let offline = self.is_job_machine_offline(job);
        let state = if self.stop_requests.pending(job) {
            JobDisplayState::StopPending
        } else {
            classify_job(job, offline)
        };
        let label = job_status_label(job, &state);
        let color = match state.tone() {
            BadgeTone::Ok => look.done,
            BadgeTone::Bad => look.failed,
            BadgeTone::Warn => look.needs,
            _ => look.text_tertiary,
        };
        let reason = match &state {
            JobDisplayState::NotStarted { message } | JobDisplayState::Lost { message } => {
                Some(message.as_str())
            }
            _ => None,
        };
        let stop_id = job.id.clone();
        let stop = self.stop_requests.can_request(job).then(|| {
            div()
                .debug_selector(|| "jobs-detail-stop".to_owned())
                .child(
                    Button::secondary("jobs-detail-stop", stop_label(job))
                        .size(ButtonSize::Compact)
                        .danger(true)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.stop_job(stop_id.clone(), cx);
                        })),
                )
        });

        div()
            .debug_selector(|| "job-inspector".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .px(px(18.))
            .py(px(14.))
            .gap(px(8.))
            .child(
                div()
                    .debug_selector(|| "job-heading".into())
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .id("jobs-detail-title")
                            .flex_1()
                            .truncate()
                            .text_step(PX_15)
                            .font_weight(FontWeight::SEMIBOLD)
                            .tooltip(tooltip(job.title.clone()))
                            .child(job.title.clone()),
                    )
                    .child(
                        div()
                            .id("jobs-detail-status")
                            .debug_selector(|| "jobs-detail-status".into())
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap(px(5.))
                            .tooltip(tooltip(label.clone()))
                            .child(div().size(px(6.)).flex_none().rounded_full().bg(color))
                            .child(
                                div()
                                    .truncate()
                                    .text_step(PX_12)
                                    .text_color(color)
                                    .child(label),
                            ),
                    )
                    .children(stop),
            )
            .children(
                reason
                    .or_else(|| self.stop_requests.error(job))
                    .map(|text| {
                        div()
                            .text_step(PX_12)
                            .text_color(look.failed)
                            .child(text.to_owned())
                    }),
            )
            .child(self.render_facts(job, offline, &look, cx))
            .child(self.render_output(job, cx))
            .children(self.render_job_device_panel(job, cx))
            .children(self.render_collected_files(cx))
            .into_any_element()
    }

    fn render_collected_files(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let count = self.selected_files.len() + self.selected_warnings.len();
        if count == 0 {
            return None;
        }
        let look = *theme(cx);
        let entity = cx.entity();
        Some(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .min_w_0()
                .child(section_label("Collected files", cx))
                .children(self.selected_files_dir.as_ref().map(|dir| {
                    div()
                        .id("jobs-files-folder")
                        .truncate()
                        .tooltip(tooltip(dir.clone()))
                        .text_step(PX_11)
                        .text_color(look.text_tertiary)
                        .child(dir.clone())
                }))
                .child(
                    gpui::uniform_list("jobs-files", count, move |range, _, cx| {
                        entity.read(cx).collected_file_rows(range, cx)
                    })
                    .w_full()
                    .h(px(28. * count.min(3) as f32)),
                )
                .into_any_element(),
        )
    }

    fn collected_file_rows(&self, range: std::ops::Range<usize>, cx: &App) -> Vec<AnyElement> {
        let look = *theme(cx);
        let local_dir = (self.machine.id == MachineId::local())
            .then_some(self.selected_files_dir.as_deref())
            .flatten();
        range
            .map(|index| {
                let Some(entry) = self.selected_files.get(index) else {
                    return div()
                        .h(px(28.))
                        .truncate()
                        .text_step(PX_12)
                        .text_color(look.failed)
                        .children(
                            self.selected_warnings
                                .get(index - self.selected_files.len())
                                .cloned(),
                        )
                        .into_any_element();
                };
                let label = format!("{} ({} B)", entry.path, entry.size);
                let path = local_dir.and_then(|dir| safe_local_file_path(dir, &entry.path));
                div()
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .id(SharedString::from(format!("jobs-file-{}", entry.path)))
                            .flex_1()
                            .truncate()
                            .text_step(PX_12)
                            .tooltip(tooltip(label.clone()))
                            .child(label),
                    )
                    .children(path.map(|path| {
                        let open = path.clone();
                        div()
                            .flex()
                            .child(
                                Button::ghost(
                                    SharedString::from(format!("jobs-open-{}", entry.path)),
                                    "Open",
                                )
                                .size(ButtonSize::Compact)
                                .on_click(move |_, _, cx| cx.open_with_system(&open)),
                            )
                            .child(
                                Button::ghost(
                                    SharedString::from(format!("jobs-reveal-{}", entry.path)),
                                    "Reveal",
                                )
                                .size(ButtonSize::Compact)
                                .on_click(move |_, _, cx| cx.reveal_path(&path)),
                            )
                    }))
                    .into_any_element()
            })
            .collect()
    }
}
