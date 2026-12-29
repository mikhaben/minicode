use gpui::{AnyElement, Context, FontWeight, IntoElement, SharedString, Task, div, prelude::*, px};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::jobs::{
    Job, JobStopParams, JobsActiveParams, JobsActiveState, JobsActiveTopic, JobsStop,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::Button;
use minicode_ui::badge::Badge;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::type_scale::{PX_12, TypeScaled};

use super::SessionView;
use crate::jobs::{can_stop, classify_job};
use crate::machine::Machine;

pub(super) struct SessionJobs {
    active: Vec<Job>,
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
                if view
                    .update(cx, |view, cx| {
                        if view.session_jobs.active != matching {
                            view.session_jobs.active = matching;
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
            _feed: Some(feed),
            stop_task: None,
        }
    }

    pub(super) fn empty() -> Self {
        Self {
            active: Vec::new(),
            _feed: None,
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
        let has_jobs = !self.session_jobs.active.is_empty();
        let remote_children: Vec<_> = self.agent_feeds.remote_watched().into_iter().collect();
        if !has_jobs && remote_children.is_empty() {
            return None;
        }
        let mut strip = div().flex().flex_col().w_full().gap(px(4.)).mb(px(6.));
        for job in &self.session_jobs.active {
            let state = classify_job(job, false);
            let job_id = job.id.clone();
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
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.stop_session_job(job_id.clone(), cx);
                        }))
                    })),
            );
        }
        for (child_id, remote) in remote_children {
            let state_label = if remote.offline {
                format!("{} (offline)", remote.state)
            } else {
                remote.state.clone()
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
        Some(strip.into_any_element())
    }

    fn stop_session_job(&mut self, job_id: String, cx: &mut Context<Self>) {
        let req = self.machine.request::<JobsStop>(
            JobStopParams {
                app: None,
                job_id,
                by: None,
            },
            cx,
        );
        self.session_jobs.stop_task = Some(cx.spawn(async move |_, _| {
            let _ = req.await;
        }));
    }
}
