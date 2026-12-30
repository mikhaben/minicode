use super::context::PageContext;
#[cfg(test)]
#[path = "archive_tests.rs"]
mod tests;
use crate::machine::Machine;
use gpui::{Context, IntoElement, Render, Subscription, Task, Window, div, prelude::*, px};
use minicode_app_client::rules::{
    labels::session_display_title,
    session_sync::{ListApplied, apply_session_list_event},
};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::sessions::{
    HostProject, HostSessionSummary, ProjectUpdateParams, ProjectsTopic, ProjectsTopicParams,
    ProjectsUpdate, SessionsListParams, SessionsListSnapshot, SessionsListTopic,
};
use minicode_ui::a11y::Named;
use minicode_ui::focus::ButtonStop;
use minicode_ui::type_scale::{PX_11, PX_12, PX_13, TypeScaled};
use minicode_ui::{
    Button,
    controls::{Pagination, SettingsGroup, SettingsListRow, SettingsRow, page_rows},
};
use std::collections::{BTreeMap, HashSet};

pub(crate) const ARCHIVED_PAGE: usize = 25;

pub struct ArchiveMachine {
    pub machine: Machine,
    pub name: String,
    projects: Option<Vec<HostProject>>,
    online: bool,
}

impl ArchiveMachine {
    pub fn new(machine: Machine, name: String) -> Self {
        Self {
            machine,
            name,
            projects: None,
            online: false,
        }
    }
}

pub struct Archives {
    pub(in crate::settings) reveal: crate::settings::search::Reveal,
    machines: Vec<ArchiveMachine>,
    context: PageContext,
    sessions: Vec<HostSessionSummary>,
    sessions_loaded: bool,
    errors: BTreeMap<String, String>,
    action_error: Option<String>,
    pending: HashSet<(usize, String)>,
    show_archived: bool,
    page: usize,
    feeds: Vec<Task<()>>,
    _status: Vec<Subscription>,
}

impl Archives {
    pub fn new(
        mut machines: Vec<ArchiveMachine>,
        context: PageContext,
        cx: &mut Context<Self>,
    ) -> Self {
        for row in &mut machines {
            row.online = super::online(&row.machine, cx);
        }
        let status = machines
            .iter()
            .enumerate()
            .map(|(index, row)| {
                cx.observe(&row.machine.machines, move |page: &mut Self, _, cx| {
                    let online = super::online(&page.machines[index].machine, cx);
                    let reconnect = online && !page.machines[index].online;
                    page.machines[index].online = online;
                    if reconnect {
                        page.watch(cx);
                    }
                    cx.notify();
                })
            })
            .collect();
        let mut page = Self {
            reveal: Default::default(),
            machines,
            show_archived: context.show_archived.get(),
            context,
            sessions: Vec::new(),
            sessions_loaded: false,
            errors: BTreeMap::new(),
            action_error: None,
            pending: HashSet::new(),
            page: 0,
            feeds: Vec::new(),
            _status: status,
        };
        page.watch(cx);
        page
    }

    #[cfg(test)]
    pub(super) fn stage_for_capture(
        &mut self,
        sessions: Vec<HostSessionSummary>,
        page: usize,
        cx: &mut Context<Self>,
    ) {
        self.page = page;
        self.feeds.clear();
        self.sessions = sessions;
        self.sessions_loaded = true;
        cx.notify();
    }

