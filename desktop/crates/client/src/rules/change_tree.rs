use minicode_protocol::git::{GitChangedFile, GitFileStatus};

use crate::rules::collation::locale_compare;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChangeDir {
    pub name: String,
    pub path: String,
    pub dirs: Vec<ChangeDir>,
    pub files: Vec<GitChangedFile>,
    pub status: Option<GitFileStatus>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChangeSections {
    pub staged: ChangeDir,
    pub unstaged: ChangeDir,
}

pub fn change_sections(files: &[GitChangedFile]) -> ChangeSections {
    let side = |keep: fn(&GitChangedFile) -> bool| {
        build_change_tree(files.iter().filter(|file| keep(file)).cloned())
    };
    ChangeSections {
        staged: side(|file| file.staged),
        unstaged: side(|file| file.unstaged),
    }
}

pub fn build_change_tree(files: impl IntoIterator<Item = GitChangedFile>) -> ChangeDir {
    let mut root = ChangeDir::default();
    for file in files {
        let mut segments: Vec<&str> = file.relative.split('/').collect();
        segments.pop();
        let mut node = &mut root;
        for segment in segments {
            let path = if node.path.is_empty() {
                segment.to_owned()
            } else {
                format!("{}/{segment}", node.path)
            };
            let at = match node.dirs.iter().position(|dir| dir.path == path) {
                Some(at) => at,
                None => {
                    node.dirs.push(ChangeDir {
                        name: segment.to_owned(),
                        path,
                        ..ChangeDir::default()
                    });
                    node.dirs.len() - 1
                }
            };
            node = &mut node.dirs[at];
        }
        node.files.push(file);
    }
    sort_change_dir(&mut root);
    root
}

fn basename(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return "/";
    }
    trimmed.rsplit('/').next().unwrap_or(trimmed)
}

pub fn sort_change_dir(dir: &mut ChangeDir) -> Option<GitFileStatus> {
    dir.dirs.sort_by(|a, b| locale_compare(&a.name, &b.name));
    dir.files
        .sort_by(|a, b| locale_compare(basename(&a.relative), basename(&b.relative)));
    let mut status = None;
    let mut mixed = false;
    let mut merge = |next: Option<GitFileStatus>| match (next, status) {
        (None, _) => mixed = true,
        (Some(next), None) => status = Some(next),
        (Some(next), Some(known)) if next != known => mixed = true,
        _ => {}
    };
    for child in &mut dir.dirs {
        merge(sort_change_dir(child));
    }
    for file in &dir.files {
        merge(Some(file.status));
    }
    dir.status = if mixed { None } else { status };
    dir.status
}
