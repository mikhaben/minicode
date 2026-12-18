use std::collections::HashSet;

use minicode_protocol::worktrees::WorktreeReservation;

use super::editor_preflight::is_equal_or_inside;
use super::workspace_tabs::{
    FilePaneTab, WorkspaceTab, files_in_workspace_tabs, is_filesystem_tab,
};

pub const REMOVING_MESSAGE: &str = "This worktree is being removed.";

pub fn reserved_worktree<'a>(path: &str, rows: &'a [WorktreeReservation]) -> Option<&'a str> {
    rows.iter()
        .find(|row| is_equal_or_inside(path, &row.path))
        .map(|row| row.path.as_str())
}

fn holding<'a>(file: &FilePaneTab, rows: &'a [WorktreeReservation]) -> Option<&'a str> {
    rows.iter()
        .find(|row| {
            (is_filesystem_tab(file) && is_equal_or_inside(&file.path, &row.path))
                || is_equal_or_inside(&file.cwd, &row.path)
        })
        .map(|row| row.path.as_str())
}

pub fn reserved_tab_open<'a>(
    previous: &[WorkspaceTab],
    next: &[WorkspaceTab],
    rows: &'a [WorktreeReservation],
) -> Option<&'a str> {
    let open = files_in_workspace_tabs(previous)
        .into_iter()
        .map(|file| file.id.clone())
        .collect::<HashSet<_>>();
    files_in_workspace_tabs(next)
        .into_iter()
        .filter(|file| !open.contains(&file.id))
        .find_map(|file| holding(file, rows))
}

pub fn close_reserved_files(
    tabs: &[WorkspaceTab],
    rows: &[WorktreeReservation],
    keep: impl Fn(&FilePaneTab) -> bool,
) -> Vec<WorkspaceTab> {
    tabs.iter()
        .filter_map(|tab| {
            let mut next = tab.clone();
            let mut changed = false;
            let mut content_closed = false;
            next.editor_panes.retain_mut(|pane| {
                let count = pane.files.len();
                pane.files
                    .retain(|file| keep(file) || holding(file, rows).is_none());
                if pane.files.len() == count {
                    return true;
                }
                changed = true;
                if pane.files.is_empty() {
                    content_closed |= pane.id == next.content_id;
                    return false;
                }
                if !pane.files.iter().any(|file| file.id == pane.active_file_id) {
                    pane.active_file_id = pane.files[0].id.clone();
                }
                true
            });
            if content_closed {
                return None;
            }
            if changed {
                next.focused_id = next.content_id.clone();
            }
            Some(next)
        })
        .collect()
}

#[derive(Default)]
pub struct ReservationState {
    values: Vec<(Option<String>, Vec<WorktreeReservation>)>,
    restored: HashSet<Option<String>>,
}

impl ReservationState {
    pub fn update(
        &mut self,
        machine: Option<String>,
        rows: Vec<WorktreeReservation>,
    ) -> Vec<WorktreeReservation> {
        let restored = if self.restored.insert(machine.clone()) {
            rows.clone()
        } else {
            Vec::new()
        };
        match self.values.iter_mut().find(|(key, _)| *key == machine) {
            Some((_, value)) => *value = rows,
            None => self.values.push((machine, rows)),
        }
        restored
    }

    pub fn remove(&mut self, machine: &Option<String>) {
        self.values.retain(|(key, _)| key != machine);
    }

    pub fn rows(&self) -> Vec<WorktreeReservation> {
        self.values
            .iter()
            .flat_map(|(_, rows)| rows.iter().cloned())
            .collect()
    }
}