    fn watch(&mut self, cx: &mut Context<Self>) {
        self.feeds.clear();
        for (index, row) in self.machines.iter().enumerate() {
            let subscribed = row
                .machine
                .subscribe::<ProjectsTopic>(ProjectsTopicParams { app: None }, cx);
            self.feeds.push(cx.spawn(async move |page, cx| {
                let mut feed = match subscribed {
                    Ok(feed) => feed,
                    Err(error) => {
                        let _ = page.update(cx, |page, cx| {
                            page.errors
                                .insert(format!("projects-{index}"), error.to_string());
                            cx.notify();
                        });
                        return;
                    }
                };
                while let Some(step) = feed.next().await {
                    if page
                        .update(cx, |page, cx| {
                            match step {
                                Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                                    page.machines[index].projects = Some(data);
                                    page.errors.remove(&format!("projects-{index}"));
                                }
                                Err(error) => {
                                    page.errors
                                        .insert(format!("projects-{index}"), error.to_string());
                                }
                                Ok(_) => {
                                    page.errors.insert(
                                        format!("projects-{index}"),
                                        "Project updates ended. Retry to reconnect.".into(),
                                    );
                                }
                            }
                            cx.notify();
                        })
                        .is_err()
                    {
                        return;
                    }
                }
            }));
        }
        let Some(project) = self.context.project.as_ref() else {
            return;
        };
        let Some(machine) = self
            .machines
            .iter()
            .find(|row| row.machine.id == project.machine)
            .map(|row| row.machine.clone())
        else {
            return;
        };
        let subscribed = machine.subscribe::<SessionsListTopic>(
            SessionsListParams {
                project_id: project.id.clone(),
                accept_unchanged: None,
                filter: None,
                app: None,
                known: None,
            },
            cx,
        );
        self.feeds.push(cx.spawn(async move |page, cx| {
            let mut feed = match subscribed {
                Ok(feed) => feed,
                Err(error) => {
                    let _ = page.update(cx, |page, cx| {
                        page.errors.insert("sessions".into(), error.to_string());
                        cx.notify();
                    });
                    return;
                }
            };
            while let Some(step) = feed.next().await {
                if page
                    .update(cx, |page, cx| {
                        match step {
                            Ok(Step::Snapshot {
                                data: SessionsListSnapshot::List(rows),
                                ..
                            }) => {
                                page.sessions = rows;
                                page.sessions_loaded = true;
                                page.errors.remove("sessions");
                            }
                            Ok(Step::Event { data, .. }) => {
                                if apply_session_list_event(&mut page.sessions, data)
                                    == ListApplied::Resubscribe
                                {
                                    page.errors.insert(
                                        "sessions".into(),
                                        "Conversation updates changed shape. Retry to reconnect."
                                            .into(),
                                    );
                                }
                            }
                            Err(error) => {
                                page.errors.insert("sessions".into(), error.to_string());
                            }
                            Ok(_) => {
                                page.errors.insert(
                                    "sessions".into(),
                                    "Conversation updates ended. Retry to reconnect.".into(),
                                );
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        }));
    }

    fn restore(&mut self, index: usize, project: String, cx: &mut Context<Self>) {
        let key = (index, project.clone());
        if self.pending.contains(&key) || !super::online(&self.machines[index].machine, cx) {
            return;
        }
        self.pending.insert(key.clone());
        self.action_error = None;
        let request = self.machines[index].machine.request::<ProjectsUpdate>(
            ProjectUpdateParams {
                project_id: project,
                archived: Some(false),
                ..Default::default()
            },
            cx,
        );
        cx.spawn(async move |page, cx| {
            let result = request.await;
            let _ = page.update(cx, |page, cx| {
                page.pending.remove(&key);
                match result {
                    Ok(saved) => {
                        if let Some(projects) = &mut page.machines[index].projects
                            && let Some(project) =
                                projects.iter_mut().find(|project| project.id == saved.id)
                        {
                            *project = saved;
                        }
                    }
                    Err(error) => page.action_error = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn show(&mut self, value: bool, cx: &mut Context<Self>) {
        let result = self
            .context
            .toggle_archived
            .as_ref()
            .ok_or_else(|| "This workspace is no longer available".to_owned())
            .and_then(|toggle| toggle(value, cx));
        match result {
            Ok(()) => {
                self.show_archived = value;
                self.context.show_archived.set(value);
                self.action_error = None;
            }
            Err(error) => self.action_error = Some(error),
        }
        cx.notify();
    }
}

impl Render for Archives {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = *minicode_ui::theme(cx);
        let mut projects = SettingsGroup::new(super::look(cx)).title("Archived projects").description("Archive a project from the rail to keep its chats without listing it in the sidebar.");
        let mut found = false;
        for (index, machine) in self.machines.iter().enumerate() {
            for project in machine
                .projects
                .iter()
                .flatten()
                .filter(|project| project.archived && !project.unlisted)
            {
                found = true;
                let id = project.id.clone();
                let title = project.label.clone().unwrap_or_else(|| {
                    minicode_app_client::rules::paths::project_name(&project.cwd).to_owned()
                });
                projects = projects.row(
                    SettingsRow::new(title)
                        .description(project.cwd.clone())
                        .control(
                            Button::secondary(format!("restore-project-{index}-{id}"), "Restore")
                                .disabled(
                                    !super::online(&machine.machine, cx)
                                        || self.pending.contains(&(index, id.clone())),
                                )
                                .on_click(cx.listener(move |page, _, _, cx| {
                                    page.restore(index, id.clone(), cx)
                                })),
                        ),
                );
            }
        }
        if !found {
            projects = projects.empty(if self.machines.iter().any(|row| row.projects.is_none()) {
                if self.errors.is_empty() {
                    "Loading archived projects…"
                } else {
                    "Couldn’t read archived projects"
                }
            } else {
                "No archived projects."
            });
        }
        let title = self.context.project.as_ref().map_or_else(
            || "Archived conversations".into(),
            |project| {
                format!(
                    "Archived in {}",
                    minicode_app_client::rules::paths::project_name(&project.cwd)
                )
            },
        );
        let mut sessions = SettingsGroup::new(super::look(cx)).title(title).row(
            super::toggle(
                &self.reveal,
                "show-archived",
                "Show archived in the sidebar",
                self.show_archived,
                false,
                cx,
                |page, value, cx| page.show(value, cx),
            )
            .description("Keep archived conversations listed alongside the active ones."),
        );
        let mut archived: Vec<_> = self
            .sessions
            .iter()
            .filter(|session| session.archived)
            .collect();
        archived.sort_by_key(|session| std::cmp::Reverse(session.updated_at));
        if self.context.project.is_none() {
            sessions = sessions.empty("Open a project to see its archived conversations.");
        } else if !self.sessions_loaded {
            sessions = sessions.empty(if self.errors.contains_key("sessions") {
                "Couldn’t read archived conversations"
            } else {
                "Loading archived conversations…"
            });
        } else if archived.is_empty() {
            sessions = sessions.empty("No archived conversations in this project.");
        }
        let total = archived.len();
        let shown = page_rows(self.page, ARCHIVED_PAGE, total);
        let tz = jiff::tz::TimeZone::system();
        let dates = minicode_app_core::clock::system_dates();
        let now = jiff::Timestamp::now().as_millisecond();
        let connected = self
            .context
            .project
            .as_ref()
            .and_then(|project| {
                self.machines
                    .iter()
                    .find(|row| row.machine.id == project.machine)
            })
            .is_some_and(|row| super::online(&row.machine, cx));
        for session in &archived[shown] {
            let id = session.id.clone();
            let open = self.context.open.clone();
            let restore = self.context.unarchive.clone();
            let delete = self.context.delete.clone();
            let restore_id = id.clone();
            let delete_id = id.clone();
            let date = minicode_app_client::rules::time::format_date(
                session.updated_at,
                now,
                &tz,
                &*dates,
            );
            let title = session_display_title(&session.title, &session.harness).to_owned();
            let key_open = open.clone();
            let key_id = id.clone();
            sessions = sessions.list_row(
                SettingsListRow::new()
                    .child(minicode_ui::harness::harness_mark(
                        &session.harness,
                        px(14.),
                        look.text_tertiary,
                    ))
                    .child(
                        div()
                            .id(gpui::SharedString::from(format!("open-archive-{id}")))
                            .button_stop()
                            .named(gpui::Role::Button, title.clone())
                            .relative()
                            .children(minicode_ui::locator::locator(
                                cx,
                                minicode_ui::locator::Target::Press,
                                Some(format!("open-archive-{id}").into()),
                                title.clone().into(),
                            ))
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_step(PX_13)
                            .text_color(look.text)
                            .focus_visible(move |style| style.outline(px(2.), px(2.), look.accent))
                            .cursor_pointer()
                            .hover(|text| text.text_color(look.text))
                            .child(title)
                            .on_key_down(move |event: &gpui::KeyDownEvent, window, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                    if let Some(open) = &key_open {
                                        open(&key_id, window, cx);
                                    }
                                    cx.stop_propagation();
                                }
                            })
                            .on_click(move |_, window, cx| {
                                if let Some(open) = &open {
                                    open(&id, window, cx);
                                }
                            }),
                    )
                    .child(
                        div()
                            .text_step(PX_11)
                            .text_color(look.text_faint)
                            .child(date),
                    )
                    .child(
                        Button::secondary(format!("unarchive-{restore_id}"), "Unarchive")
                            .disabled(!connected)
                            .on_click(move |_, window, cx| {
                                if let Some(restore) = &restore {
                                    restore(&restore_id, window, cx);
                                }
                            }),
                    )
                    .child(
                        Button::secondary(format!("delete-archive-{delete_id}"), "Delete")
                            .danger(true)
                            .disabled(!connected)
                            .on_click(move |_, window, cx| {
                                if let Some(delete) = &delete {
                                    delete(&delete_id, window, cx);
                                }
                            }),
                    ),
            );
        }
        let weak = cx.weak_entity();
        sessions = sessions.child(
            Pagination::new(
                "archived-pages",
                self.page,
                ARCHIVED_PAGE,
                total,
                super::look(cx),
            )
            .on_page(move |page, _, cx| {
                let _ = weak.update(cx, |archives, cx| {
                    archives.page = page;
                    cx.notify();
                });
            }),
        );
        div()
            .flex()
            .flex_col()
            .gap(px(32.))
            .children(self.machines.iter().filter_map(|row| {
                super::state_text(&row.machine, row.projects.is_some(), cx).map(|state| {
                    div()
                        .text_step(PX_12)
                        .text_color(look.text_tertiary)
                        .child(format!("{}: {state}", row.name))
                })
            }))
            .child(projects)
            .child(sessions)
            .children(
                self.errors
                    .values()
                    .cloned()
                    .chain(self.action_error.clone())
                    .map(|error| super::error(error, cx)),
            )
            .when(!self.errors.is_empty(), |page| {
                page.child(
                    Button::secondary("retry-archives", "Retry")
                        .on_click(cx.listener(|page, _, _, cx| page.watch(cx))),
                )
            })
    }
}
