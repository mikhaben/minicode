use gpui::{Context, Window};
use minicode_app_client::rules::paths::path_key;

use super::{ALL_PROJECTS, rail_sections};
use crate::workspace::Workspace;

impl Workspace {
    pub fn navigate_project(
        &mut self,
        path: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.projects.selected = path.unwrap_or(ALL_PROJECTS).to_owned();
        if !self.sessions_in_rail(cx) {
            self.layout.sessions_open = true;
            self.show_sidebar(crate::rail::Sidebar::Sessions, window, cx);
        }
        if !self.deck_shown() {
            self.show_active(window, cx);
        }
        self.save_projects(cx);
    }

    pub(in crate::workspace) fn step_project(
        &mut self,
        delta: i32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths: Vec<String> = self
            .listed_projects()
            .into_iter()
            .map(|project| project.cwd.clone())
            .collect();
        let sections = rail_sections(&paths, &self.projects.order, &self.projects.pinned);
        let ordered: Vec<String> = sections
            .pinned
            .into_iter()
            .chain(sections.projects)
            .collect();
        let current = self
            .selected_project(cx)
            .or_else(|| self.new_session_project(cx))
            .or_else(|| {
                (self.sessions_in_rail(cx) || !self.layout.rail_open)
                    .then(|| self.tree_root(cx))
                    .flatten()
            })
            .and_then(|current| {
                ordered
                    .iter()
                    .find(|path| path_key(path) == path_key(&current))
                    .cloned()
            });
        let Some(next) = minicode_app_client::rules::workspace_tabs::adjacent_item_id(
            &ordered,
            current.as_deref(),
            delta,
        )
        .map(str::to_owned) else {
            return;
        };
        if current.as_deref() == Some(next.as_str()) {
            return;
        }
        if self.layout.rail_open {
            self.select_project(&next, window, cx);
        } else {
            self.return_to_project(&next, window, cx);
        }
    }
}
