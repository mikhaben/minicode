use gpui::{AnyElement, Context, FontWeight, IntoElement, SharedString, Task, div, prelude::*, px};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::jobs::{
    Job, JobStopParams, JobsActiveParams, JobsActiveState, JobsActiveTopic, JobsStop,
    RemoteMachineJobsStatus,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::Button;
use minicode_ui::badge::Badge;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::type_scale::{PX_12, TypeScaled};

use super::{SessionEvent, SessionView};
use crate::jobs::{
    can_stop, classify_job, is_job_machine_offline, is_remote_child_active_state,
    remote_state_str_label,
};
use crate::machine::Machine;

const MAX_CHAT_STRIP_ROWS: usize = 3;

pub(super) struct SessionJobs {
    active: Vec<Job>,
    remote_machines: Vec<RemoteMachineJobsStatus>,
    stop_error: Option<String>,
    _feed: Option<Task<()>>,
    stop_task: Option<Task<()>>,
}

impl SessionJobs {
    pub(super) fn follow(
        machine: &Machine,
        session_id: &str,
        cx: &mut Context<SessionView>,
    ) -> Self {
        let subscribed = machine.subscribe::<JobsActiveTopic>(JobsActiveParams { app: None }, cx);
        let sid = session_id.to_owned();
        let feed = cx.spawn(async move |view, cx| {
            let Ok(mut stream) = subscribed else {
                return;
            };
            while let Some(step) = stream.next().await {
                let Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) = step else {
                    continue;
                };
                let matching = jobs_for_session(&data, &sid);
                let remotes = data.remote_machines;
                if view
                    .update(cx, |view, cx| {
                        if view.session_jobs.active != matching
                            || view.session_jobs.remote_machines != remotes
                        {
                            view.session_jobs.active = matching;
                            view.session_jobs.remote_machines = remotes;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
        });
        Self {
            active: Vec::new(),
            remote_machines: Vec::new(),
            stop_error: None,
            _feed: Some(feed),
            stop_task: None,
        }
    }
}

fn jobs_for_session(state: &JobsActiveState, session_id: &str) -> Vec<Job> {
    state
        .running
        .iter()
        .chain(state.queued.iter())
        .filter(|job| job.session_id.as_deref() == Some(session_id))
        .cloned()
        .collect()
}

impl SessionView {
    pub(super) fn render_jobs_line(&self, look: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        let active_remote: Vec<_> = self
            .agent_feeds
            .remote_watched()
            .into_iter()
            .filter(|(_, remote)| is_remote_child_active_state(&remote.state))
            .collect();
        let total = self.session_jobs.active.len() + active_remote.len();
        if total == 0 && self.session_jobs.stop_error.is_none() {
            return None;
        }
        let mut strip = div().flex().flex_col().w_full().gap(px(4.)).mb(px(6.));
        let mut shown = 0usize;

        for job in &self.session_jobs.active {
            if shown >= MAX_CHAT_STRIP_ROWS {
                break;
            }
            shown += 1;
            let offline = is_job_machine_offline(job, &self.session_jobs.remote_machines, &[]);
            let state = classify_job(job, offline);
            let job_id = job.id.clone();
            let stop_disabled = job.stop_requested.is_some();
            let where_text = job
                .machine_name
                .as_ref()
                .map(|m| format!(" · {m}"))
                .unwrap_or_default();
            strip = strip.child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .rounded(RADIUS_DESKTOP.sm)
                    .bg(look.fill_subtle)
                    .px_3()
                    .py(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .min_w_0()
                            .child(Icon::new(HugeIcon::Terminal, px(13.), look.text_tertiary))
                            .child(
                                div()
                                    .truncate()
                                    .text_step(PX_12)
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(look.text)
                                    .child(format!("{}{}", job.title, where_text)),
                            )
                            .child(
                                Badge::new(
                                    SharedString::from(format!("chat-job-{}", job.id)),
                                    state.label(),
                                )
                                .tone(state.tone()),
                            ),
                    )
                    .children(can_stop(job).then(|| {
                        Button::ghost(
                            SharedString::from(format!("chat-job-stop-{}", job.id)),
                            "Stop",
                        )
                        .danger(true)
                        .disabled(stop_disabled)
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.stop_session_job(job_id.clone(), cx);
                        }))
                    })),
            );
        }

        for (child_id, remote) in active_remote {
            if shown >= MAX_CHAT_STRIP_ROWS {
                break;
            }
            shown += 1;
            let state_word = remote_state_str_label(&remote.state);
            let state_label = if remote.offline {
                format!("{state_word} (offline)")
            } else {
                state_word.to_owned()
            };
            strip = strip.child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .rounded(RADIUS_DESKTOP.sm)
                    .bg(look.fill_subtle)
                    .px_3()
                    .py(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .min_w_0()
                            .child(Icon::new(HugeIcon::Laptop, px(13.), look.text_tertiary))
                            .child(
                                div()
                                    .truncate()
                                    .text_step(PX_12)
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(look.text)
                                    .child(format!("{} · {}", remote.title, remote.machine_name)),
                            )
                            .child(Badge::new(
                                SharedString::from(format!("chat-remote-agent-{child_id}")),
                                state_label,
                            )),
                    ),
            );
        }

        let extra = total.saturating_sub(shown);
        if extra > 0 {
            strip = strip.child(div().flex().items_center().child(
                Button::ghost("chat-jobs-more", format!("{extra} more")).on_click(cx.listener(
                    |_, _, _, cx| {
                        cx.emit(SessionEvent::OpenJobs);
                    },
                )),
            ));
        }

        if let Some(error) = self.session_jobs.stop_error.as_ref() {
            strip = strip.child(
                div()
                    .px_3()
                    .text_step(PX_12)
                    .text_color(look.failed)
                    .child(error.clone()),
            );
        }

        Some(strip.into_any_element())
    }

    fn stop_session_job(&mut self, job_id: String, cx: &mut Context<Self>) {
        self.session_jobs.stop_error = None;
        let req = self.machine.request::<JobsStop>(
            JobStopParams {
                app: None,
                job_id,
                by: None,
            },
            cx,
        );
        self.session_jobs.stop_task = Some(cx.spawn(async move |view, cx| {
            let result = req.await;
            let _ = view.update(cx, |view, cx| {
                if let Err(error) = result {
                    view.session_jobs.stop_error = Some(error.to_string());
                    cx.notify();
                }
            });
        }));
    }
}
