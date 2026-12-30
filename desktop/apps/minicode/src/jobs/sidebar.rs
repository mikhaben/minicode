use std::collections::HashSet;

use gpui::{
    AnyElement, Context, FontWeight, IntoElement, ListOffset, SharedString, Window, div, list,
    prelude::*, px,
};
use minicode_connection::minicode_protocol::jobs::{Job, JobStatus};
use minicode_connection::minicode_protocol::remote_agents::RemoteAgentLink;
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::a11y::Named;
use minicode_ui::badge::{Badge, BadgeTone};
use minicode_ui::controls::section_label;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::list::{Row, RowList};
use minicode_ui::type_scale::{PX_12, PX_13, TypeScaled};
use minicode_ui::{Button, theme};

use super::row::JobRow;
use super::state::{
    can_discard_checkout, is_discarding_checkout, job_machine, remote_child_state_label,
};
use super::view::JobsView;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum JobGroup {
    Working,
    Waiting,
    Finished,
}

impl JobGroup {
    pub(super) fn of(job: &Job) -> Self {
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

#[derive(Clone, Copy)]
enum JobLocation {
    Running(usize),
    Waiting(usize),
    Recent(usize),
    History(usize),
    Selected,
}

#[derive(Clone, Copy)]
enum SidebarItem {
    Group(JobGroup),
    Job(JobLocation),
    Empty,
    Agents,
    Agent(usize),
    Device(usize),
}

struct SidebarRow {
    id: SharedString,
    item: SidebarItem,
}

impl PartialEq for SidebarRow {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

pub(super) struct Sidebar {
    list: RowList<SidebarRow>,
    pub(super) dirty: bool,
    devices_revision: u64,
}

impl Sidebar {
    pub(super) fn new() -> Self {
        Self {
            list: RowList::with_uniform_item_height(px(90.), px(30.)),
            dirty: true,
            devices_revision: 0,
        }
    }
}

fn sidebar_row(id: impl Into<SharedString>, item: SidebarItem, signature: u64) -> Row<SidebarRow> {
    Row {
        key: SidebarRow {
            id: id.into(),
            item,
        },
        signature,
    }
}

impl JobsView {
    fn indexed_jobs(&self) -> impl Iterator<Item = (JobLocation, &Job)> {
        let mut seen = HashSet::new();
        self.active
            .iter()
            .flat_map(|active| {
                active
                    .running
                    .iter()
                    .enumerate()
                    .map(|(index, job)| (JobLocation::Running(index), job))
                    .chain(
                        active
                            .queued
                            .iter()
                            .enumerate()
                            .map(|(index, job)| (JobLocation::Waiting(index), job)),
                    )
                    .chain(
                        active
                            .recent
                            .iter()
                            .enumerate()
                            .map(|(index, job)| (JobLocation::Recent(index), job)),
                    )
            })
            .chain(
                self.history_jobs
                    .iter()
                    .enumerate()
                    .map(|(index, job)| (JobLocation::History(index), job)),
            )
            .chain(
                self.selected_detail
                    .iter()
                    .filter(|_| self.selected_outside_list)
                    .map(|job| (JobLocation::Selected, job)),
            )
            .filter(move |(_, job)| seen.insert(job.id.as_str()))
            .map(|(location, job)| (location, self.stop_requests.job(job)))
    }

    pub(super) fn all_jobs(&self) -> impl Iterator<Item = &Job> {
        self.indexed_jobs().map(|(_, job)| job)
    }

    fn job_at(&self, location: JobLocation) -> Option<&Job> {
        let observed = match location {
            JobLocation::Running(index) => self.active.as_ref()?.running.get(index),
            JobLocation::Waiting(index) => self.active.as_ref()?.queued.get(index),
            JobLocation::Recent(index) => self.active.as_ref()?.recent.get(index),
            JobLocation::History(index) => self.history_jobs.get(index),
            JobLocation::Selected => self.selected_detail.as_ref(),
        }?;
        Some(self.stop_requests.job(observed))
    }

    fn sidebar_rows(&self) -> Vec<Row<SidebarRow>> {
        let (mut working, mut waiting, mut finished) = (Vec::new(), Vec::new(), Vec::new());
        for entry @ (_, job) in self
            .indexed_jobs()
            .filter(|(_, job)| self.scope.shows(job_machine(job)))
        {
            match JobGroup::of(job) {
                JobGroup::Working => working.push(entry),
                JobGroup::Waiting => waiting.push(entry),
                JobGroup::Finished => finished.push(entry),
            }
        }
        waiting.sort_by_key(|(_, job)| (job.queue_position.unwrap_or(u32::MAX), job.seq));
        finished.sort_by_key(|(_, job)| {
            std::cmp::Reverse((job.ended_at.unwrap_or(job.updated_at), job.seq))
        });
        let mut rows = Vec::new();
        for (group, jobs) in [
            (JobGroup::Working, working),
            (JobGroup::Waiting, waiting),
            (JobGroup::Finished, finished),
        ] {
            if jobs.is_empty() {
                continue;
            }
            rows.push(sidebar_row(group.label(), SidebarItem::Group(group), 0));
            if !self.collapsed.contains(&group) {
                rows.extend(jobs.into_iter().map(|(location, job)| {
                    sidebar_row(
                        format!("job:{}", job.id),
                        SidebarItem::Job(location),
                        u64::from(self.stop_requests.error(job).is_some()),
                    )
                }));
            }
        }
        if rows.is_empty() {
            rows.push(sidebar_row("empty", SidebarItem::Empty, 0));
        }

        let mut agents = self
            .remote_agents
            .iter()
            .enumerate()
            .filter(|(_, agent)| self.scope.shows(Some(&agent.remote_env)))
            .peekable();
        if agents.peek().is_some() {
            rows.push(sidebar_row("agents", SidebarItem::Agents, 0));
            rows.extend(agents.map(|(index, agent)| {
                sidebar_row(
                    format!("agent:{}", agent.child_id),
                    SidebarItem::Agent(index),
                    u64::from(can_discard_checkout(agent)),
                )
            }));
        }
        rows.extend(
            self.device_preview
                .active
                .iter()
                .enumerate()
                .filter(|(_, lease)| self.scope.shows(lease.machine_id.as_deref()))
                .map(|(index, lease)| {
                    sidebar_row(
                        format!("device:{}", lease.handle),
                        SidebarItem::Device(index),
                        0,
                    )
                }),
        );
        rows
    }

    pub(super) fn render_sidebar(&mut self, cx: &Context<Self>) -> AnyElement {
        if self.sidebar.dirty || self.sidebar.devices_revision != self.device_preview.revision {
            let rows = self.sidebar_rows();
            self.sidebar.list.sync(rows);
            self.sidebar.dirty = false;
            self.sidebar.devices_revision = self.device_preview.revision;
        }
        if self.reveal_selected
            && let Some(id) = &self.selected_id
        {
            let key = format!("job:{id}");
            if let Some(index) = self
                .sidebar
                .list
                .rows()
                .iter()
                .position(|row| row.key.id.as_ref() == key.as_str())
            {
                let state = self.sidebar.list.state();
                if state.viewport_bounds().size.height == px(0.) {
                    state.scroll_to(ListOffset {
                        item_ix: index.saturating_sub(1),
                        offset_in_item: px(0.),
                    });
                } else {
                    state.scroll_to_reveal_item(index);
                }
                self.reveal_selected = false;
            }
        }

        let entity = cx.entity();
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("jobs-list")
                    .debug_selector(|| "job-sidebar".into())
                    .absolute()
                    .inset_0()
                    .child(
                        list(
                            self.sidebar.list.state().clone(),
                            move |index, window, cx| {
                                entity.update(cx, |view, cx| {
                                    view.render_sidebar_row(index, window, cx)
                                })
                            },
                        )
                        .size_full()
                        .p(px(8.)),
                    )
                    .child(self.sidebar.list.scrollbar()),
            )
            .into_any_element()
    }

    fn render_sidebar_row(
        &self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(row) = self.sidebar.list.rows().get(index) else {
            return div().into_any_element();
        };
        let focus = window.use_keyed_state(row.key.id.clone(), cx, |_, cx| cx.focus_handle());
        let focus = focus.read(cx).clone();
        self.sidebar.list.reveal_when_focused(
            index,
            focus.contains_focused(window, cx),
            cx.entity_id(),
            cx,
        );
        let content = match row.key.item {
            SidebarItem::Group(group) => Some(self.render_group_header(group, cx)),
            SidebarItem::Job(location) => self
                .job_at(location)
                .map(|job| self.render_job_row(job, cx)),
            SidebarItem::Empty => Some(
                div()
                    .px(px(6.))
                    .py(px(8.))
                    .text_step(PX_13)
                    .text_color(theme(cx).text_tertiary)
                    .child("No jobs")
                    .into_any_element(),
            ),
            SidebarItem::Agents => Some(section_label("Remote subagents", cx).into_any_element()),
            SidebarItem::Agent(index) => self
                .remote_agents
                .get(index)
                .map(|agent| self.render_remote_agent(agent, cx)),
            SidebarItem::Device(index) => self
                .device_preview
                .active
                .get(index)
                .map(|lease| self.render_machine_device_pill(lease, cx)),
        };
        div()
            .track_focus(&focus)
            .w_full()
            .children(content)
            .into_any_element()
    }

    fn render_job_row(&self, job: &Job, cx: &Context<Self>) -> AnyElement {
        #[cfg(test)]
        gpui::frame_stats::count("Jobs sidebar job rows built");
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
                view.sidebar.dirty = true;
                cx.notify();
            }))
            .into_any_element()
    }

    fn render_remote_agent(&self, child: &RemoteAgentLink, cx: &Context<Self>) -> AnyElement {
        let look = *theme(cx);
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
                        .tone(if child.kept_on_remote || child.offline {
                            BadgeTone::Warn
                        } else {
                            BadgeTone::Neutral
                        }),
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
                                    SharedString::from(format!("ra-discard-ok-{}", child.child_id)),
                                    "Confirm discard",
                                )
                                .danger(true)
                                .on_click(cx.listener(
                                    move |view, _, _, cx| {
                                        view.discard_remote_checkout(discard_id.clone(), cx);
                                    },
                                )),
                            ),
                        )
                        .child(
                            Button::ghost(
                                SharedString::from(format!("ra-discard-cancel-{}", child.child_id)),
                                "Cancel",
                            )
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.confirm_discard_id = None;
                                cx.notify();
                            })),
                        )
                        .into_any_element()
                } else {
                    let disc_sel = format!("ra-discard-{}", child.child_id);
                    div()
                        .self_start()
                        .debug_selector(move || disc_sel.clone())
                        .child(
                            Button::ghost(
                                SharedString::from(format!("ra-discard-{}", child.child_id)),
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
            .into_any_element()
    }
}
