use std::collections::HashSet;
use std::time::Duration;

use gpui::{
    AnyElement, Context, FocusHandle, Focusable, FontWeight, IntoElement, Render, ScrollHandle,
    SharedString, Subscription, Task, WeakEntity, Window, div, prelude::*, px, relative,
};
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::backend::NoParams;
use minicode_connection::minicode_protocol::jobs::{
    Job, JobFileEntry, JobFilesListParams, JobGetParams, JobStatus, JobStopParams,
    JobsActiveParams, JobsActiveState, JobsActiveTopic, JobsFilesList, JobsGet, JobsList,
    JobsListParams, JobsStop,
};
use minicode_connection::minicode_protocol::remote::{Machine as RemoteMachine, MachinesTopic};
use minicode_connection::minicode_protocol::remote_agents::{
    RemoteAgentActiveParams, RemoteAgentDiscardCheckoutParams, RemoteAgentLink,
    RemoteAgentListParams, RemoteAgentsActiveTopic, RemoteAgentsDiscardCheckout, RemoteAgentsList,
};
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::a11y::Named;
use minicode_ui::badge::{Badge, BadgeTone};
use minicode_ui::controls::section_label;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::list::Feed;
use minicode_ui::type_scale::{PX_12, PX_13, PX_15, TypeScaled};
use minicode_ui::{AnchorSlot, Button, Field, FieldEvent, FieldKind, Note, NoteTone, theme};

use super::row::JobRow;
use super::state::{
    LogBuffer, StopRequests, can_discard_checkout, is_discarding_checkout, is_job_machine_offline,
    job_machine, remote_child_state_label, stop_label,
};
use super::{HISTORY_LIMIT, device::DevicePreview};
use crate::machine::Machine;
use crate::scope::MachineScope;
use crate::window::TitlebarDrag;
use crate::workspace::Workspace;

const LOG_OVERDRAW: gpui::Pixels = px(160.);

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum JobGroup {
    Working,
    Waiting,
    Finished,
}

impl JobGroup {
    fn of(job: &Job) -> Self {
        match job.status {
            JobStatus::Queued => Self::Waiting,
            JobStatus::Ended => Self::Finished,
            _ => Self::Working,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Working => "Working",
            Self::Waiting => "Waiting",
            Self::Finished => "Finished",
        }
    }
}

pub struct JobsView {
    pub(super) machine: Machine,
    pub(crate) workspace: Option<WeakEntity<Workspace>>,
    focus: FocusHandle,
    pub title_inset: f32,
    pub(super) active: Option<JobsActiveState>,
    history_jobs: Vec<Job>,
    pub(super) machines: Vec<RemoteMachine>,
    remote_agents: Vec<RemoteAgentLink>,
    pub(super) selected_id: Option<String>,
    pub(super) selected_detail: Option<Job>,
    selected_was_ended: bool,
    pub(super) selected_error: Option<String>,
    selected_outside_list: bool,
    reveal_selected: bool,
    job_scroll: ScrollHandle,
    pub(super) selected_files_dir: Option<String>,
    pub(super) selected_files: Vec<JobFileEntry>,
    pub(super) selected_warnings: Vec<String>,
    pub(super) log_buffer: LogBuffer,
    pub(super) log_feed: Feed<u64>,
    pub(super) log_search: gpui::Entity<Field>,
    pub(super) log_matches: Vec<(usize, u64)>,
    pub(super) log_match: usize,
    pub(super) log_status: super::output::LogStatus,
    pub(super) device_preview: DevicePreview,
    pub(super) scope: MachineScope,
    pub(super) scope_menu: bool,
    pub(super) scope_anchor: AnchorSlot,
    pub(super) scope_focus: minicode_ui::focus::ButtonFocus,
    collapsed: HashSet<JobGroup>,
    confirm_discard_id: Option<String>,
    pub(super) error: Option<String>,
    feeds: Vec<Task<()>>,
    detail_task: Option<Task<()>>,
    output_task: Option<Task<()>>,
    history_task: Option<Task<()>>,
    clock_task: Option<Task<()>>,
    action_task: Option<Task<()>>,
    pub(super) stop_requests: StopRequests,
    _log_events: Subscription,
    _release: Option<gpui::Subscription>,
    #[cfg(test)]
    remote_agents_snapshot_seen: bool,
}

