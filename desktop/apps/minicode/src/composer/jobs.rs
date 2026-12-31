use std::collections::HashMap;
use std::time::Duration;

use gpui::{
    AnyElement, Context, Entity, IntoElement, Role, Subscription, Task, Window, div, list,
    prelude::*, px,
};
use minicode_connection::leases::{Lease, Leases};
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::jobs::{
    Job, JobOutcome, JobRole, JobStatus, JobStopParams, JobsActiveParams, JobsActiveState,
    JobsActiveTopic, JobsStop,
};
use minicode_theme::Theme;
use minicode_ui::a11y::Named;
use minicode_ui::clock::ExecutorClock;
use minicode_ui::focus::{ButtonFocus, TracksButton};
use minicode_ui::icon::Icon;
use minicode_ui::list::{Row, RowList};
use minicode_ui::locator::{Target, locator};
use minicode_ui::menu::picker::{picker_panel, picker_popover};
use minicode_ui::popover::{Align, Dismiss, Side};
use minicode_ui::tooltip::tooltip;
use minicode_ui::{Anchor, AnchorSlot, PopoverOptions};

use super::workspace::{BUBBLE_HEIGHT, BUBBLE_PAD, bubble_glass};
use super::{Composer, ComposerEvent};
use crate::jobs::JOBS_ICON;
use crate::jobs::row::{JobRow, SESSION_JOB_ROW_HEIGHT as ROW_HEIGHT};
use crate::jobs::state::{StopRequests, is_job_machine_offline};
use crate::machine::Machine;
use crate::project_picker::{SEGMENT_MARK, segment_style};
use crate::scope::Scope;

const JOBS_PILL: &str = "composer-jobs";
const MAX_POPOVER_HEIGHT: f32 = ROW_HEIGHT * 5. + 8.;
const RECENT_JOB_MS: i64 = 60_000;

pub(super) struct SessionJobs {
    owner: Machine,
    parent: String,
    agents: HashMap<MachineId, HashMap<String, String>>,
    jobs: Vec<SessionJob>,
    active_count: usize,
    list: RowList<String>,
    revision: u64,
    actions: HashMap<MachineId, StopRequests>,
    open: bool,
    anchor: AnchorSlot,
    focus: ButtonFocus,
    feed: Entity<Leases<JobsActiveTopic>>,
    leases: HashMap<MachineId, Lease>,
    clock: ExecutorClock,
    expiry: Option<(i64, Task<()>)>,
    _observers: [Subscription; 2],
    #[cfg(test)]
    snapshots: HashMap<MachineId, JobsActiveState>,
}

#[derive(PartialEq)]
struct SessionJob {
    machine: MachineId,
    job: Job,
    key: String,
    source: String,
    agent: Option<String>,
    offline: bool,
}

fn machine_scope(machine: &MachineId) -> Scope {
    Scope {
        env: (machine != &MachineId::local()).then(|| machine.0.clone()),
    }
}

fn recent_until(job: &Job) -> Option<i64> {
    if job.status != JobStatus::Ended || matches!(job.outcome, Some(JobOutcome::Stopped { .. })) {
        return None;
    }
    job.ended_at
        .map(|ended| ended.saturating_add(RECENT_JOB_MS))
}

fn jobs_changed(cx: &mut Context<Composer>) {
    cx.emit(ComposerEvent::SessionJobsChanged);
    cx.notify();
}

impl SessionJobs {
    fn acquire(
        feed: &Entity<Leases<JobsActiveTopic>>,
        owner: &Machine,
        id: &MachineId,
        cx: &mut Context<Composer>,
    ) -> Lease {
        feed.update(cx, |feed, cx| {
            feed.acquire(
                &owner.machines,
                id,
                String::new(),
                JobsActiveParams { app: None },
                cx,
            )
        })
    }

    fn rows_for(&self, machine: &MachineId, state: &JobsActiveState) -> Vec<SessionJob> {
        let agents = self.agents.get(machine);
        let scope = machine_scope(machine);
        state
            .running
            .iter()
            .chain(&state.queued)
            .chain(&state.recent)
            .filter_map(|job| {
                let session = job.session_id.as_deref()?;
                if job.role == JobRole::Runner {
                    return None;
                }
                let agent = if machine == &self.owner.id && session == self.parent {
                    None
                } else {
                    Some(agents?.get(session)?.clone())
                };
                Some(SessionJob {
                    machine: machine.clone(),
                    key: scope.id(&job.id),
                    source: scope.id(session),
                    job: job.clone(),
                    agent,
                    offline: is_job_machine_offline(job, &state.remote_machines, &[]),
                })
            })
            .collect()
    }

