use minicode_protocol::git::GitChangedFile;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiffSide {
    Staged,
    Unstaged,
}

impl DiffSide {
    pub fn as_str(self) -> &'static str {
        match self {
            DiffSide::Staged => "staged",
            DiffSide::Unstaged => "unstaged",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkingTreeDiffEntry<'a> {
    pub id: String,
    pub kind: DiffSide,
    pub file: &'a GitChangedFile,
}

pub trait DiffFilePaths {
    fn path(&self) -> &str;
    fn relative(&self) -> &str;
}

impl DiffFilePaths for GitChangedFile {
    fn path(&self) -> &str {
        &self.path
    }

    fn relative(&self) -> &str {
        &self.relative
    }
}

pub fn working_tree_diff_entry_id(kind: DiffSide, relative: &str) -> String {
    format!("{}:{relative}", kind.as_str())
}

pub fn working_tree_diff_entries(
    files: &[GitChangedFile],
    scope: Option<DiffSide>,
) -> Vec<WorkingTreeDiffEntry<'_>> {
    let kinds = match scope {
        Some(kind) => vec![kind],
        None => vec![DiffSide::Staged, DiffSide::Unstaged],
    };
    kinds
        .into_iter()
        .flat_map(|kind| {
            files
                .iter()
                .filter(move |file| match kind {
                    DiffSide::Staged => file.staged,
                    DiffSide::Unstaged => file.unstaged,
                })
                .map(move |file| WorkingTreeDiffEntry {
                    id: working_tree_diff_entry_id(kind, &file.relative),
                    kind,
                    file,
                })
        })
        .collect()
}

pub fn working_tree_diff_entry_label(entry: &WorkingTreeDiffEntry) -> String {
    if !entry.file.staged || !entry.file.unstaged {
        return entry.file.relative.clone();
    }
    let side = match entry.kind {
        DiffSide::Staged => "Staged",
        DiffSide::Unstaged => "Unstaged",
    };
    format!("{} ({side})", entry.file.relative)
}

fn focuses(file: &impl DiffFilePaths, focus_path: &str) -> bool {
    file.path() == focus_path || file.relative() == focus_path
}

pub fn working_tree_diff_focus_id<'a>(
    entries: &'a [WorkingTreeDiffEntry],
    focus_path: Option<&str>,
    focus_kind: Option<DiffSide>,
) -> Option<&'a str> {
    let focus_path = focus_path.filter(|path| !path.is_empty())?;
    entries
        .iter()
        .find(|entry| {
            focus_kind.is_none_or(|kind| entry.kind == kind) && focuses(entry.file, focus_path)
        })
        .map(|entry| entry.id.as_str())
}

pub fn prioritize_working_tree_diff_entries<'a>(
    entries: &[WorkingTreeDiffEntry<'a>],
    focus_path: Option<&str>,
    focus_kind: Option<DiffSide>,
) -> Vec<WorkingTreeDiffEntry<'a>> {
    let focus_id = working_tree_diff_focus_id(entries, focus_path, focus_kind);
    let focused = entries
        .iter()
        .position(|entry| Some(entry.id.as_str()) == focus_id);
    prioritize_item(entries, focused)
}

pub fn prioritize_diff_files<T: DiffFilePaths + Clone>(
    files: &[T],
    focus_path: Option<&str>,
) -> Vec<T> {
    let focused = focus_path
        .filter(|path| !path.is_empty())
        .and_then(|path| files.iter().position(|file| focuses(file, path)));
    prioritize_item(files, focused)
}

fn prioritize_item<T: Clone>(items: &[T], focused: Option<usize>) -> Vec<T> {
    let Some(focused) = focused else {
        return items.to_vec();
    };
    std::iter::once(items[focused].clone())
        .chain(
            items
                .iter()
                .enumerate()
                .filter(|&(at, _)| at != focused)
                .map(|(_, item)| item.clone()),
        )
        .collect()
}
