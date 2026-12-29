use std::collections::{HashMap, HashSet};

use gpui::{
    AnyElement, Context, FocusHandle, Focusable, FontWeight, IntoElement, Render, SharedString,
    Task, Window, div, prelude::*, px,
};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::backend::NoParams;
use minicode_connection::minicode_protocol::jobs::{
    Job, JobFileEntry, JobFilesGetParams, JobFilesListParams, JobGetParams, JobLogParams,
    JobLogReadParams, JobRole, JobStopParams, JobsActiveParams, JobsActiveState, JobsActiveTopic,
    JobsFilesGet, JobsFilesList, JobsGet, JobsList, JobsListParams, JobsLogRead, JobsLogTopic,
    JobsStop,
};
use minicode_connection::minicode_protocol::remote::{
    Machine as RemoteMachine, MachineConnection, MachinesTopic,
};
use minicode_connection::minicode_protocol::remote_agents::{
    RemoteAgentActiveParams, RemoteAgentDiscardCheckoutParams, RemoteAgentLink,
    RemoteAgentListParams, RemoteAgentsActiveTopic, RemoteAgentsDiscardCheckout, RemoteAgentsList,
};
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::badge::{Badge, BadgeTone};
use minicode_ui::controls::section_label;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::type_scale::{PX_12, PX_13, PX_15, TypeScaled};
use minicode_ui::{Button, Note, NoteTone, theme};

use super::state::{LogBuffer, can_stop, classify_job, machine_slots_label};
use crate::machine::Machine;
use crate::window::TitlebarDrag;

pub struct JobsView {
    machine: Machine,
    focus: FocusHandle,
    pub title_inset: f32,
    active: Option<JobsActiveState>,
    history_jobs: Vec<Job>,
    machines: Vec<RemoteMachine>,
    remote_agents: Vec<RemoteAgentLink>,
    pub(super) selected_id: Option<String>,
    pub(super) selected_detail: Option<Job>,
    pub(super) selected_files_dir: Option<String>,
    pub(super) selected_files: Vec<JobFileEntry>,
    pub(super) selected_warnings: Vec<String>,
    pub(super) log_buffer: LogBuffer,
    confirm_discard_id: Option<String>,
    pub(super) downloaded_notice: Option<String>,
    error: Option<String>,
    feeds: Vec<Task<()>>,
    detail_tasks: Vec<Task<()>>,
    action_task: Option<Task<()>>,
}

impl Focusable for JobsView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus.clone()
    }
}

impl JobsView {
    pub fn new(machine: Machine, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            machine,
            focus: cx.focus_handle(),
            title_inset: 0.,
            active: None,
            history_jobs: Vec::new(),
            machines: Vec::new(),
            remote_agents: Vec::new(),
            selected_id: None,
            selected_detail: None,
            selected_files_dir: None,
            selected_files: Vec::new(),
            selected_warnings: Vec::new(),
            log_buffer: LogBuffer::default(),
            confirm_discard_id: None,
            downloaded_notice: None,
            error: None,
            feeds: Vec::new(),
            detail_tasks: Vec::new(),
            action_task: None,
        };
        view.start_feeds(cx);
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
                                view.active = Some(data);
                                view.error = None;
                                if view.selected_id.is_none()
                                    && let Some(first) = view.all_jobs().into_iter().next()
                                {
                                    let id = first.id.clone();
                                    view.select_job(id, cx);
                                }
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

