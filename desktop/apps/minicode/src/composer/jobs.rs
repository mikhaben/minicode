use gpui::{AnyElement, Context, IntoElement, Role, Task, Window, div, list, prelude::*, px};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::jobs::{
    Job, JobStatus, JobStopParams, JobsActiveParams, JobsActiveState, JobsActiveTopic, JobsStop,
    RemoteMachineJobsStatus,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::focus::{ButtonFocus, TracksButton};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::list::{Row, RowList};
use minicode_ui::locator::{Target, locator};
use minicode_ui::menu::picker::{picker_panel, picker_popover};
use minicode_ui::popover::{Align, Dismiss, Side};
use minicode_ui::tooltip::tooltip;
use minicode_ui::{Anchor, AnchorSlot, PopoverOptions};

use super::{Composer, ComposerEvent, plain_button};
use crate::jobs::row::{JobRow, SESSION_JOB_ROW_HEIGHT as ROW_HEIGHT};
use crate::jobs::state::{StopRequests, classify_job, is_job_machine_offline};
use crate::machine::Machine;

const MAX_POPOVER_HEIGHT: f32 = ROW_HEIGHT * 5. + 8.;

pub(super) struct SessionJobs {
    jobs: Vec<Job>,
    remote_machines: Vec<RemoteMachineJobsStatus>,
    active_count: usize,
    list: RowList<String>,
    revision: u64,
    actions: StopRequests,
    open: bool,
    anchor: AnchorSlot,
    focus: ButtonFocus,
    _feed: Task<()>,
}

fn jobs_for_session(state: &JobsActiveState, session_id: &str) -> Vec<Job> {
    let matches_session = |job: &&Job| job.session_id.as_deref() == Some(session_id);
    state
        .running
        .iter()
        .chain(&state.queued)
        .filter(matches_session)
        .chain(state.recent.iter().filter(matches_session).filter(|job| {
            let state = classify_job(job, false);
            state.is_finished() && state.tone() == minicode_ui::badge::BadgeTone::Bad
        }))
        .cloned()
        .collect()
}

impl SessionJobs {
    fn sync_rows(&mut self) {
        self.active_count = self
            .jobs
            .iter()
            .filter(|job| self.actions.job(job).status != JobStatus::Ended)
            .count();
        self.open &= self.active_count > 0;
        self.revision += 1;
        self.list.sync(
            self.jobs
                .iter()
                .map(|job| Row {
                    key: job.id.clone(),
                    signature: self.revision,
                })
                .collect(),
        );
    }
}

impl Composer {
    pub(crate) fn follow_session_jobs(
        &mut self,
        machine: &Machine,
        session_id: &str,
        cx: &mut Context<Self>,
    ) {
        let subscribed = machine.subscribe::<JobsActiveTopic>(JobsActiveParams { app: None }, cx);
        let session_id = session_id.to_owned();
        let feed = cx.spawn(async move |composer, cx| {
            let Ok(mut stream) = subscribed else {
                return;
            };
            while let Some(step) = stream.next().await {
                let Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) = step else {
                    continue;
                };
                if composer
                    .update(cx, |composer, cx| {
                        composer.apply_session_jobs(data, &session_id, cx);
                    })
                    .is_err()
                {
                    return;
                }
            }
        });
        self.session_jobs = Some(SessionJobs {
            jobs: Vec::new(),
            remote_machines: Vec::new(),
            active_count: 0,
            list: RowList::with_uniform_item_height(px(ROW_HEIGHT), px(ROW_HEIGHT)),
            revision: 0,
            actions: StopRequests::default(),
            open: false,
            anchor: AnchorSlot::default(),
            focus: ButtonFocus::new(cx),
            _feed: feed,
        });
    }

    pub(super) fn apply_session_jobs(
        &mut self,
        data: JobsActiveState,
        session_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(jobs) = &mut self.session_jobs else {
            return;
        };
        let matching = jobs_for_session(&data, session_id);
        if jobs.jobs != matching || jobs.remote_machines != data.remote_machines {
            jobs.actions.reconcile(&matching);
            jobs.jobs = matching;
            jobs.remote_machines = data.remote_machines;
            jobs.sync_rows();
            cx.notify();
        }
    }

    pub(crate) fn render_jobs_entry(
        &self,
        compact: bool,
        look: &Theme,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let jobs = self
            .session_jobs
            .as_ref()
            .filter(|jobs| jobs.active_count > 0)?;
        let count = jobs.active_count.to_string();
        let ring = jobs
            .focus
            .is_focus_visible(window)
            .then(|| minicode_ui::focus::ring(RADIUS_DESKTOP.sm, px(0.), look.accent));
        let label = format!("Session jobs, {count} active");
        let button = plain_button("footer-jobs", jobs.open, look)
            .named(Role::Button, label.clone())
            .aria_expanded(jobs.open)
            .children(locator(
                cx,
                Target::Press,
                Some("footer-jobs".into()),
                label.into(),
            ))
            .tooltip(tooltip("Session jobs"))
            .track_button(&jobs.focus)
            .on_click(cx.listener(|composer, _, _, cx| {
                if let Some(jobs) = &mut composer.session_jobs {
                    jobs.open = !jobs.open;
                    cx.notify();
                }
            }))
            .children(ring)
            .child(Icon::new(
                HugeIcon::Briefcase,
                px(13.),
                if jobs.open {
                    look.text
                } else {
                    super::plain_ink(look)
                },
            ))
            .child(if compact {
                count
            } else {
                format!("Jobs {count}")
            });
        Some(
            div()
                .relative()
                .flex_none()
                .child(jobs.anchor.probe())
                .child(button)
                .children(jobs.open.then(|| {
                    let entity = cx.entity();
                    let weak = entity.downgrade();
                    picker_popover("composer-jobs-menu", Anchor::Slot(jobs.anchor.clone()))
                        .options(PopoverOptions {
                            side: Side::Top,
                            align: Align::Center,
                            width: Some(px(340.)),
                            max_height: Some(px(MAX_POPOVER_HEIGHT)),
                            ..PopoverOptions::default()
                        })
                        .autofocus()
                        .on_dismiss(move |reason, window, cx| {
                            let _ = weak.update(cx, |composer, cx| {
                                if let Some(jobs) = &mut composer.session_jobs {
                                    jobs.open = false;
                                    if reason == Dismiss::Escape {
                                        jobs.focus.focus(window, cx);
                                    }
                                    cx.notify();
                                }
                            });
                        })
                        .child(
                            picker_panel()
                                .debug_selector(|| "composer-jobs-menu".into())
                                .child(
                                    div()
                                        .relative()
                                        .h(px(ROW_HEIGHT * jobs.jobs.len().min(5) as f32))
                                        .child(
                                            list(
                                                jobs.list.state().clone(),
                                                move |index, window, cx| {
                                                    entity.update(cx, |composer, cx| {
                                                        composer
                                                            .render_session_job(index, window, cx)
                                                    })
                                                },
                                            )
                                            .size_full(),
                                        )
                                        .child(jobs.list.scrollbar()),
                                ),
                        )
                }))
                .into_any_element(),
        )
    }

    fn render_session_job(
        &self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(jobs) = &self.session_jobs else {
            return div().into_any_element();
        };
        let Some(job) = jobs.jobs.get(index) else {
            return div().into_any_element();
        };
        let offline = is_job_machine_offline(job, &jobs.remote_machines, &[]);
        let job_id = job.id.clone();
        let stop_id = job.id.clone();
        let focus = window.use_keyed_state(
            gpui::SharedString::from(format!("session-job-focus-{}", job.id)),
            cx,
            |_, cx| cx.focus_handle(),
        );
        let focus = focus.read(cx).clone();
        jobs.list.reveal_when_focused(
            index,
            focus.contains_focused(window, cx),
            cx.entity_id(),
            cx,
        );
        div()
            .track_focus(&focus)
            .w_full()
            .h(px(ROW_HEIGHT))
            .flex()
            .items_center()
            .child(
                JobRow {
                    job,
                    actions: &jobs.actions,
                    machine_name: job.machine_name.as_deref(),
                    offline,
                    selected: false,
                    footer: true,
                }
                .render(
                    cx,
                    cx.listener(move |composer, _, _, cx| {
                        if let Some(jobs) = &mut composer.session_jobs {
                            jobs.open = false;
                        }
                        cx.emit(ComposerEvent::SelectJob(job_id.clone()));
                        cx.notify();
                    }),
                    cx.listener(move |composer, _, _, cx| {
                        composer.stop_session_job(&stop_id, cx);
                    }),
                ),
            )
            .into_any_element()
    }

    fn stop_session_job(&mut self, job_id: &str, cx: &mut Context<Self>) {
        let Some(jobs) = &mut self.session_jobs else {
            return;
        };
        let Some(job) = jobs.jobs.iter().find(|job| job.id == job_id) else {
            return;
        };
        if !jobs.actions.start(job) {
            return;
        }
        let label = crate::jobs::state::stop_label(job);
        let id = job_id.to_owned();
        let request = self.machine.request::<JobsStop>(
            JobStopParams {
                app: None,
                job_id: id.clone(),
                by: None,
            },
            cx,
        );
        cx.spawn(async move |composer, cx| {
            let result = request.await;
            let _ = composer.update(cx, |composer, cx| {
                if let Some(jobs) = &mut composer.session_jobs {
                    jobs.actions.finish(id, label, result);
                    jobs.sync_rows();
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }
}
