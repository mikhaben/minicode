use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use gpui::{AnyElement, Context, FontWeight, IntoElement, SharedString, div, list, prelude::*, px};
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::jobs::{JobRole, RemoteMachineJobsStatus};
use minicode_connection::minicode_protocol::remote::MachineConnection;
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::badge::{Badge, BadgeTone};
use minicode_ui::controls::{Facts, section_label};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::type_scale::{PX_12, PX_13, PX_15, TypeScaled};
use minicode_ui::{Button, Note, NoteTone, theme};

use super::state::{can_stop, classify_job, local_output_notice, machine_slots_label};
use super::view::JobsView;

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

impl JobsView {
    fn relative_contact(&self, at: i64) -> String {
        let dates = minicode_app_core::clock::system_dates();
        minicode_app_client::rules::time::format_relative(
            at,
            jiff::Timestamp::now().as_millisecond(),
            &jiff::tz::TimeZone::system(),
            dates.as_ref(),
        )
    }

    pub(super) fn render_machine_strip(&self, cx: &Context<Self>) -> AnyElement {
        let look = *theme(cx);
        let mut strip = div().flex().flex_wrap().items_center().gap(px(8.));
        if let Some(active) = &self.active {
            strip = strip.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded(RADIUS_DESKTOP.sm)
                    .bg(look.fill_subtle)
                    .px_3()
                    .py(px(4.))
                    .text_step(PX_12)
                    .child(Icon::new(HugeIcon::Laptop, px(13.), look.text_tertiary))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(look.text)
                            .child("This Mac"),
                    )
                    .child(
                        div()
                            .text_color(look.text_tertiary)
                            .child(machine_slots_label(active)),
                    ),
            );
        }
        let mut remote_counts: HashMap<&str, (usize, usize)> = HashMap::new();
        if let Some(active) = &self.active {
            for job in &active.running {
                if job.role == JobRole::Origin
                    && let Some(env) = job.machine_id.as_deref()
                {
                    remote_counts.entry(env).or_default().0 += 1;
                }
            }
            for job in &active.queued {
                if job.role == JobRole::Origin
                    && let Some(env) = job.machine_id.as_deref()
                {
                    remote_counts.entry(env).or_default().1 += 1;
                }
            }
        }
        let cached_remote: HashMap<&str, &RemoteMachineJobsStatus> = self
            .active
            .as_ref()
            .map(|a| {
                a.remote_machines
                    .iter()
                    .map(|m| (m.environment_id.as_str(), m))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(local_dev) = self.render_machine_device_pill(None, cx) {
            strip = strip.child(local_dev);
        }
        for machine in &self.machines {
            let cached = cached_remote.get(machine.environment_id.as_str()).copied();
            let (running, queued) = cached
                .map(|c| (c.running as usize, c.queued as usize))
                .unwrap_or_else(|| {
                    remote_counts
                        .get(machine.environment_id.as_str())
                        .copied()
                        .unwrap_or((0, 0))
                });
            let (status, tone) = match machine.connection {
                MachineConnection::Connected => ("Connected", BadgeTone::Ok),
                MachineConnection::Offline => ("Offline", BadgeTone::Warn),
                MachineConnection::Disconnected | MachineConnection::Unknown => {
                    ("Disconnected", BadgeTone::Neutral)
                }
            };
            let detail_text = if machine.connection == MachineConnection::Connected {
                cached.and_then(|c| {
                    let slots = c.slots?;
                    let mut parts = vec![format!("{}/{} slots", c.running, slots)];
                    if c.queued > 0 {
                        parts.push(format!("{} queued", c.queued));
                    }
                    if c.paused {
                        parts.push("paused".to_owned());
                    }
                    Some(parts.join(" · "))
                })
            } else {
                cached
                    .and_then(|c| c.last_contact_at)
                    .map(|at| self.relative_contact(at))
                    .filter(|s| !s.is_empty())
                    .map(|rel| format!("last reached {rel}"))
            };
            strip = strip.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded(RADIUS_DESKTOP.sm)
                    .bg(look.fill_subtle)
                    .px_3()
                    .py(px(4.))
                    .text_step(PX_12)
                    .child(Icon::new(HugeIcon::Laptop, px(13.), look.text_tertiary))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(look.text)
                            .child(machine.name.clone()),
                    )
                    .child(
                        Badge::new(
                            SharedString::from(format!("jobs-machine-{}", machine.id)),
                            status,
                        )
                        .tone(tone),
                    )
                    .children(
                        detail_text.map(|text| div().text_color(look.text_tertiary).child(text)),
                    )
                    .when(
                        cached.is_none()
                            && machine.connection == MachineConnection::Connected
                            && (running > 0 || queued > 0),
                        |row| {
                            row.child(
                                div()
                                    .text_color(look.text_tertiary)
                                    .child(format!("{running} running · {queued} queued")),
                            )
                        },
                    ),
            );
            if let Some(remote_dev) =
                self.render_machine_device_pill(Some(machine.environment_id.as_str()), cx)
            {
                strip = strip.child(remote_dev);
            }
        }
        strip.into_any_element()
    }

    pub(super) fn render_log_line(&self, ix: usize, cx: &Context<Self>) -> AnyElement {
        let look = *theme(cx);
        let text = self
            .log_buffer
            .line(ix)
            .map(|line| line.text.clone())
            .unwrap_or_default();
        div()
            .w_full()
            .px_3()
            .py(px(1.))
            .font_family(minicode_ui::font::mono_family(cx))
            .text_step(PX_12)
            .text_color(look.text)
            .child(text)
            .into_any_element()
    }

    pub(super) fn render_detail(&self, cx: &Context<Self>) -> AnyElement {
        let look = *theme(cx);
        let Some(job) = self
            .selected_id
            .as_deref()
            .and_then(|id| self.find_job(id))
            .or(self.selected_detail.as_ref())
            .cloned()
        else {
            return div()
                .flex_1()
                .p_6()
                .text_step(PX_13)
                .text_color(look.text_tertiary)
                .child("Select a job to inspect its status and output.")
                .into_any_element();
        };

        let offline = self.is_job_machine_offline(&job);
        let state = classify_job(&job, offline);
        let stop_id = job.id.clone();
        let stop_disabled = job.stop_requested.is_some();

        let mut facts = Facts::new()
            .row("Status", Some(state.label()))
            .row(
                "Machine",
                Some(
                    job.machine_name
                        .clone()
                        .unwrap_or_else(|| "This Mac".to_owned()),
                ),
            )
            .row(
                "Commit",
                job.commit_sha
                    .as_ref()
                    .map(|sha| sha.chars().take(12).collect::<String>()),
            )
            .row("Session", job.session_id.clone());
        if !job.locks.is_empty() {
            facts = facts.row("Locks", Some(job.locks.join(", ")));
        }

        let mut detail = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .h_full()
            .p_5()
            .gap_4()
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_step(PX_15)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(look.text)
                                    .child(job.title.clone()),
                            )
                            .child(
                                Badge::new("jobs-detail-badge", state.label()).tone(state.tone()),
                            ),
                    )
                    .children(can_stop(&job).then(|| {
                        div()
                            .debug_selector(|| "jobs-detail-stop".to_owned())
                            .child(
                                Button::secondary("jobs-detail-stop", "Stop")
                                    .danger(true)
                                    .disabled(stop_disabled)
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        view.stop_job(stop_id.clone(), cx);
                                    })),
                            )
                    })),
            )
            .child(div().flex_none().child(facts))
            .children(self.render_job_device_panel(&job, cx));

        if let Some(notice) = local_output_notice(&job) {
            detail = detail.child(Note::new("jobs-local-output", NoteTone::Plain, notice));
        } else {
            let dropped = self.log_buffer.dropped_bytes();
            let empty_log = self.log_buffer.is_empty();
            let entity = cx.entity().clone();
            detail = detail
                .child(section_label("Output", cx))
                .children((dropped > 0).then(|| {
                    Note::new(
                        "jobs-log-dropped",
                        NoteTone::Plain,
                        format!("Earlier output truncated ({dropped} bytes omitted)."),
                    )
                }))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h(px(120.))
                        .w_full()
                        .rounded(RADIUS_DESKTOP.sm)
                        .bg(look.fill_subtle)
                        .py_2()
                        .child(if empty_log {
                            div()
                                .px_3()
                                .font_family(minicode_ui::font::mono_family(cx))
                                .text_step(PX_12)
                                .text_color(look.text_tertiary)
                                .child("No output yet.")
                                .into_any_element()
                        } else {
                            div()
                                .absolute()
                                .inset_0()
                                .child(
                                    list(self.log_feed.state().clone(), move |ix, _, cx| {
                                        entity.update(cx, |view, cx| view.render_log_line(ix, cx))
                                    })
                                    .size_full(),
                                )
                                .child(self.log_feed.scrollbar())
                                .into_any_element()
                        }),
                );
        }

        if !self.selected_files.is_empty() || !self.selected_warnings.is_empty() {
            let is_local = self.machine.id == MachineId::local();
            let local_dir = is_local
                .then_some(self.selected_files_dir.as_deref())
                .flatten();
            let mut files_col = div().flex().flex_col().gap(px(4.));
            for entry in &self.selected_files {
                let label = format!("{} ({} B)", entry.path, entry.size);
                let full_path = local_dir.and_then(|dir| safe_local_file_path(dir, &entry.path));
                files_col = files_col.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(div().text_step(PX_12).text_color(look.text).child(label))
                        .children(full_path.map(|path| {
                            let open_path = path.clone();
                            let reveal_path = path;
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    Button::ghost(
                                        SharedString::from(format!("jobs-open-{}", entry.path)),
                                        "Open",
                                    )
                                    .on_click(
                                        move |_, _, cx| {
                                            cx.open_with_system(&open_path);
                                        },
                                    ),
                                )
                                .child(
                                    Button::ghost(
                                        SharedString::from(format!("jobs-reveal-{}", entry.path)),
                                        "Reveal",
                                    )
                                    .on_click(
                                        move |_, _, cx| {
                                            cx.reveal_path(&reveal_path);
                                        },
                                    ),
                                )
                        })),
                );
            }
            for warning in &self.selected_warnings {
                files_col = files_col.child(
                    div()
                        .text_step(PX_12)
                        .text_color(look.failed)
                        .child(warning.clone()),
                );
            }
            detail = detail.child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(section_label("Collected files", cx))
                    .children(self.selected_files_dir.as_ref().map(|dir| {
                        div()
                            .text_step(PX_12)
                            .text_color(look.text_tertiary)
                            .child(dir.clone())
                    }))
                    .child(files_col),
            );
        }

        detail.into_any_element()
    }
}
