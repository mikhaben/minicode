use serde::Serialize;

use super::paths::trim_slash;
use super::workspace_tabs::{FilePaneTab, is_filesystem_tab};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BlockerKind {
    Editor,
    Terminal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EditorBlocker {
    pub kind: BlockerKind,
    pub path: String,
}

pub fn is_equal_or_inside(path: &str, root: &str) -> bool {
    let normalized = trim_slash(path);
    let base = trim_slash(root);
    normalized == base
        || normalized
            .strip_prefix(base)
            .is_some_and(|rest| rest.starts_with('/'))
}

pub fn collect_editor_blockers<'a>(
    paths: &[String],
    files: impl IntoIterator<Item = &'a FilePaneTab>,
) -> Vec<EditorBlocker> {
    let mut blockers: Vec<EditorBlocker> = Vec::new();
    let mut add = |path: &str, kind: BlockerKind| {
        if !blockers.iter().any(|blocker| blocker.path == path)
            && paths.iter().any(|root| is_equal_or_inside(path, root))
        {
            blockers.push(EditorBlocker {
                kind,
                path: path.to_owned(),
            });
        }
    };
    for file in files {
        if is_filesystem_tab(file) {
            add(&file.path, BlockerKind::Editor);
        }
        add(
            &file.cwd,
            if file.terminal {
                BlockerKind::Terminal
            } else {
                BlockerKind::Editor
            },
        );
    }
    blockers
}
