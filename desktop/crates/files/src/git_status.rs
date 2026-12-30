use std::collections::HashMap;

use minicode_app_client::rules::paths::parent_path;
use minicode_connection::minicode_protocol::git::{GitDiffIndex, GitFileStatus};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StatusMap {
    pub files: HashMap<String, GitFileStatus>,
    pub dirs: HashMap<String, GitFileStatus>,
}

fn priority(status: GitFileStatus) -> u8 {
    match status {
        GitFileStatus::Modified => 3,
        GitFileStatus::Deleted => 2,
        GitFileStatus::Added | GitFileStatus::Untracked => 1,
        GitFileStatus::Unknown => 0,
    }
}

pub fn status_maps(index: &GitDiffIndex, root: &str) -> StatusMap {
    let mut map = StatusMap::default();
    for file in &index.files {
        map.files.insert(file.path.clone(), file.status);
        let rank = priority(file.status);
        if rank == 0 {
            continue;
        }
        let mut dir = parent_path(&file.path).to_owned();
        while dir.len() > root.len() {
            let existing = map.dirs.get(&dir).map_or(0, |status| priority(*status));
            if rank <= existing {
                break;
            }
            map.dirs.insert(dir.clone(), file.status);
            dir = parent_path(&dir).to_owned();
        }
    }
    map
}
