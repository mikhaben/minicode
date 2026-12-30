use gpui::{AnyElement, Context, FontWeight, IntoElement, Task, div, prelude::*, px};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::jobs::{
    Job, JobOutcome, JobProjectGetParams, JobProjectSetParams, JobRole, JobStatus, JobStopParams,
    JobsActiveParams, JobsActiveTopic, JobsProjectGet, JobsProjectSet, JobsStop,
};
use minicode_connection::minicode_protocol::projects::{ProjectsList, ProjectsListParams};
use minicode_connection::minicode_protocol::remote_agents::{
    RemoteAgentStatusParams, RemoteAgentsStatus,
};
use minicode_connection::minicode_protocol::settings::{
    SettingKey, SettingsSet, SettingsSetParams,
};
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::badge::{Badge, BadgeTone};
use minicode_ui::controls::{Segmented, SegmentedLook, Toggle, ToggleLook, section_label};
use minicode_ui::type_scale::{PX_12, PX_13, TypeScaled};
use minicode_ui::{Button, InputLook, TextInput, theme};

use super::{MachinesPage, topology::Selected};

impl MachinesPage {
    pub(super) fn watch_jobs_active(&mut self, cx: &mut Context<Self>) {
        let subscribed = self
            .detail
            .subscribe::<JobsActiveTopic>(JobsActiveParams { app: None }, cx);
        let id = self.detail.id.clone();
        let task: Task<()> = cx.spawn(async move |page, cx| {
            let mut feed = match subscribed {
                Ok(feed) => feed,
                Err(error) => {
                    let _ = page.update(cx, |page, cx| {
                        page.stream_errors.insert("Jobs", error.to_string());
                        cx.notify();
                    });
                    return;
                }
            };
            while let Some(step) = feed.next().await {
                if page
                    .update(cx, |page, cx| {
                        if page.detail.id != id {
                            return;
                        }
                        match step {
                            Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                                if page.battery_loaded_for.as_ref() != Some(&id) {
                                    let start_text = data
                                        .battery_start_floor
                                        .map(|n| n.to_string())
                                        .unwrap_or_default();
                                    let stop_text = data
                                        .battery_stop_floor
                                        .map(|n| n.to_string())
                                        .unwrap_or_default();
                                    page.battery_start
                                        .update(cx, |field, cx| field.set_text(start_text, cx));
                                    page.battery_stop
                                        .update(cx, |field, cx| field.set_text(stop_text, cx));
                                    page.battery_loaded_for = Some(id.clone());
                                }
                                page.jobs_state = Some(data);
                                page.stream_errors.remove("Jobs");
                            }
                            Err(error) => {
                                page.stream_errors.insert("Jobs", error.to_string());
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
        });
        self.detail_feeds.push(task);
    }

    pub(super) fn load_remote_agents_status(&mut self, cx: &mut Context<Self>) {
        let id = self.detail.id.clone();
        let req = self
            .detail
            .request::<RemoteAgentsStatus>(RemoteAgentStatusParams { app: None }, cx);
        self.remote_agents_load = Some(cx.spawn(async move |page, cx| {
            let result = req.await;
            let _ = page.update(cx, |page, cx| {
                if page.detail.id != id {
                    return;
                }
                if let Ok(status) = result {
                    page.remote_agents_status = Some(status);
                    cx.notify();
                }
            });
        }));
    }

    pub(super) fn load_project_permissions(&mut self, cx: &mut Context<Self>) {
        if self.selected == Selected::Hub || matches!(self.selected, Selected::Device(_)) {
            return;
        }
        let local = self.local.clone();
        let list_req = local.request::<ProjectsList>(ProjectsListParams { app: None }, cx);
        self.jobs_load = Some(cx.spawn(async move |page, cx| {
            let Ok(projects) = list_req.await else {
                return;
            };
            let local_only: Vec<_> = projects
                .into_iter()
                .filter(|project| !project.cwd.starts_with("remote://"))
                .collect();
            let mut perms = std::collections::BTreeMap::new();
            let mut local_dirs = std::collections::BTreeMap::new();
            for project in &local_only {
                let req = cx.update(|cx| {
                    local.request::<JobsProjectGet>(
                        JobProjectGetParams {
                            app: None,
                            project_id: project.id.clone(),
                        },
                        cx,
                    )
                });
                if let Ok(res) = req.await {
                    if let Some(dir) = res.local_files_dir {
                        local_dirs.insert(res.project_id.clone(), dir);
                    }
                    perms.insert(res.project_id, res.machines);
                }
            }
            let _ = page.update(cx, |page, cx| {
                page.local_projects = local_only;
                page.project_machines = perms;
                page.project_local_files = local_dirs;
                cx.notify();
            });
        }));
    }

    fn selected_remote_env(&self) -> Option<String> {
        match &self.selected {
            Selected::Ssh(id) => self
                .machines
                .iter()
                .find(|machine| &machine.id == id)
                .map(|machine| machine.environment_id.clone()),
            Selected::Peer(env) => Some(env.clone()),
            Selected::Hub | Selected::Device(_) => None,
        }
    }

    fn set_accept_remote(&mut self, accept: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let request = self.detail.request::<SettingsSet>(
            SettingsSetParams {
                key: SettingKey::JobsAcceptRemote,
                value: serde_json::json!(accept),
            },
            cx,
        );
        self.work = Some(cx.spawn(async move |page, cx| {
            let result = request.await;
            let _ = page.update(cx, |page, cx| {
                page.busy = false;
                if let Err(error) = result {
                    page.error = Some(error.to_string());
                } else {
                    page.error = None;
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn set_accept_simulators(&mut self, accept: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let request = self.detail.request::<SettingsSet>(
            SettingsSetParams {
                key: SettingKey::SimulatorsAcceptRemote,
                value: serde_json::json!(accept),
            },
            cx,
        );
        self.work = Some(cx.spawn(async move |page, cx| {
            let result = request.await;
            let _ = page.update(cx, |page, cx| {
                page.busy = false;
                if let Err(error) = result {
                    page.error = Some(error.to_string());
                } else {
                    page.error = None;
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn set_accept_agents(&mut self, accept: bool, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let request = self.detail.request::<SettingsSet>(
            SettingsSetParams {
                key: SettingKey::AgentsAcceptRemote,
                value: serde_json::json!(accept),
            },
            cx,
        );
        self.work = Some(cx.spawn(async move |page, cx| {
            let result = request.await;
            let _ = page.update(cx, |page, cx| {
                page.busy = false;
                if let Err(error) = result {
                    page.error = Some(error.to_string());
                } else {
                    page.error = None;
                    if let Some(status) = &mut page.remote_agents_status {
                        status.accept_remote = accept;
                    }
                    page.load_remote_agents_status(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn set_agent_limit(&mut self, limit: u32, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let request = self.detail.request::<SettingsSet>(
            SettingsSetParams {
                key: SettingKey::AgentsRemoteLimit,
                value: serde_json::json!(limit),
            },
            cx,
        );
        self.work = Some(cx.spawn(async move |page, cx| {
            let result = request.await;
            let _ = page.update(cx, |page, cx| {
                page.busy = false;
                if let Err(error) = result {
                    page.error = Some(error.to_string());
                } else {
                    page.error = None;
                    if let Some(status) = &mut page.remote_agents_status {
                        status.limit = limit;
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn save_battery_floors(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let start = match parse_battery_percent(self.battery_start.read(cx).text(), "Start floor") {
            Ok(val) => val,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
        };
        let stop = match parse_battery_percent(self.battery_stop.read(cx).text(), "Stop floor") {
            Ok(val) => val,
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
        };
        self.busy = true;
        let request = self.detail.request::<SettingsSet>(
            SettingsSetParams {
                key: SettingKey::JobsBattery,
                value: serde_json::json!({ "start": start, "stop": stop }),
            },
            cx,
        );
        self.work = Some(cx.spawn(async move |page, cx| {
            let result = request.await;
            let _ = page.update(cx, |page, cx| {
                page.busy = false;
                if let Err(error) = result {
                    page.error = Some(error.to_string());
                } else {
                    page.error = None;
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn set_job_slots(&mut self, slots: Option<u32>, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        let request = self.detail.request::<SettingsSet>(
            SettingsSetParams {
                key: SettingKey::JobsSlots,
                value: serde_json::json!(slots),
            },
            cx,
        );
        self.work = Some(cx.spawn(async move |page, cx| {
            let result = request.await;
            let _ = page.update(cx, |page, cx| {
                page.busy = false;
                if let Err(error) = result {
                    page.error = Some(error.to_string());
                } else {
                    page.error = None;
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn set_project_allowed(
        &mut self,
        project_id: String,
        env_id: String,
        allowed: bool,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        let Some(mut machines) = self.project_machines.get(&project_id).cloned() else {
            return;
        };
        if allowed {
            if !machines.iter().any(|existing| existing == &env_id) {
                machines.push(env_id);
            }
        } else {
            machines.retain(|existing| existing != &env_id);
        }
        self.busy = true;
        let request = self.local.request::<JobsProjectSet>(
            JobProjectSetParams {
                app: None,
                project_id: project_id.clone(),
                machines,
            },
            cx,
        );
        self.work = Some(cx.spawn(async move |page, cx| {
            let result = request.await;
            let _ = page.update(cx, |page, cx| {
                page.busy = false;
                match result {
                    Ok(saved) => {
                        page.project_machines
                            .insert(saved.project_id, saved.machines);
                        page.error = None;
                    }
                    Err(error) => page.error = Some(error.to_string()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn stop_machine_job(&mut self, job_id: String, cx: &mut Context<Self>) {
        let request = self.detail.request::<JobsStop>(
            JobStopParams {
                app: None,
                job_id,
                by: None,
            },
            cx,
        );
        self.work = Some(cx.spawn(async move |page, cx| {
            if let Err(error) = request.await {
                let _ = page.update(cx, |page, cx| {
                    page.error = Some(error.to_string());
                    cx.notify();
                });
            }
        }));
    }

    pub(super) fn render_jobs_section(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let state = self.jobs_state.as_ref()?;
        let look = *theme(cx);
        let weak_accept = cx.weak_entity();
        let accept_toggle = Toggle::new(
            "machine-accept-jobs",
            "Accept jobs",
            state.accept_remote,
            ToggleLook::minicode(&look),
        )
        .on_change(crate::settings::with_switch_sound(move |on, _, cx| {
            let _ = weak_accept.update(cx, |page, cx| page.set_accept_remote(on, cx));
        }));

        let weak_slots = cx.weak_entity();
        let slots_picker = Segmented::new(
            "machine-job-slots",
            "Slots",
            vec![
                (None, "Auto".into()),
                (Some(0_u32), "0".into()),
                (Some(1_u32), "1".into()),
                (Some(2_u32), "2".into()),
                (Some(3_u32), "3".into()),
                (Some(4_u32), "4".into()),
            ],
            state.slots_configured,
            SegmentedLook::minicode(&look),
        )
        .on_change(move |value, _, cx| {
            let _ = weak_slots.update(cx, |page, cx| page.set_job_slots(*value, cx));
        });

        let mut section = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(section_label("Jobs", cx))
            .child(
                self.reveal.control(
                    "accept-jobs",
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_4()
                        .child(
                            div()
                                .text_step(PX_13)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(look.text)
                                .child("Accept jobs"),
                        )
                        .child(accept_toggle),
                    cx,
                ),
            )
            .child(
                self.reveal.control(
                    "job-slots",
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_4()
                        .child(
                            div()
                                .text_step(PX_13)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(look.text)
                                .child(format!("Slots ({} active)", state.slots)),
                        )
                        .child(div().w(px(230.)).child(slots_picker)),
                    cx,
                ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .text_step(PX_13)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(look.text)
                            .child("Battery floors (%)"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                TextInput::new(
                                    "machine-battery-start-input",
                                    self.battery_start.clone(),
                                    InputLook::minicode(&look),
                                )
                                .width(px(76.)),
                            )
                            .child(
                                TextInput::new(
                                    "machine-battery-stop-input",
                                    self.battery_stop.clone(),
                                    InputLook::minicode(&look),
                                )
                                .width(px(76.)),
                            )
                            .child(Button::ghost("machine-battery-save", "Save").on_click(
                                cx.listener(|page, _, _, cx| page.save_battery_floors(cx)),
                            )),
                    ),
            );

        if let Some(reason) = &state.slot_blocked_reason {
            section = section.child(minicode_ui::Note::new(
                "machine-slot-blocked",
                minicode_ui::NoteTone::Warn,
                reason.clone(),
            ));
        }

        let accept_agents = self
            .remote_agents_status
            .as_ref()
            .is_some_and(|status| status.accept_remote);
        let agent_limit = self
            .remote_agents_status
            .as_ref()
            .map_or(1_u32, |status| status.limit.clamp(1, 8));
        let active_agents = self
            .remote_agents_status
            .as_ref()
            .map_or(0_u32, |status| status.active_count);
        let weak_accept_agents = cx.weak_entity();
        let accept_agents_toggle = Toggle::new(
            "machine-accept-agents",
            "Accept agents",
            accept_agents,
            ToggleLook::minicode(&look),
        )
        .disabled(self.remote_agents_status.is_none() || self.busy)
        .on_change(crate::settings::with_switch_sound(move |on, _, cx| {
            let _ = weak_accept_agents.update(cx, |page, cx| page.set_accept_agents(on, cx));
        }));
        let weak_agent_limit = cx.weak_entity();
        let agent_limit_picker = Segmented::new(
            "machine-agent-limit",
            "Agent limit",
            (1_u32..=8)
                .map(|n| (n, n.to_string().into()))
                .collect::<Vec<_>>(),
            agent_limit,
            SegmentedLook::minicode(&look),
        )
        .on_change(move |value, _, cx| {
            let _ = weak_agent_limit.update(cx, |page, cx| page.set_agent_limit(*value, cx));
        });
        let weak_accept_simulators = cx.weak_entity();
        let accept_simulators_toggle = Toggle::new(
            "machine-accept-simulators",
            "Accept simulators",
            state.accept_simulators,
            ToggleLook::minicode(&look),
        )
        .disabled(self.busy)
        .on_change(crate::settings::with_switch_sound(move |on, _, cx| {
            let _ =
                weak_accept_simulators.update(cx, |page, cx| page.set_accept_simulators(on, cx));
        }));
        section = section
            .child(
                self.reveal.control(
                    "accept-simulators",
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_4()
                        .child(
                            div()
                                .text_step(PX_13)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(look.text)
                                .child("Accept simulators"),
                        )
                        .child(accept_simulators_toggle),
                    cx,
                ),
            )
            .child(
                self.reveal.control(
                    "accept-agents",
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_4()
                        .child(
                            div()
                                .text_step(PX_13)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(look.text)
                                .child("Accept agents"),
                        )
                        .child(accept_agents_toggle),
                    cx,
                ),
            )
            .child(
                self.reveal.control(
                    "agent-limit",
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_4()
                        .child(
                            div()
                                .text_step(PX_13)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(look.text)
                                .child(format!("Agent limit ({active_agents} active)")),
                        )
                        .child(div().w(px(230.)).child(agent_limit_picker)),
                    cx,
                ),
            );
        if self.selected_remote_env().is_some() {
            section = section.child(minicode_ui::Note::new(
                "machine-remote-agents-setup-note",
                minicode_ui::NoteTone::Plain,
                "Install and sign in to harnesses on this machine yourself. Minicode copies no login, skill or setting; a remote child uses this machine's own.",
            ));
        }

        if let Some(env_id) = self.selected_remote_env()
            && !self.local_projects.is_empty()
        {
            let mut project_rows = div().flex().flex_col().gap(px(6.));
            for project in &self.local_projects {
                let loaded_machines = self.project_machines.get(&project.id);
                let allowed =
                    loaded_machines.is_some_and(|list| list.iter().any(|id| id == &env_id));
                let title = project.label.as_ref().unwrap_or(&project.name).clone();
                let local_dir = self.project_local_files.get(&project.id).cloned();
                let pid = project.id.clone();
                let env = env_id.clone();
                let weak_proj = cx.weak_entity();
                let toggle = Toggle::new(
                    gpui::SharedString::from(format!("machine-project-{}", project.id)),
                    title.clone(),
                    allowed,
                    ToggleLook::minicode(&look),
                )
                .disabled(loaded_machines.is_none() || self.busy)
                .on_change(crate::settings::with_switch_sound(move |on, _, cx| {
                    let pid = pid.clone();
                    let env = env.clone();
                    let _ = weak_proj.update(cx, |page, cx| {
                        page.set_project_allowed(pid, env, on, cx);
                    });
                }));
                let label_col = div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().text_step(PX_13).text_color(look.text).child(title))
                    .children((allowed && local_dir.is_some()).then(|| {
                        div()
                            .text_step(PX_12)
                            .text_color(look.text_tertiary)
                            .child(local_dir.unwrap_or_default())
                    }));
                project_rows = project_rows.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_4()
                        .child(label_col)
                        .child(toggle),
                );
            }
            section = section
                .child(section_label("Allowed projects", cx))
                .child(minicode_ui::Note::new(
                    "machine-project-history-note",
                    minicode_ui::NoteTone::Plain,
                    "Allowing a project sends its full committed Git history to this machine.",
                ))
                .child(project_rows);
        }

        let mut list_rows = div().flex().flex_col().gap(px(6.));
        let active_jobs = state
            .running
            .iter()
            .chain(state.queued.iter())
            .filter(|job| job.role != JobRole::Origin);
        let mut any_job = false;
        for job in active_jobs {
            any_job = true;
            list_rows = list_rows.child(self.render_job_row(job, true, &look, cx));
        }
        for job in state
            .recent
            .iter()
            .filter(|job| job.role != JobRole::Origin)
            .take(10)
        {
            any_job = true;
            list_rows = list_rows.child(self.render_job_row(job, false, &look, cx));
        }
        if any_job {
            section = section.child(list_rows);
        }
        Some(section.into_any_element())
    }

    fn render_job_row(
        &self,
        job: &Job,
        stoppable: bool,
        look: &minicode_theme::Theme,
        cx: &Context<Self>,
    ) -> AnyElement {
        let (label, tone) = job_status_badge(job);
        let job_id = job.id.clone();
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .rounded(RADIUS_DESKTOP.sm)
            .bg(look.fill_subtle)
            .px_3()
            .py_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_step(PX_12)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(look.text)
                            .child(job.title.clone()),
                    )
                    .child(
                        Badge::new(
                            gpui::SharedString::from(format!("job-status-{}", job.id)),
                            label,
                        )
                        .tone(tone),
                    ),
            )
            .children(stoppable.then(|| {
                Button::ghost(
                    gpui::SharedString::from(format!("stop-job-{}", job.id)),
                    "Stop",
                )
                .danger(true)
                .on_click(cx.listener(move |page, _, _, cx| {
                    page.stop_machine_job(job_id.clone(), cx);
                }))
            }))
            .into_any_element()
    }
}

fn job_status_badge(job: &Job) -> (String, BadgeTone) {
    match job.status {
        JobStatus::Preparing => ("Preparing".into(), BadgeTone::Neutral),
        JobStatus::Queued => (
            job.queue_position
                .map_or_else(|| "Queued".into(), |pos| format!("Queued #{pos}")),
            BadgeTone::Neutral,
        ),
        JobStatus::Starting => ("Starting".into(), BadgeTone::Ok),
        JobStatus::Running => ("Running".into(), BadgeTone::Ok),
        JobStatus::Ended => match &job.outcome {
            Some(JobOutcome::Exited { code: 0 }) => ("Passed".into(), BadgeTone::Ok),
            Some(JobOutcome::Exited { code }) => (format!("Exited {code}"), BadgeTone::Bad),
            Some(JobOutcome::Signaled { signal }) => (format!("Signal {signal}"), BadgeTone::Bad),
            Some(JobOutcome::Stopped { .. }) => ("Stopped".into(), BadgeTone::Warn),
            Some(JobOutcome::NotStarted { .. }) => ("Not started".into(), BadgeTone::Bad),
            Some(JobOutcome::Lost { .. }) => ("Lost".into(), BadgeTone::Bad),
            _ => ("Ended".into(), BadgeTone::Neutral),
        },
        JobStatus::Unknown => ("Unknown".into(), BadgeTone::Neutral),
    }
}

fn parse_battery_percent(raw: &str, label: &str) -> Result<Option<u8>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let parsed = trimmed
        .parse::<u8>()
        .map_err(|_| format!("{label} must be a whole number between 0 and 100"))?;
    if parsed > 100 {
        return Err(format!("{label} must be between 0 and 100"));
    }
    Ok(Some(parsed))
}