    pub fn refresh_lists(&mut self, cx: &mut Context<Self>) {
        let jobs_req = self.machine.request::<JobsList>(
            JobsListParams {
                app: None,
                session_id: None,
                include_ended: Some(true),
                limit: Some(50),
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
        self.action_task = Some(cx.spawn(async move |view, cx| {
            let (jobs_res, agents_res) = futures::future::join(jobs_req, agents_req).await;
            let _ = view.update(cx, |view, cx| {
                match jobs_res {
                    Ok(res) => {
                        view.history_jobs = res.jobs;
                        view.error = None;
                    }
                    Err(error) => view.error = Some(error.to_string()),
                }
                if let Ok(res) = agents_res {
                    view.remote_agents = res.children;
                }
                cx.notify();
            });
        }));
    }

    pub fn select_job(&mut self, job_id: String, cx: &mut Context<Self>) {
        self.selected_id = Some(job_id.clone());
        self.selected_detail = self.find_job(&job_id).cloned();
        self.selected_files.clear();
        self.selected_files_dir = None;
        self.selected_warnings.clear();
        self.downloaded_notice = None;
        self.log_buffer.clear();
        self.detail_tasks.clear();

        let id_get = job_id.clone();
        let get_req = self.machine.request::<JobsGet>(
            JobGetParams {
                app: None,
                job_id: job_id.clone(),
            },
            cx,
        );
        let files_req = self.machine.request::<JobsFilesList>(
            JobFilesListParams {
                app: None,
                job_id: job_id.clone(),
            },
            cx,
        );
        self.detail_tasks.push(cx.spawn(async move |view, cx| {
            let (got, files) = futures::future::join(get_req, files_req).await;
            let _ = view.update(cx, |view, cx| {
                if view.selected_id.as_deref() != Some(id_get.as_str()) {
                    return;
                }
                if let Ok(detail) = got {
                    view.selected_detail = Some(detail.job);
                    view.selected_files_dir = detail.files_dir;
                    view.selected_warnings = detail.file_warnings;
                }
                if let Ok(listed) = files {
                    view.selected_files = listed.files;
                    if listed.files_dir.is_some() {
                        view.selected_files_dir = listed.files_dir;
                    }
                }
                cx.notify();
            });
        }));

        let is_local = self
            .selected_detail
            .as_ref()
            .is_some_and(|job| job.role == JobRole::Local);
        if !is_local {
            let id_tail = job_id.clone();
            let tail_req = self.machine.request::<JobsLogRead>(
                JobLogReadParams {
                    app: None,
                    job_id: job_id.clone(),
                    tail_lines: Some(200),
                    max_bytes: None,
                },
                cx,
            );
            self.detail_tasks.push(cx.spawn(async move |view, cx| {
                if let Ok(tail) = tail_req.await {
                    let _ = view.update(cx, |view, cx| {
                        if view.selected_id.as_deref() == Some(id_tail.as_str())
                            && view.log_buffer.bytes_len() == 0
                            && !tail.text.is_empty()
                        {
                            view.log_buffer
                                .replace_tail(&tail.text, tail.dropped_before);
                            cx.notify();
                        }
                    });
                }
            }));

            let id_stream = job_id.clone();
            let log_sub = self.machine.subscribe::<JobsLogTopic>(
                JobLogParams {
                    app: None,
                    job_id,
                    offset: 0,
                },
                cx,
            );
            self.detail_tasks.push(cx.spawn(async move |view, cx| {
                let Ok(mut stream) = log_sub else {
                    return;
                };
                while let Some(step) = stream.next().await {
                    let Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) = step else {
                        break;
                    };
                    let bytes = minicode_ui::feed_links::decode_base64(&data.data_base64)
                        .unwrap_or_default();
                    let eof = data.eof;
                    if view
                        .update(cx, |view, cx| {
                            if view.selected_id.as_deref() != Some(id_stream.as_str()) {
                                return;
                            }
                            view.log_buffer
                                .append_chunk(data.offset, data.dropped_before, &bytes);
                            cx.notify();
                        })
                        .is_err()
                    {
                        return;
                    }
                    if eof {
                        break;
                    }
                }
            }));
        }
        cx.notify();
    }

    pub fn stop_job(&mut self, job_id: String, cx: &mut Context<Self>) {
        let req = self.machine.request::<JobsStop>(
            JobStopParams {
                app: None,
                job_id,
                by: None,
            },
            cx,
        );
        self.action_task = Some(cx.spawn(async move |view, cx| {
            let result = req.await;
            let _ = view.update(cx, |view, cx| {
                match result {
                    Ok(res) => {
                        if view.selected_id.as_deref() == Some(res.job.id.as_str()) {
                            view.selected_detail = Some(res.job);
                        }
                        view.error = None;
                    }
                    Err(error) => view.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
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

    pub fn preview_collected_file(&mut self, job_id: String, path: String, cx: &mut Context<Self>) {
        let req = self.machine.request::<JobsFilesGet>(
            JobFilesGetParams {
                app: None,
                job_id,
                path: path.clone(),
                offset: 0,
                max_bytes: Some(64 * 1024),
            },
            cx,
        );
        self.action_task = Some(cx.spawn(async move |view, cx| {
            let result = req.await;
            let _ = view.update(cx, |view, cx| {
                match result {
                    Ok(chunk) => {
                        let bytes = minicode_ui::feed_links::decode_base64(&chunk.bytes_base64)
                            .unwrap_or_default();
                        view.downloaded_notice = Some(format!(
                            "Loaded {path} ({} of {} bytes)",
                            bytes.len(),
                            chunk.size
                        ));
                        view.error = None;
                    }
                    Err(error) => view.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn offline_machines(&self) -> HashSet<&str> {
        self.machines
            .iter()
            .filter(|m| m.connection != MachineConnection::Connected)
            .map(|m| m.environment_id.as_str())
            .collect()
    }

    pub(super) fn is_job_machine_offline(&self, job: &Job) -> bool {
        if job.role != JobRole::Origin {
            return false;
        }
        let offline = self.offline_machines();
        job.machine_id
            .as_deref()
            .is_some_and(|env| offline.contains(env))
    }

    fn all_jobs(&self) -> Vec<Job> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        if let Some(active) = &self.active {
            for job in active
                .running
                .iter()
                .chain(active.queued.iter())
                .chain(active.recent.iter())
            {
                if seen.insert(job.id.clone()) {
                    out.push(job.clone());
                }
            }
        }
        for job in &self.history_jobs {
            if seen.insert(job.id.clone()) {
                out.push(job.clone());
            }
        }
        out
    }

    pub(super) fn find_job(&self, id: &str) -> Option<&Job> {
        if let Some(active) = &self.active
            && let Some(job) = active
                .running
                .iter()
                .chain(active.queued.iter())
                .chain(active.recent.iter())
                .find(|job| job.id == id)
        {
            return Some(job);
        }
        self.history_jobs.iter().find(|job| job.id == id)
    }

    fn render_machine_strip(&self, cx: &Context<Self>) -> AnyElement {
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
        let cached_remote: HashMap<
            &str,
            &minicode_connection::minicode_protocol::jobs::RemoteMachineJobsStatus,
        > = self
            .active
            .as_ref()
            .map(|a| {
                a.remote_machines
                    .iter()
                    .map(|m| (m.environment_id.as_str(), m))
                    .collect()
            })
            .unwrap_or_default();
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
            let slots_detail = cached.filter(|c| c.online).map(|c| {
                let mut parts = vec![format!("{}/{} slots", c.running, c.slots)];
                if c.queued > 0 {
                    parts.push(format!("{} queued", c.queued));
                }
                if c.paused {
                    parts.push("paused".to_owned());
                }
                parts.join(" · ")
            });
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
                        slots_detail.map(|text| div().text_color(look.text_tertiary).child(text)),
                    )
                    .when(cached.is_none() && (running > 0 || queued > 0), |row| {
                        row.child(
                            div()
                                .text_color(look.text_tertiary)
                                .child(format!("{running} running · {queued} queued")),
                        )
                    }),
            );
        }
        strip.into_any_element()
    }

    fn render_job_row(&self, job: &Job, cx: &Context<Self>) -> AnyElement {
        let look = *theme(cx);
        let offline = self.is_job_machine_offline(job);
        let state = classify_job(job, offline);
        let selected = self.selected_id.as_deref() == Some(job.id.as_str());
        let select_id = job.id.clone();
        let stop_id = job.id.clone();
        let machine_label = job
            .machine_name
            .clone()
            .unwrap_or_else(|| "This Mac".to_owned());

        div()
            .id(SharedString::from(format!("jobs-row-{}", job.id)))
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .rounded(RADIUS_DESKTOP.sm)
            .px_3()
            .py_2()
            .bg(if selected {
                look.fill_hover
            } else {
                look.fill_subtle
            })
            .cursor_pointer()
            .on_click(cx.listener(move |view, _, _, cx| {
                view.select_job(select_id.clone(), cx);
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .flex_1()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_step(PX_13)
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(look.text)
                                    .child(job.title.clone()),
                            )
                            .child(
                                Badge::new(
                                    SharedString::from(format!("jobs-row-badge-{}", job.id)),
                                    state.label(),
                                )
                                .tone(state.tone()),
                            ),
                    )
                    .child(
                        div()
                            .text_step(PX_12)
                            .text_color(look.text_tertiary)
                            .child(machine_label),
                    ),
            )
            .children(can_stop(job).then(|| {
                Button::ghost(SharedString::from(format!("jobs-stop-{}", job.id)), "Stop")
                    .danger(true)
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.stop_job(stop_id.clone(), cx);
                    }))
            }))
            .into_any_element()
    }
}

impl Render for JobsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = *theme(cx);
        let jobs = self.all_jobs();
        let running: Vec<&Job> = jobs
            .iter()
            .filter(|j| {
                matches!(
                    j.status,
                    minicode_connection::minicode_protocol::jobs::JobStatus::Running
                        | minicode_connection::minicode_protocol::jobs::JobStatus::Starting
                )
            })
            .collect();
        let queued: Vec<&Job> = jobs
            .iter()
            .filter(|j| {
                matches!(
                    j.status,
                    minicode_connection::minicode_protocol::jobs::JobStatus::Queued
                        | minicode_connection::minicode_protocol::jobs::JobStatus::Preparing
                )
            })
            .collect();
        let finished: Vec<&Job> = jobs
            .iter()
            .filter(|j| j.status == minicode_connection::minicode_protocol::jobs::JobStatus::Ended)
            .take(20)
            .collect();

        let mut list_col = div()
            .id("jobs-list")
            .flex()
            .flex_col()
            .w(px(340.))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .border_r_1()
            .border_color(look.stroke_separator)
            .p_4()
            .gap_3();

        if !running.is_empty() {
            list_col = list_col.child(section_label("Running", cx));
            for job in running {
                list_col = list_col.child(self.render_job_row(job, cx));
            }
        }
        if !queued.is_empty() {
            list_col = list_col.child(section_label("Queued", cx));
            for job in queued {
                list_col = list_col.child(self.render_job_row(job, cx));
            }
        }
        if !finished.is_empty() {
            list_col = list_col.child(section_label("Finished", cx));
            for job in finished {
                list_col = list_col.child(self.render_job_row(job, cx));
            }
        }
        if !self.remote_agents.is_empty() {
            list_col = list_col.child(section_label("Remote subagents", cx));
            for child in &self.remote_agents {
                let confirming =
                    self.confirm_discard_id.as_deref() == Some(child.child_id.as_str());
                let child_id = child.child_id.clone();
                let discard_id = child.child_id.clone();
                let status_text = if child.kept_on_remote {
                    "Unreturned changes".to_owned()
                } else if child.offline {
                    format!("{:?} (offline)", child.state)
                } else {
                    format!("{:?}", child.state)
                };
                list_col = list_col.child(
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
                                        .child(Icon::new(
                                            HugeIcon::Laptop,
                                            px(13.),
                                            look.text_tertiary,
                                        ))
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
                        .children(child.kept_on_remote.then(|| {
                            if confirming {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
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
                                    )
                                    .child(
                                        Button::ghost(
                                            SharedString::from(format!(
                                                "ra-discard-cancel-{}",
                                                child.child_id
                                            )),
                                            "Cancel",
                                        )
                                        .on_click(
                                            cx.listener(|view, _, _, cx| {
                                                view.confirm_discard_id = None;
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .into_any_element()
                            } else {
                                Button::ghost(
                                    SharedString::from(format!("ra-discard-{}", child.child_id)),
                                    format!("Discard changes on {}", child.machine_name),
                                )
                                .danger(true)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.confirm_discard_id = Some(child_id.clone());
                                    cx.notify();
                                }))
                                .into_any_element()
                            }
                        })),
                );
            }
        }
        if jobs.is_empty() && self.remote_agents.is_empty() {
            list_col = list_col.child(
                div()
                    .text_step(PX_13)
                    .text_color(look.text_tertiary)
                    .child("No jobs running or finished."),
            );
        }

        div()
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .bg(look.bg)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .h(px(44.))
                    .pl(px(self.title_inset + 16.))
                    .pr_4()
                    .border_b_1()
                    .border_color(look.stroke_separator)
                    .titlebar_drag()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(Icon::new(HugeIcon::Terminal, px(15.), look.text_tertiary))
                            .child(
                                div()
                                    .text_step(PX_15)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(look.text)
                                    .child("Jobs"),
                            ),
                    )
                    .child(
                        div().outside_titlebar_drag().child(
                            Button::ghost("jobs-refresh", "Refresh")
                                .icon(HugeIcon::RefreshCw)
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.refresh_lists(cx);
                                })),
                        ),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .px_4()
                    .py_2()
                    .border_b_1()
                    .border_color(look.stroke_separator)
                    .child(self.render_machine_strip(cx)),
            )
            .children(self.error.as_ref().map(|err| {
                div()
                    .px_4()
                    .pt_2()
                    .child(Note::new("jobs-error", NoteTone::Bad, err.clone()))
            }))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(list_col)
                    .child(self.render_detail(cx)),
            )
    }
}
