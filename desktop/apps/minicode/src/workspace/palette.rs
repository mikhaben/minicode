use gpui::{AppContext, Context, Focusable, Window};

use crate::palette::{Mode, PalettePicked, PaletteSearch, PaletteView, Picked};
use crate::scope::Scope;

use super::Workspace;

impl Workspace {
    pub(super) fn sync_palette_sessions(&mut self, cx: &mut Context<Self>) {
        let open: Vec<_> = self
            .overlays
            .read(cx)
            .layers()
            .iter()
            .filter_map(|layer| layer.clone().downcast::<PaletteView>().ok())
            .map(|palette| palette.read(cx).model().clone())
            .collect();
        if open.is_empty() {
            return;
        }
        for model in open {
            if model.read(cx).sessions.iter().eq(self.sessions.rows()) {
                continue;
            }
            let rows: Vec<_> = self.sessions.rows().cloned().collect();
            gpui::frame_stats::add("palette summaries copied", rows.len() as u32);
            model.update(cx, |model, cx| {
                model.set_sessions(rows, cx);
            });
        }
    }

    pub fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self
            .overlays
            .read(cx)
            .top()
            .and_then(|layer| layer.clone().downcast::<crate::palette::PaletteView>().ok());
        match open {
            Some(palette) => {
                palette.update(cx, |_, cx| cx.emit(crate::palette::PalettePicked::Dismiss))
            }
            None => self.open_palette(Mode::All, window, cx),
        }
    }

    pub fn open_palette(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        let env = self.tree_env(cx);
        let Some(machine) = self.machine_of(env.as_deref()) else {
            self.problems
                .push("Connect a machine before searching".into());
            cx.notify();
            return;
        };
        let scope = Scope { env };
        let scoped_cwd = self.tree_root(cx).or_else(|| {
            self.sessions
                .projects()
                .first()
                .map(|project| project.cwd.clone())
        });
        if scoped_cwd.is_none() && matches!(mode, Mode::Files | Mode::Content) {
            self.problems
                .push("Open a project before searching its files".into());
            cx.notify();
            return;
        }
        let scoped_cwd = scoped_cwd.unwrap_or_default();
        let cwd = scope
            .env
            .as_ref()
            .and_then(|env| scoped_cwd.strip_prefix(&format!("remote://{env}")))
            .unwrap_or(&scoped_cwd)
            .to_owned();
        let sessions = self.sessions.rows().cloned().collect();
        let projects = self
            .sessions
            .projects()
            .iter()
            .map(
                |project| minicode_connection::minicode_protocol::sessions::HostProject {
                    id: project.id.clone(),
                    cwd: project.cwd.clone(),
                    name: project
                        .cwd
                        .rsplit('/')
                        .next()
                        .unwrap_or(&project.cwd)
                        .into(),
                    unlisted: !project.listed,
                    ..Default::default()
                },
            )
            .collect();
        let memory_key = crate::palette::recents_key(scope.env.as_deref(), &cwd);
        let mut recents = crate::palette::recent_files(&memory_key, cx);
        for file in self.open_files(cx) {
            let raw = scope
                .env
                .as_ref()
                .and_then(|env| file.path.strip_prefix(&format!("remote://{env}")))
                .unwrap_or(&file.path);
            if !recents.iter().any(|path| path == raw) {
                recents.push(raw.to_owned());
            }
        }
        let can_fork_active = self.can_fork_active_session(cx);
        let local_machine = self.machine.clone();
        let local_name = self.local_name().into();
        let model = cx.new(|cx| {
            let mut model = PaletteSearch::new(machine, cwd.clone(), sessions, projects, cx);
            model.local_machine = local_machine;
            model.local_name = local_name;
            model.recents = std::sync::Arc::from(recents);
            model.can_fork_active = can_fork_active;
            model
        });
        let view = cx.new(|cx| PaletteView::new(model, mode, cx));
        let return_focus = window.focused(cx);
        cx.subscribe_in(&view, window, move |workspace, _, event, window, cx| {
            workspace
                .overlays
                .update(cx, |overlays, cx| overlays.dismiss_top(cx));
            if matches!(event, PalettePicked::Picked(_)) {
                workspace.settings_view = None;
                workspace.sync_jobs_preview_visibility(cx);
                cx.notify();
            }
            match event {
                PalettePicked::Dismiss => {
                    if let Some(focus) = &return_focus {
                        window.focus(focus, cx);
                    }
                }
                PalettePicked::Picked(Picked::Command(command)) => workspace.invoke(
                    &crate::shortcuts::Invoke {
                        command: command.clone(),
                    },
                    window,
                    cx,
                ),
                PalettePicked::Picked(Picked::Session { session_id, .. }) => {
                    if let Some(row) = workspace.summary_of(session_id) {
                        workspace.open_clicked(&row, window.modifiers(), window, cx);
                    } else if workspace.views.contains_key(session_id) {
                        workspace.decks.open_clicked_session(session_id);
                        workspace.show_active(window, cx);
                    } else {
                        workspace
                            .problems
                            .push("Session is no longer available on this machine".into());
                        cx.notify();
                    }
                }
                PalettePicked::Picked(Picked::Message {
                    session_id,
                    block_id,
                }) => {
                    let opened = if let Some(row) = workspace.summary_of(session_id) {
                        workspace.open_clicked(&row, window.modifiers(), window, cx);
                        true
                    } else if workspace.views.contains_key(session_id) {
                        workspace.decks.open_clicked_session(session_id);
                        workspace.show_active(window, cx);
                        true
                    } else {
                        workspace
                            .problems
                            .push("Session is no longer available on this machine".into());
                        cx.notify();
                        false
                    };
                    if opened && let Some(view) = workspace.open.clone() {
                        view.update(cx, |view, cx| view.reveal_block(block_id, cx));
                    }
                }
                PalettePicked::Picked(Picked::Automation(automation_id)) => {
                    workspace.open_automations(Some(automation_id.clone()), window, cx);
                }
                PalettePicked::Picked(Picked::Note(id)) => {
                    workspace.open_notes(window, cx);
                    if workspace.notes.open
                        && let Some(view) = &workspace.notes.view
                    {
                        view.update(cx, |notes, cx| notes.reveal_note(id.clone(), cx));
                    }
                }
                PalettePicked::Picked(Picked::Job(id)) => {
                    workspace.open_jobs(window, cx);
                    if let Some(view) = workspace.jobs_view() {
                        view.update(cx, |jobs, cx| jobs.select_job(id.clone(), cx));
                        window.focus(&view.focus_handle(cx), cx);
                    }
                }
                PalettePicked::Picked(Picked::Project(project_id)) => {
                    let path = workspace
                        .sessions
                        .projects()
                        .iter()
                        .find(|project| &project.id == project_id)
                        .map(|project| project.cwd.clone());
                    if let Some(path) = path {
                        workspace.select_project(&path, window, cx);
                    }
                }
                PalettePicked::Picked(Picked::File { path, line, column }) => {
                    crate::palette::remember_file(&memory_key, path, cx);
                    let resolved = scope.path(path);
                    let cwd = scope.path(&cwd);
                    workspace.open_explicit_file(
                        super::filesystem::ExplicitFile {
                            resolved,
                            cwd,
                            line: *line,
                            column: *column,
                            pin: false,
                        },
                        window,
                        cx,
                    );
                }
            }
        })
        .detach();
        window.focus(&view.focus_handle(cx), cx);
        self.overlays
            .update(cx, |overlays, cx| overlays.push(view.into(), cx));
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext, TestAppContext};

    #[gpui::test]
    fn picking_a_project_without_conversations_opens_a_draft_in_that_project(
        cx: &mut TestAppContext,
    ) {
        let root = tempfile::tempdir().expect("isolated palette preferences");
        let runtime = minicode_connection::runtime().expect("synthetic connection runtime");
        cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
        let (workspace, cx) = cx.add_window_view(|_, cx| {
            let machines = cx.new(|_| {
                minicode_connection::machines::Machines::new(
                    runtime.handle().clone(),
                    crate::app::client_options(),
                )
            });
            let mut workspace = super::Workspace::new(
                Some(crate::machine::Machine {
                    machines,
                    id: minicode_connection::machines::MachineId::local(),
                }),
                crate::device::DeviceSettings::load(root.path()),
                None,
                None,
                false,
                cx,
            );
            workspace.sessions.set_projects(
                None,
                vec![crate::sessions::ProjectRef {
                    id: "empty-project".into(),
                    cwd: "/synthetic/empty-project".into(),
                    listed: true,
                    look: Default::default(),
                }],
            );
            workspace
        });
        cx.run_until_parked();
        workspace.update(cx, |workspace, cx| {
            workspace.apply(super::super::Feed::Restore(Ok(None)), cx);
        });
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_palette(super::Mode::All, window, cx)
        });
        cx.simulate_input("empty-project");
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("minicode-palette-row-0").is_some(),
            "the empty project is a search result"
        );
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        let draft = workspace
            .read_with(cx, |workspace, _| workspace.new_session_draft().cloned())
            .expect("activating the empty project opens a new draft");
        assert_eq!(
            draft.read_with(cx, |draft, _| draft.cwd().to_owned()),
            "/synthetic/empty-project"
        );
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert!(cx.debug_bounds("new-session").is_some());
        assert!(cx.debug_bounds("minicode-palette-search").is_none());
    }
}
