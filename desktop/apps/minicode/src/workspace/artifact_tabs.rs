use std::collections::{HashMap, HashSet};

use gpui::{AppContext, Context, Entity, Subscription, Window};
use minicode_app_client::rules::workspace_tabs::{
    ArtifactTabSource, files_in_workspace_tabs, new_artifact_tab,
};

use super::{Workspace, decks};
use crate::artifacts::{ArtifactEvent, ArtifactPane};

#[derive(Default)]
pub struct ArtifactTabs {
    views: HashMap<String, (Entity<ArtifactPane>, Subscription)>,
}

impl Workspace {
    pub(super) fn open_artifact(
        &mut self,
        artifact: &ArtifactTabSource,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if artifact.kind == minicode_connection::minicode_protocol::artifacts::ArtifactKind::Html {
            if let Some(machine) = self.machine_of(artifact.env.as_deref()) {
                if cfg!(target_os = "macos") {
                    if let Err(problem) =
                        crate::artifact_window::open_artifact_window(artifact, machine, cx)
                    {
                        self.report(problem);
                        cx.notify();
                    }
                } else {
                    self.open_visual_in_browser(artifact, machine, cx);
                }
            }
            return;
        }
        let Some(cwd) = self
            .open
            .as_ref()
            .and_then(|view| view.read(cx).live().value())
            .map(|host| host.session.cwd.clone())
        else {
            return;
        };
        let file = new_artifact_tab(decks::new_id(), artifact.clone(), &cwd);
        self.decks.open_file(file, false);
        self.show_active(window, cx);
    }

    pub(crate) fn open_visual_in_browser(
        &mut self,
        artifact: &ArtifactTabSource,
        machine: crate::machine::Machine,
        cx: &mut Context<Self>,
    ) {
        let opened = crate::artifact_window::open_in_browser(
            artifact,
            machine,
            self.settings.data_root(),
            cx,
        );
        cx.spawn(async move |workspace, cx| {
            if let Err(problem) = opened.await {
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.report(problem);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn sync_artifact_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = files_in_workspace_tabs(self.decks.tabs())
            .into_iter()
            .map(|file| file.id.clone())
            .collect::<HashSet<_>>();
        self.artifact_tabs.views.retain(|id, _| open.contains(id));
        let Some((id, tab_cwd, source)) = self
            .decks
            .active_file()
            .and_then(|file| Some((file.id.clone(), file.cwd.clone(), file.artifact.clone()?)))
        else {
            return;
        };
        if self.artifact_tabs.views.contains_key(&id) {
            return;
        }
        let Some(machine) = self.machine_of(source.env.as_deref()) else {
            return;
        };
        let view = cx.new(|cx| ArtifactPane::new(source.id, source.kind, machine, cx));
        let events = cx.subscribe_in(&view, window, move |workspace, _, event, window, cx| {
            let ArtifactEvent::OpenFile { path, cwd } = event;
            let cwd = artifact_file_cwd(source.env.as_deref(), cwd.as_deref(), &tab_cwd);
            workspace.open_code_path(path, cwd, window, cx);
        });
        self.artifact_tabs.views.insert(id, (view, events));
    }

    pub(super) fn artifact_view(&self) -> Option<Entity<ArtifactPane>> {
        self.decks
            .active_file()
            .and_then(|file| self.artifact_tabs.views.get(&file.id))
            .map(|(view, _)| view.clone())
    }
}

fn artifact_file_cwd(env: Option<&str>, source: Option<&str>, fallback: &str) -> String {
    let cwd = source.unwrap_or(fallback);
    if crate::scope::host_path(cwd).0.is_some() {
        cwd.to_owned()
    } else {
        crate::scope::Scope {
            env: env.map(str::to_owned),
        }
        .path(cwd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn artifact_file_links_keep_the_artifacts_machine_instead_of_opening_a_local_twin() {
        assert_eq!(
            artifact_file_cwd(Some("boreal"), Some("/work/app"), "/fallback"),
            "remote://boreal/work/app"
        );
        assert_eq!(
            artifact_file_cwd(Some("boreal"), None, "remote://boreal/fallback"),
            "remote://boreal/fallback"
        );
        assert_eq!(
            artifact_file_cwd(None, Some("/work/app"), "/fallback"),
            "/work/app"
        );
    }
}