    fn sync_leases(&mut self, cx: &mut Context<Composer>) -> bool {
        let wanted = std::iter::once(self.owner.id.clone())
            .chain(
                self.agents
                    .keys()
                    .filter(|id| **id != self.owner.id && self.owner.machines.read(cx).knows(id))
                    .cloned(),
            )
            .collect::<Vec<_>>();
        if self.leases.len() == wanted.len() && wanted.iter().all(|id| self.leases.contains_key(id))
        {
            return false;
        }
        self.leases.retain(|id, _| wanted.contains(id));
        self.actions.retain(|id, _| wanted.contains(id));
        for id in wanted {
            self.actions.entry(id.clone()).or_default();
            self.leases
                .entry(id.clone())
                .or_insert_with(|| Self::acquire(&self.feed, &self.owner, &id, cx));
        }
        true
    }

    fn refresh(&mut self, cx: &mut Context<Composer>) -> bool {
        let mut machines = self.leases.keys().collect::<Vec<_>>();
        machines.sort_by(|a, b| {
            (*a != &self.owner.id)
                .cmp(&(*b != &self.owner.id))
                .then_with(|| a.0.cmp(&b.0))
        });
        let mut rows = Vec::new();
        for machine in machines {
            #[cfg(test)]
            if let Some(snapshot) = self.snapshots.get(machine) {
                rows.extend(self.rows_for(machine, snapshot));
                continue;
            }
            if let Some(state) = self.feed.read(cx).state(machine, "").value() {
                rows.extend(self.rows_for(machine, state));
            }
        }
        for (machine, actions) in &mut self.actions {
            actions.reconcile(
                rows.iter()
                    .filter(|row| &row.machine == machine)
                    .map(|row| &row.job),
            );
        }
        let now = self.clock.now_ms(cx);
        let mut expiry: Option<i64> = None;
        rows.retain(|row| {
            let job = self.actions[&row.machine].job(&row.job);
            if job.status.is_active() {
                return true;
            }
            let Some(until) = recent_until(job).filter(|until| *until > now) else {
                return false;
            };
            expiry = Some(expiry.map_or(until, |next| next.min(until)));
            true
        });
        rows.sort_by_key(|row| self.actions[&row.machine].job(&row.job).status == JobStatus::Ended);
        self.schedule_expiry(expiry, now, cx);
        if self.jobs == rows {
            return false;
        }
        self.jobs = rows;
        self.sync_rows();
        jobs_changed(cx);
        true
    }

    fn schedule_expiry(&mut self, expiry: Option<i64>, now: i64, cx: &mut Context<Composer>) {
        if expiry == self.expiry.as_ref().map(|(until, _)| *until) {
            return;
        }
        self.expiry = expiry.map(|until| {
            let wait = cx
                .background_executor()
                .timer(Duration::from_millis(until.saturating_sub(now) as u64));
            let task = cx.spawn(async move |composer, cx| {
                wait.await;
                let _ = composer.update(cx, |composer, cx| {
                    if let Some(jobs) = &mut composer.session_jobs {
                        jobs.refresh(cx);
                    }
                });
            });
            (until, task)
        });
    }

