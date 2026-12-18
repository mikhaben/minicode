use std::collections::HashSet;

use minicode_app_client::rules::paths::trim_slash;
use minicode_app_client::rules::workspace_tabs::{
    BackendTerminal, DockSide, FilePaneTab, ProjectTerminalDock, new_editor_pane,
    new_terminal_file, same_project_path,
};
use minicode_connection::minicode_protocol::terminals::TerminalSummary;

use crate::scope::Scope;
use crate::workspace::decks::new_id;

pub fn create_dock(project_path: &str, file: FilePaneTab, side: DockSide) -> ProjectTerminalDock {
    ProjectTerminalDock {
        project_path: trim_slash(project_path).to_owned(),
        pane: new_editor_pane(new_id(), file),
        side,
        size: side.default_size(),
        open: true,
    }
}

pub fn add_terminal(dock: &ProjectTerminalDock, file: FilePaneTab) -> ProjectTerminalDock {
    let mut next = dock.clone();
    next.open = true;
    next.pane.active_file_id = file.id.clone();
    next.pane.files.push(file);
    next
}

pub fn close_terminal(dock: &ProjectTerminalDock, file_id: &str) -> Option<ProjectTerminalDock> {
    let Some(index) = dock.pane.files.iter().position(|file| file.id == file_id) else {
        return Some(dock.clone());
    };
    let mut next = dock.clone();
    next.pane.files.remove(index);
    if next.pane.files.is_empty() {
        return None;
    }
    if next.pane.active_file_id == file_id {
        next.pane.active_file_id = next.pane.files[index.min(next.pane.files.len() - 1)]
            .id
            .clone();
    }
    Some(next)
}

pub fn find_dock<'a>(
    docks: &'a [ProjectTerminalDock],
    project_path: &str,
) -> Option<&'a ProjectTerminalDock> {
    docks
        .iter()
        .find(|dock| same_project_path(&dock.project_path, project_path))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Live {
    pub env: Option<String>,
    pub binding: Option<BackendTerminal>,
    pub pending: bool,
    pub unlisted: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Restored {
    pub docks: Vec<ProjectTerminalDock>,
    pub bind: Vec<(String, BackendTerminal)>,
    pub listed: Vec<String>,
    pub forget: Vec<String>,
}

pub fn restore_terminals(
    docks: &[ProjectTerminalDock],
    list: &[TerminalSummary],
    env: Option<&str>,
    live: impl Fn(&FilePaneTab) -> Live,
) -> Restored {
    let listed = list
        .iter()
        .map(|terminal| terminal.terminal_id.as_str())
        .collect::<HashSet<_>>();
    let mut represented = HashSet::new();
    let mut restored = Restored::default();
    let mut any_pending = false;
    for dock in docks {
        let mut dropped = Vec::new();
        let mut next = dock.clone();
        for file in &mut next.pane.files {
            let state = live(file);
            any_pending |= state.pending && state.env.as_deref() == env;
            let binding = state
                .binding
                .clone()
                .or_else(|| file.backend_terminal.clone());
            let file_env = binding
                .as_ref()
                .map_or(state.env.clone(), |binding| binding.env.clone());
            if !file.terminal || file_env.as_deref() != env || state.pending {
                continue;
            }
            match binding {
                Some(binding) if listed.contains(binding.terminal_id.as_str()) => {
                    represented.insert(binding.terminal_id.clone());
                    restored.bind.push((file.id.clone(), binding.clone()));
                    restored.listed.push(file.id.clone());
                    file.backend_terminal = Some(binding);
                    file.terminal_detached = false;
                }
                Some(binding) if state.unlisted => {
                    represented.insert(binding.terminal_id);
                }
                None if !file.terminal_detached => {}
                Some(_) => {
                    restored.forget.push(file.id.clone());
                    dropped.push(file.id.clone());
                }
                None => dropped.push(file.id.clone()),
            }
        }
        let mut kept = Some(next);
        for id in dropped {
            kept = kept.and_then(|dock| close_terminal(&dock, &id));
        }
        restored.docks.extend(kept);
    }
    for terminal in list {
        if any_pending || !terminal.running || represented.contains(&terminal.terminal_id) {
            continue;
        }
        let binding = BackendTerminal {
            terminal_id: terminal.terminal_id.clone(),
            env: env.map(str::to_owned),
        };
        let cwd = Scope {
            env: env.map(str::to_owned),
        }
        .path(&terminal.cwd);
        let mut file = new_terminal_file(new_id(), &cwd, None, None);
        file.backend_terminal = Some(binding.clone());
        restored.bind.push((file.id.clone(), binding));
        match restored
            .docks
            .iter_mut()
            .find(|dock| same_project_path(&dock.project_path, &cwd))
        {
            Some(dock) => *dock = add_terminal(dock, file),
            None => restored
                .docks
                .push(create_dock(&cwd, file, DockSide::Bottom)),
        }
    }
    restored
}
