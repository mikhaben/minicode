use super::super::Workspace;
use crate::scope::{Scope, host_path, unscoped};
use crate::settings::remaining::context::{PageContext, Project};
use crate::settings::view::SettingsView;
use gpui::{Context, Entity};
#[cfg(test)]
#[path = "workspace_tests.rs"]
mod tests;

impl Workspace {
    pub(in crate::workspace) fn settings_diff_tab(
        &self,
        id: String,
        path: &str,
        cwd: &str,
        kind: minicode_app_client::rules::workspace_tabs::ChangeKind,
        cx: &gpui::App,
    ) -> minicode_app_client::rules::workspace_tabs::FilePaneTab {
        use minicode_app_client::rules::workspace_tabs::{new_changes_tab, new_file_tab};
        if cx
            .try_global::<crate::settings::remaining::local::Local>()
            .is_some_and(|prefs| prefs.diff_viewer == "unified")
        {
            new_changes_tab(id, cwd, Some(path), Some(kind), None)
        } else {
            new_file_tab(id, path, cwd, true, Some(kind), None)
        }
    }

    pub(in crate::workspace) fn configure_remaining(
        &self,
        view: &Entity<SettingsView>,
        select_machine: bool,
        cx: &mut Context<Self>,
    ) {
        let cwd = self.tree_root(cx);
        let project = cwd.and_then(|cwd| {
            let (env, host_cwd) = host_path(&cwd);
            let project = self.sessions.projects().iter().find(|project| {
                project.env == env && (project.cwd == cwd || project.cwd == host_cwd)
            })?;
            Some(Project {
                machine: env
                    .clone()
                    .map(minicode_connection::machines::MachineId)
                    .unwrap_or_else(minicode_connection::machines::MachineId::local),
                id: unscoped(&project.id).1,
                cwd: host_cwd,
            })
        });
        let scope = Scope {
            env: project.as_ref().and_then(|project| {
                (project.machine != minicode_connection::machines::MachineId::local())
                    .then(|| project.machine.0.clone())
            }),
        };
        let weak = cx.weak_entity();
        let deleting_scope = scope.clone();
        let delete = std::rc::Rc::new(
            move |id: &str, window: &mut gpui::Window, cx: &mut gpui::App| {
                let id = deleting_scope.id(id);
                let _ = weak.update(cx, |workspace, cx| {
                    workspace.delete_sessions(vec![id], window, cx)
                });
            },
        );
        let weak = cx.weak_entity();
        let restoring_scope = scope.clone();
        let unarchive = std::rc::Rc::new(
            move |id: &str, window: &mut gpui::Window, cx: &mut gpui::App| {
                let id = restoring_scope.id(id);
                let _ = weak.update(cx, |workspace, cx| {
                    workspace.archive_sessions(vec![id], false, window, cx)
                });
            },
        );
        let weak = cx.weak_entity();
        let open = std::rc::Rc::new(
            move |id: &str, window: &mut gpui::Window, cx: &mut gpui::App| {
                let id = scope.id(id);
                let _ = weak.update(cx, |workspace, cx| {
                    workspace.settings_view = None;
                    if let Some(row) = workspace.summary_of(&id) {
                        workspace.open_clicked(&row, window.modifiers(), window, cx);
                    }
                    cx.notify();
                });
            },
        );
        let weak = cx.weak_entity();
        let toggle = std::rc::Rc::new(move |show: bool, cx: &mut gpui::App| {
            weak.update(cx, |workspace, cx| {
                let mut filters = workspace.narrow.filters.clone();
                filters.show_archived = show;
                workspace.settings.set(
                    super::super::narrow::SESSION_FILTERS,
                    &super::super::narrow::filters_text(&filters),
                )?;
                workspace.set_session_filters(filters, cx);
                Ok(())
            })
            .map_err(|error| error.to_string())?
        });
        let context = PageContext {
            project,
            notification_looks: self
                .sessions
                .projects()
                .iter()
                .map(|project| (project.cwd.clone(), project.look.clone()))
                .collect(),
            notification_names: self
                .machine_choices_with_states(cx)
                .into_iter()
                .filter_map(|choice| choice.env.map(|env| (env, choice.name)))
                .collect(),
            notification_paths: self
                .sessions
                .projects()
                .iter()
                .filter(|project| project.listed)
                .map(|project| project.cwd.clone())
                .chain(self.tree_root(cx))
                .collect(),
            open: Some(open),
            delete: Some(delete),
            unarchive: Some(unarchive),
            show_archived: std::rc::Rc::new(std::cell::Cell::new(
                self.narrow.filters.show_archived,
            )),
            toggle_archived: Some(toggle),
        };
        view.update(cx, |view, cx| {
            view.configure_remaining(context, select_machine, cx)
        });
    }
}