    fn sync_rows(&mut self) {
        self.active_count = self
            .jobs
            .iter()
            .filter(|row| {
                self.actions
                    .get(&row.machine)
                    .map_or(&row.job, |actions| actions.job(&row.job))
                    .status
                    .is_active()
            })
            .count();
        self.open &= self.active_count > 0;
        self.revision += 1;
        self.list.sync(
            self.jobs
                .iter()
                .map(|row| Row {
                    key: row.key.clone(),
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
        let feed = Leases::<JobsActiveTopic>::shared(cx);
        let updates = cx.observe(&feed, |composer, _, cx| {
            if let Some(jobs) = &mut composer.session_jobs {
                jobs.refresh(cx);
            }
        });
        let connections = cx.observe(&machine.machines, |composer, _, cx| {
            if let Some(jobs) = &mut composer.session_jobs
                && jobs.sync_leases(cx)
            {
                jobs.refresh(cx);
            }
        });
        let mut jobs = SessionJobs {
            owner: machine.clone(),
            parent: session_id.to_owned(),
            agents: HashMap::new(),
            jobs: Vec::new(),
            active_count: 0,
            list: RowList::with_uniform_item_height(px(ROW_HEIGHT), px(ROW_HEIGHT)),
            revision: 0,
            actions: HashMap::new(),
            open: false,
            anchor: AnchorSlot::default(),
            focus: ButtonFocus::new(cx),
            feed,
            leases: HashMap::new(),
            clock: ExecutorClock::start(cx),
            expiry: None,
            _observers: [updates, connections],
            #[cfg(test)]
            snapshots: HashMap::new(),
        };
        jobs.sync_leases(cx);
        jobs.refresh(cx);
        self.session_jobs = Some(jobs);
    }

    pub(crate) fn follow_session_jobs_again(&mut self, cx: &mut Context<Self>) {
        if let Some(jobs) = &mut self.session_jobs {
            let id = jobs.owner.id.clone();
            let lease = SessionJobs::acquire(&jobs.feed, &jobs.owner, &id, cx);
            jobs.leases.insert(id, lease);
            jobs.refresh(cx);
        }
    }

    pub(crate) fn set_session_job_agents(
        &mut self,
        agents: HashMap<MachineId, HashMap<String, String>>,
        cx: &mut Context<Self>,
    ) {
        if let Some(jobs) = &mut self.session_jobs
            && jobs.agents != agents
        {
            jobs.agents = agents;
            jobs.sync_leases(cx);
            jobs.refresh(cx);
        }
    }

    #[cfg(test)]
    pub(crate) fn apply_session_jobs(
        &mut self,
        data: JobsActiveState,
        machine: MachineId,
        cx: &mut Context<Self>,
    ) {
        if let Some(jobs) = &mut self.session_jobs {
            jobs.snapshots.insert(machine, data);
            jobs.refresh(cx);
        }
    }

    #[cfg(test)]
    pub(crate) fn session_jobs_now(&self, cx: &gpui::App) -> i64 {
        self.session_jobs
            .as_ref()
            .expect("session jobs")
            .clock
            .now_ms(cx)
    }

    pub(crate) fn render_jobs_entry(&self, look: &Theme, cx: &Context<Self>) -> Option<AnyElement> {
        let jobs = self
            .session_jobs
            .as_ref()
            .filter(|jobs| jobs.active_count > 0)?;
        let count = jobs.active_count;
        let label = format!("Session jobs, {count} active");
        let accent = look.accent;
        let button = div()
            .id(JOBS_PILL)
            .debug_selector(|| JOBS_PILL.to_owned())
            .named(Role::Button, label.clone())
            .aria_expanded(jobs.open)
            .whitespace_nowrap()
            .map(|button| segment_style(button, jobs.open, look))
            .children(locator(
                cx,
                Target::Press,
                Some(JOBS_PILL.into()),
                label.into(),
            ))
            .tooltip(tooltip("Session jobs"))
            .track_button(&jobs.focus)
            .focus_visible(move |style| style.outline(px(2.), px(0.), accent))
            .on_click(cx.listener(|composer, _, _, cx| {
                if let Some(jobs) = &mut composer.session_jobs {
                    jobs.open = !jobs.open;
                    jobs_changed(cx);
                }
            }))
            .child(Icon::new(
                JOBS_ICON,
                px(SEGMENT_MARK),
                if jobs.open {
                    look.text
                } else {
                    look.text_tertiary
                },
            ))
            .child(format!("Jobs {count}"));
        Some(
            div()
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .h(px(BUBBLE_HEIGHT))
                .px(px(BUBBLE_PAD))
                .map(|bubble| bubble_glass(bubble, look, cx))
                .child(jobs.anchor.probe())
                .child(button)
                .children(jobs.open.then(|| {
                    let entity = cx.entity();
                    let weak = entity.downgrade();
                    picker_popover("composer-jobs-menu", Anchor::Slot(jobs.anchor.clone()))
                        .options(PopoverOptions {
                            side: Side::Top,
                            align: Align::Start,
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
                                    jobs_changed(cx);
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
        let Some(row) = jobs.jobs.get(index) else {
            return div().into_any_element();
        };
        let job = &row.job;
        let machine = row.machine.clone();
        let job_id = job.id.clone();
        let stop_id = job.id.clone();
        let session = row.source.clone();
        let focus = window.use_keyed_state(
            gpui::SharedString::from(format!("session-job-focus-{}", row.key)),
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
                    actions: &jobs.actions[&machine],
                    machine_name: job.machine_name.as_deref(),
                    offline: row.offline,
                    selected: false,
                    footer: true,
                }
                .render_in_composer(
                    cx,
                    &row.key,
                    row.agent.as_deref(),
                    cx.listener(move |composer, _, _, cx| {
                        if let Some(jobs) = &mut composer.session_jobs {
                            jobs.open = false;
                        }
                        cx.emit(ComposerEvent::SelectJob(session.clone(), job_id.clone()));
                        jobs_changed(cx);
                    }),
                    cx.listener(move |composer, _, _, cx| {
                        composer.stop_session_job(&machine, &stop_id, cx);
                    }),
                ),
            )
            .into_any_element()
    }

    fn stop_session_job(&mut self, machine: &MachineId, job_id: &str, cx: &mut Context<Self>) {
        let Some(jobs) = &mut self.session_jobs else {
            return;
        };
        let Some(row) = jobs
            .jobs
            .iter()
            .find(|row| &row.machine == machine && row.job.id == job_id)
        else {
            return;
        };
        if !jobs
            .actions
            .get_mut(machine)
            .is_some_and(|actions| actions.start(&row.job))
        {
            return;
        }
        let label = crate::jobs::state::stop_label(&row.job);
        let id = job_id.to_owned();
        let machine = machine.clone();
        let request = Machine {
            machines: jobs.owner.machines.clone(),
            id: machine.clone(),
        }
        .request::<JobsStop>(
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
                if let Some(jobs) = &mut composer.session_jobs
                    && let Some(actions) = jobs.actions.get_mut(&machine)
                {
                    actions.finish(id, label, result);
                    if !jobs.refresh(cx) {
                        jobs.sync_rows();
                        jobs_changed(cx);
                    }
                }
            });
        })
        .detach();
        jobs_changed(cx);
    }
}
