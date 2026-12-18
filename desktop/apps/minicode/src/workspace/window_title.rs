use gpui::{Context, Window};
use minicode_app_client::rules::paths::project_name;
use minicode_app_client::rules::workspace_tabs::{FilePaneTab, WorkspaceTab};

use super::Workspace;
use super::title_tabs::file_label;

pub const APP_TITLE: &str = "Minicode";

fn first_file(tab: &WorkspaceTab) -> Option<&FilePaneTab> {
    let focused = tab
        .editor_panes
        .iter()
        .filter(|pane| pane.id == tab.focused_id);
    let others = tab
        .editor_panes
        .iter()
        .filter(|pane| pane.id != tab.focused_id);
    focused.chain(others).find_map(|pane| {
        pane.files
            .iter()
            .find(|file| file.id == pane.active_file_id)
    })
}

pub fn system_title(
    tab: Option<&WorkspaceTab>,
    session_cwd: Option<&str>,
    project_cwd: Option<&str>,
) -> String {
    let active = tab.map(|tab| match first_file(tab) {
        Some(file) => {
            let label = file_label(file);
            label.rsplit('/').next().unwrap_or(&label).to_owned()
        }
        None => project_name(session_cwd.unwrap_or("~")).to_owned(),
    });
    let project = project_cwd.map(project_name).unwrap_or_default();
    match active {
        Some(active) if !project.is_empty() && active != project => {
            format!("{active} — {project} — {APP_TITLE}")
        }
        _ if !project.is_empty() => format!("{project} — {APP_TITLE}"),
        _ => APP_TITLE.to_owned(),
    }
}

impl Workspace {
    pub(super) fn sync_window_title(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self.decks.active();
        let session_cwd = tab
            .and_then(|tab| self.sessions.rows().find(|row| row.id == tab.content_id))
            .map(|row| row.cwd.clone())
            .or_else(|| {
                tab.and_then(minicode_app_client::rules::workspace_tabs::focused_file_tab)
                    .map(|file| file.project_cwd.clone().unwrap_or_else(|| file.cwd.clone()))
            });
        let title = system_title(tab, session_cwd.as_deref(), self.tree_root(cx).as_deref());
        if self.window_title != title {
            window.set_window_title(&title);
            self.window_title = title;
        }
    }
}

#[cfg(test)]
mod tests {
    use minicode_app_client::rules::workspace_tabs::{
        new_editor_workspace_tab, new_file_tab, new_tab,
    };

    use super::*;

    #[test]
    fn the_window_title_names_the_open_file_and_project_like_react() {
        let file = new_file_tab(
            "f".into(),
            "/work/app/src/main.rs",
            "/work/app",
            false,
            None,
            None,
        );
        let tab = new_editor_workspace_tab("t".into(), "p".into(), file);
        assert_eq!(
            system_title(Some(&tab), None, Some("/work/app")),
            "main.rs — app — Minicode"
        );
        let session = new_tab("s".into(), "session");
        assert_eq!(
            system_title(Some(&session), Some("/work/app"), Some("/work/app")),
            "app — Minicode",
            "a conversation of the window's project names the project once"
        );
        assert_eq!(
            system_title(Some(&session), Some("/work/lib"), Some("/work/app")),
            "lib — app — Minicode"
        );
        assert_eq!(
            system_title(Some(&session), Some("/work/app"), Some("/work/app/")),
            "app — Minicode"
        );
        assert_eq!(
            system_title(None, None, Some("/work/app")),
            "app — Minicode"
        );
        assert_eq!(system_title(None, None, None), "Minicode");
    }
}