impl Focusable for JobsView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl JobsView {
    pub fn new(machine: Machine, cx: &mut Context<Self>) -> Self {
        let log_feed = Feed::new(LOG_OVERDRAW);
        let weak = cx.weak_entity();
        log_feed.after_scroll(move |cx| {
            let _ = weak.update(cx, |view, _| {
                if view.log_matches.is_empty() {
                    view.log_feed.resume_at_end();
                }
            });
        });
        let log_search = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_search();
            field.set_label("Find in output");
            field.set_placeholder("Find in output", cx);
            field.set_locator_id("jobs-output-search");
            field
        });
        let log_events = cx.subscribe(&log_search, |view: &mut Self, _, event, cx| match event {
            FieldEvent::Changed => view.search_output(cx),
            FieldEvent::Submit => view.step_log_match(false, cx),
            _ => {}
        });
        let mut view = Self {
            machine,
            workspace: None,
            focus: cx.focus_handle(),
            title_inset: 0.,
            active: None,
            history_jobs: Vec::new(),
            machines: Vec::new(),
            remote_agents: Vec::new(),
            selected_id: None,
            selected_detail: None,
            selected_was_ended: false,
            selected_error: None,
            selected_outside_list: false,
            reveal_selected: false,
            job_scroll: ScrollHandle::new(),
            selected_files_dir: None,
            selected_files: Vec::new(),
            selected_warnings: Vec::new(),
            log_buffer: LogBuffer::default(),
            log_feed,
            log_search,
            log_matches: Vec::new(),
            log_match: 0,
            log_status: super::output::LogStatus::Loading,
            device_preview: DevicePreview::default(),
            scope: MachineScope::All,
            scope_menu: false,
            scope_anchor: AnchorSlot::default(),
            scope_focus: minicode_ui::focus::ButtonFocus::new(cx),
            collapsed: HashSet::new(),
            confirm_discard_id: None,
            error: None,
            feeds: Vec::new(),
            detail_task: None,
            output_task: None,
            history_task: None,
            clock_task: None,
            action_task: None,
            stop_requests: StopRequests::default(),
            _log_events: log_events,
            _release: None,
            #[cfg(test)]
            remote_agents_snapshot_seen: false,
        };
        view._release = Some(cx.on_release(|view: &mut Self, cx| {
            view.device_preview.release_all_images(cx);
        }));
        view.start_feeds(cx);
        view.load_history(cx);
        let machine = view.machine.clone();
        view.device_preview.start(machine, cx);
        view
    }

    fn start_feeds(&mut self, cx: &mut Context<Self>) {
        self.feeds.clear();
        let active_sub = self
            .machine
            .subscribe::<JobsActiveTopic>(JobsActiveParams { app: None }, cx);
        self.feeds.push(cx.spawn(async move |view, cx| {
            let Ok(mut feed) = active_sub else {
                return;
            };
            while let Some(step) = feed.next().await {
                if view
                    .update(cx, |view, cx| {
                        match step {
                            Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                                view.apply_active_state(data, cx);
                            }
                            Err(error) => {
                                view.error = Some(error.to_string());
                            }
                            Ok(_) => {}
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        }));

        let machines_sub = self.machine.subscribe::<MachinesTopic>(NoParams {}, cx);
        self.feeds.push(cx.spawn(async move |view, cx| {
            let Ok(mut feed) = machines_sub else {
                return;
            };
            while let Some(step) = feed.next().await {
                if view
                    .update(cx, |view, cx| {
                        if let Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) = step {
                            view.machines = data;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
        }));

        let agents_sub = self
            .machine
            .subscribe::<RemoteAgentsActiveTopic>(RemoteAgentActiveParams { app: None }, cx);
        self.feeds.push(cx.spawn(async move |view, cx| {
            let Ok(mut feed) = agents_sub else {
                return;
            };
            while let Some(step) = feed.next().await {
                if view
                    .update(cx, |view, cx| {
                        if let Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) = step {
                            view.remote_agents = data.children;
                            #[cfg(test)]
                            {
                                view.remote_agents_snapshot_seen = true;
                            }
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
        }));
    }

    pub(crate) fn apply_active_state(&mut self, data: JobsActiveState, cx: &mut Context<Self>) {
        let mut dropped_active = false;
        if let Some(prev) = &self.active {
            let new_ids: HashSet<&str> = data
                .running
                .iter()
                .chain(data.queued.iter())
                .chain(data.recent.iter())
                .map(|job| job.id.as_str())
                .collect();
            for old in prev.running.iter().chain(prev.queued.iter()) {
                if !new_ids.contains(old.id.as_str()) {
                    dropped_active = true;
                    break;
                }
            }
        }
        self.history_jobs
            .retain(|job| job.status == JobStatus::Ended);
        self.stop_requests
            .reconcile(data.running.iter().chain(&data.queued).chain(&data.recent));
        self.active = Some(data);
        self.error = None;
        if dropped_active {
            self.load_history(cx);
        }
        if let Some(selected_id) = self.selected_id.clone()
            && let Some(job) = self.find_job(&selected_id)
        {
            let ended = job.status == JobStatus::Ended;
            if self.selected_outside_list {
                let group = JobGroup::of(job);
                let env = job_machine(job).map(str::to_owned);
                self.selected_outside_list = false;
                self.ensure_job_visible(group, env);
            }
            if ended && !self.selected_was_ended {
                self.selected_was_ended = true;
                self.load_detail_metadata(selected_id, cx);
            }
        } else if dropped_active && let Some(id) = self.selected_id.clone() {
            self.selected_detail = None;
            self.load_detail_metadata(id, cx);
        } else if self.selected_id.is_none() {
            self.select_first_in_scope(cx);
        }
    }

    pub(crate) fn machine_id(&self) -> &MachineId {
        &self.machine.id
    }

    pub fn set_device_preview_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        let machine = self.machine.clone();
        self.device_preview.set_visible(visible, machine, cx);
        if visible {
            self.start_detail_clock(cx);
        } else {
            self.clock_task = None;
        }
    }

    pub fn device_preview_visible(&self) -> bool {
        self.device_preview.is_visible()
    }

    #[cfg(test)]
    pub(crate) fn set_test_remote_agents(&mut self, children: Vec<RemoteAgentLink>) {
        self.remote_agents = children;
    }

    #[cfg(test)]
    pub(crate) fn remote_agents_snapshot_seen(&self) -> bool {
        self.remote_agents_snapshot_seen
    }

    fn load_history(&mut self, cx: &mut Context<Self>) {
        let jobs_req = self.machine.request::<JobsList>(
            JobsListParams {
                app: None,
                session_id: None,
                include_ended: Some(true),
                limit: Some(HISTORY_LIMIT),
            },
            cx,
        );
        let agents_req = self.machine.request::<RemoteAgentsList>(
            RemoteAgentListParams {
                app: None,
                parent_session_id: None,
                include_archived: false,
            },
            cx,
        );
        self.history_task = Some(cx.spawn(async move |view, cx| {
            let (jobs_res, agents_res) = futures::future::join(jobs_req, agents_req).await;
            let _ = view.update(cx, |view, cx| {
                if let Ok(res) = jobs_res {
                    view.history_jobs = res
                        .jobs
                        .into_iter()
                        .filter(|job| job.status == JobStatus::Ended)
                        .collect();
                    if view.selected_id.is_none() {
                        view.select_first_in_scope(cx);
                    }
                }
                if let Ok(res) = agents_res
                    && view.remote_agents.is_empty()
                {
                    view.remote_agents = res.children;
                }
                cx.notify();
            });
        }));
    }

    fn load_detail_metadata(&mut self, job_id: String, cx: &mut Context<Self>) {
        let id_get = job_id.clone();
        let get_req = self.machine.request::<JobsGet>(
            JobGetParams {
                app: None,
                job_id: job_id.clone(),
            },
            cx,
        );
        let files_req = self
            .machine
            .request::<JobsFilesList>(JobFilesListParams { app: None, job_id }, cx);
        self.detail_task = Some(cx.spawn(async move |view, cx| {
            let (got, files) = futures::future::join(get_req, files_req).await;
            let _ = view.update(cx, |view, cx| {
                if view.selected_id.as_deref() != Some(id_get.as_str()) {
                    return;
                }
                match got {
                    Ok(detail) => {
                        let ended = detail.job.status == JobStatus::Ended;
                        if view.selected_outside_list {
                            view.ensure_job_visible(
                                JobGroup::of(&detail.job),
                                job_machine(&detail.job).map(str::to_owned),
                            );
                        }
                        if !view.selected_was_ended || ended {
                            view.selected_detail = Some(detail.job);
                        }
                        view.selected_was_ended |= ended;
                        view.selected_files_dir = detail.files_dir;
                        view.selected_warnings = detail.file_warnings;
                    }
                    Err(error) if view.selected_job().is_none() => {
                        view.selected_error = Some(error.to_string());
                    }
                    Err(_) => {}
                }
                if let Ok(listed) = files {
                    view.selected_files = listed.files;
                    if listed.files_dir.is_some() {
                        view.selected_files_dir = listed.files_dir;
                    }
                }
                view.start_detail_clock(cx);
                cx.notify();
            });
        }));
    }

    pub fn select_job(&mut self, job_id: String, cx: &mut Context<Self>) {
        if let Some(job) = self
            .find_job(&job_id)
            .or_else(|| self.selected_job().filter(|job| job.id == job_id))
        {
            let group = JobGroup::of(job);
            let env = job_machine(job).map(str::to_owned);
            self.ensure_job_visible(group, env);
        }
        if self.selected_id.as_ref() == Some(&job_id) {
            self.reveal_selected = true;
            cx.notify();
            return;
        }
        self.clear_selection(cx);
        self.selected_id = Some(job_id.clone());
        self.selected_detail = self.find_job(&job_id).cloned();
        self.selected_outside_list = self.selected_detail.is_none();
        self.reveal_selected = true;
        self.selected_was_ended = self
            .selected_detail
            .as_ref()
            .is_some_and(|job| job.status == JobStatus::Ended);
        self.load_detail_metadata(job_id.clone(), cx);
        self.output_task = Some(self.follow_job_output(job_id, cx));
        self.start_detail_clock(cx);
        cx.notify();
    }

    fn clear_selection(&mut self, cx: &mut Context<Self>) {
        self.selected_id = None;
        self.selected_detail = None;
        self.selected_was_ended = false;
        self.selected_error = None;
        self.selected_outside_list = false;
        self.reveal_selected = false;
        self.selected_files.clear();
        self.selected_files_dir = None;
        self.selected_warnings.clear();
        self.log_buffer.clear();
        self.log_feed.sync(Vec::new());
        self.log_feed.jump_to_end();
        self.log_search
            .update(cx, |field, cx| field.set_text("", cx));
        self.log_matches.clear();
        self.log_match = 0;
        self.log_status = super::output::LogStatus::Loading;
        self.detail_task = None;
        self.output_task = None;
        self.clock_task = None;
    }

    pub fn stop_job(&mut self, job_id: String, cx: &mut Context<Self>) {
        let Some(job) = self
            .find_job(&job_id)
            .or_else(|| self.selected_detail.as_ref().filter(|job| job.id == job_id))
            .cloned()
        else {
            return;
        };
        if !self.stop_requests.start(&job) {
            return;
        }
        let label = stop_label(&job);
        let req = self.machine.request::<JobsStop>(
            JobStopParams {
                app: None,
                job_id: job_id.clone(),
                by: None,
            },
            cx,
        );
        cx.spawn(async move |view, cx| {
            let result = req.await;
            let _ = view.update(cx, |view, cx| {
                view.stop_requests.finish(job_id, label, result);
                view.start_detail_clock(cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn discard_remote_checkout(&mut self, child_id: String, cx: &mut Context<Self>) {
        self.confirm_discard_id = None;
        let req = self.machine.request::<RemoteAgentsDiscardCheckout>(
            RemoteAgentDiscardCheckoutParams {
                app: None,
                child_id,
            },
            cx,
        );
        self.action_task = Some(cx.spawn(async move |view, cx| {
            let result = req.await;
            let _ = view.update(cx, |view, cx| {
                if let Err(error) = result {
                    view.error = Some(error.to_string());
                } else {
                    view.error = None;
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn is_job_machine_offline(&self, job: &Job) -> bool {
        let remotes = self
            .active
            .as_ref()
            .map(|active| active.remote_machines.as_slice())
            .unwrap_or(&[]);
        is_job_machine_offline(job, remotes, &self.machines)
    }

    pub(super) fn all_jobs(&self) -> impl Iterator<Item = &Job> {
        let mut seen = HashSet::new();
        self.active
            .iter()
            .flat_map(|active| {
                active
                    .running
                    .iter()
                    .chain(&active.queued)
                    .chain(&active.recent)
            })
            .chain(&self.history_jobs)
            .chain(
                self.selected_detail
                    .iter()
                    .filter(|_| self.selected_outside_list),
            )
            .filter(move |job| seen.insert(job.id.as_str()))
            .map(|job| self.stop_requests.job(job))
    }

    pub(super) fn find_job(&self, id: &str) -> Option<&Job> {
        self.active
            .iter()
            .flat_map(|active| {
                active
                    .running
                    .iter()
                    .chain(&active.queued)
                    .chain(&active.recent)
            })
            .chain(&self.history_jobs)
            .find(|job| job.id == id)
    }

    pub(super) fn selected_job(&self) -> Option<&Job> {
        let id = self.selected_id.as_deref()?;
        let detail = self.selected_detail.as_ref();
        let observed = self.find_job(id);
        detail
            .filter(|job| job.status == JobStatus::Ended)
            .or(observed)
            .or(detail)
            .map(|job| self.stop_requests.job(job))
    }

    fn ensure_job_visible(&mut self, group: JobGroup, env: Option<String>) {
        if !self.scope.shows(env.as_deref()) {
            self.scope = MachineScope::One(env);
        }
        self.collapsed.remove(&group);
        self.reveal_selected = true;
    }

    pub(super) fn select_scope(&mut self, scope: MachineScope, cx: &mut Context<Self>) {
        self.scope_menu = false;
        self.scope = scope;
        if !self
            .selected_job()
            .is_some_and(|job| self.scope.shows(job_machine(job)))
        {
            self.clear_selection(cx);
            self.select_first_in_scope(cx);
        }
        cx.notify();
    }

    fn select_first_in_scope(&mut self, cx: &mut Context<Self>) {
        let first = self
            .all_jobs()
            .filter(|job| self.scope.shows(job_machine(job)))
            .min_by_key(|job| JobGroup::of(job))
            .map(|job| job.id.clone());
        if let Some(id) = first {
            self.select_job(id, cx);
        }
    }

    fn start_detail_clock(&mut self, cx: &mut Context<Self>) {
        if self.clock_task.is_some()
            || minicode_ui::screenshot::capturing(cx)
            || !self.device_preview.is_visible()
            || !self
                .selected_job()
                .is_some_and(|job| job.status != JobStatus::Ended)
        {
            return;
        }
        self.clock_task = Some(cx.spawn(async move |view, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let active = view
                    .update(cx, |view, cx| {
                        let active = view
                            .selected_job()
                            .is_some_and(|job| job.status != JobStatus::Ended);
                        if active {
                            cx.notify();
                        }
                        active
                    })
                    .unwrap_or(false);
                if !active {
                    return;
                }
            }
        }));
    }

    fn render_job_row(&self, job: &Job, cx: &Context<Self>) -> AnyElement {
        let select_id = job.id.clone();
        let stop_id = job.id.clone();
        JobRow {
            job,
            actions: &self.stop_requests,
            offline: self.is_job_machine_offline(job),
            selected: self.selected_id.as_deref() == Some(job.id.as_str()),
            machine_name: None,
            footer: false,
        }
        .render(
            cx,
            cx.listener(move |view, _, _, cx| view.select_job(select_id.clone(), cx)),
            cx.listener(move |view, _, _, cx| view.stop_job(stop_id.clone(), cx)),
        )
        .into_any_element()
    }

    fn render_group_header(&self, group: JobGroup, cx: &Context<Self>) -> AnyElement {
        let look = *theme(cx);
        let label = group.label();
        let open = !self.collapsed.contains(&group);
        let selector = SharedString::from(format!("jobs-group-{}", label.to_lowercase()));
        div()
            .id(selector.clone())
            .debug_selector(move || selector.to_string())
            .named(
                gpui::Role::Button,
                format!("{} {label}", if open { "Collapse" } else { "Expand" }),
            )
            .reachable(minicode_outline(&look))
            .flex()
            .w_full()
            .items_center()
            .gap(px(5.))
            .px(px(6.))
            .h(px(28.))
            .rounded(RADIUS_DESKTOP.sm)
            .text_step(PX_12)
            .font_weight(FontWeight::MEDIUM)
            .text_color(look.text_secondary)
            .hover(move |style| style.bg(look.fill_subtle))
            .child(Icon::new(
                if open {
                    HugeIcon::ChevronDown
                } else {
                    HugeIcon::ChevronRight
                },
                px(12.),
                look.text_tertiary,
            ))
            .child(label)
            .on_click(cx.listener(move |view, _, _, cx| {
                if !view.collapsed.remove(&group) {
                    view.collapsed.insert(group);
                }
                cx.notify();
            }))
            .into_any_element()
    }

    fn render_remote_agents(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let look = *theme(cx);
        let mut rows = Vec::new();
        for child in self
            .remote_agents
            .iter()
            .filter(|child| self.scope.shows(Some(&child.remote_env)))
        {
            if rows.is_empty() {
                rows.push(section_label("Remote subagents", cx).into_any_element());
            }
            let confirming = self.confirm_discard_id.as_deref() == Some(child.child_id.as_str());
            let child_id = child.child_id.clone();
            let discard_id = child.child_id.clone();
            let discarding = is_discarding_checkout(child);
            let status_text = if discarding {
                if child.offline {
                    format!("Discarding · waiting for {}", child.machine_name)
                } else {
                    "Discarding".to_owned()
                }
            } else if child.kept_on_remote {
                "Unreturned changes".to_owned()
            } else if child.offline {
                format!("{} (offline)", remote_child_state_label(child.state))
            } else {
                remote_child_state_label(child.state).to_owned()
            };
            rows.push(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .rounded(RADIUS_DESKTOP.sm)
                    .bg(look.fill_subtle)
                    .px_3()
                    .py_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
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
                                            .child(child.title.clone()),
                                    ),
                            )
                            .child(
                                Badge::new(
                                    SharedString::from(format!("ra-state-{}", child.child_id)),
                                    status_text,
                                )
                                .tone(
                                    if child.kept_on_remote || child.offline {
                                        BadgeTone::Warn
                                    } else {
                                        BadgeTone::Neutral
                                    },
                                ),
                            ),
                    )
                    .child(
                        div()
                            .text_step(PX_12)
                            .text_color(look.text_tertiary)
                            .child(child.machine_name.clone()),
                    )
                    .children(can_discard_checkout(child).then(|| {
                        if confirming {
                            let ok_sel = format!("ra-discard-ok-{}", child.child_id);
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div().debug_selector(move || ok_sel.clone()).child(
                                        Button::secondary(
                                            SharedString::from(format!(
                                                "ra-discard-ok-{}",
                                                child.child_id
                                            )),
                                            "Confirm discard",
                                        )
                                        .danger(true)
                                        .on_click(
                                            cx.listener(move |view, _, _, cx| {
                                                view.discard_remote_checkout(
                                                    discard_id.clone(),
                                                    cx,
                                                );
                                            }),
                                        ),
                                    ),
                                )
                                .child(
                                    Button::ghost(
                                        SharedString::from(format!(
                                            "ra-discard-cancel-{}",
                                            child.child_id
                                        )),
                                        "Cancel",
                                    )
                                    .on_click(cx.listener(
                                        |view, _, _, cx| {
                                            view.confirm_discard_id = None;
                                            cx.notify();
                                        },
                                    )),
                                )
                                .into_any_element()
                        } else {
                            let disc_sel = format!("ra-discard-{}", child.child_id);
                            div()
                                .self_start()
                                .debug_selector(move || disc_sel.clone())
                                .child(
                                    Button::ghost(
                                        SharedString::from(format!(
                                            "ra-discard-{}",
                                            child.child_id
                                        )),
                                        format!("Discard changes on {}", child.machine_name),
                                    )
                                    .danger(true)
                                    .on_click(cx.listener(
                                        move |view, _, _, cx| {
                                            view.confirm_discard_id = Some(child_id.clone());
                                            cx.notify();
                                        },
                                    )),
                                )
                                .into_any_element()
                        }
                    }))
                    .into_any_element(),
            );
        }
        rows
    }
}

impl Render for JobsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = *theme(cx);
        let mut working = Vec::new();
        let mut waiting = Vec::new();
        let mut finished = Vec::new();
        for job in self
            .all_jobs()
            .filter(|job| self.scope.shows(job_machine(job)))
        {
            match JobGroup::of(job) {
                JobGroup::Working => working.push(job),
                JobGroup::Waiting => waiting.push(job),
                JobGroup::Finished => finished.push(job),
            }
        }
        waiting.sort_by_key(|job| (job.queue_position.unwrap_or(u32::MAX), job.seq));
        finished.sort_by_key(|job| std::cmp::Reverse(job.ended_at.unwrap_or(job.updated_at)));
        let mut rows = Vec::new();
        let mut selected_index = None;
        for (group, jobs) in [
            (JobGroup::Working, working),
            (JobGroup::Waiting, waiting),
            (JobGroup::Finished, finished),
        ] {
            if jobs.is_empty() {
                continue;
            }
            rows.push(self.render_group_header(group, cx));
            if !self.collapsed.contains(&group) {
                for job in jobs {
                    if self.selected_id.as_deref() == Some(job.id.as_str()) {
                        selected_index = Some(rows.len());
                    }
                    rows.push(self.render_job_row(job, cx));
                }
            }
        }
        if self.reveal_selected
            && let Some(index) = selected_index
        {
            self.reveal_selected = false;
            self.job_scroll.scroll_to_item(index);
        }
        if rows.is_empty() {
            rows.push(
                div()
                    .px(px(6.))
                    .py(px(8.))
                    .text_step(PX_13)
                    .text_color(look.text_tertiary)
                    .child("No jobs")
                    .into_any_element(),
            );
        }
        rows.extend(self.render_remote_agents(cx));
        rows.extend(self.render_machine_devices(cx));

        div()
            .track_focus(&self.focus)
            .flex()
            .size_full()
            .bg(look.bg)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(px(340.))
                    .max_w(relative(0.44))
                    .min_h_0()
                    .border_r_1()
                    .border_color(look.stroke_separator)
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(6.))
                            .h(px(44.))
                            .pl(px(self.title_inset + 14.))
                            .pr(px(10.))
                            .titlebar_drag()
                            .text_step(PX_15)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(look.text)
                            .child("Jobs"),
                    )
                    .child(self.render_machine_filter(window, cx))
                    .children(
                        self.error
                            .as_ref()
                            .map(|error| Note::new("jobs-error", NoteTone::Bad, error.clone())),
                    )
                    .children(self.device_preview.error().map(|error| {
                        Note::new("jobs-device-global-error", NoteTone::Bad, error.to_owned())
                    }))
                    .child(
                        div().relative().flex_1().min_h_0().child(
                            div()
                                .id("jobs-list")
                                .debug_selector(|| "job-sidebar".into())
                                .absolute()
                                .inset_0()
                                .track_scroll(&self.job_scroll)
                                .overflow_y_scroll()
                                .p(px(8.))
                                .pb_4()
                                .children(rows),
                        ),
                    ),
            )
            .child(self.render_detail(cx))
    }
}
