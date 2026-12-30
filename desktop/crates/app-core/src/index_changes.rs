use std::collections::{HashMap, HashSet};

use minicode_connection::minicode_protocol::git::{GitChangedFile, GitDiffIndex};

fn same_entry(before: &GitChangedFile, after: &GitChangedFile) -> bool {
    (
        before.status,
        before.additions,
        before.deletions,
        before.staged,
        before.unstaged,
    ) == (
        after.status,
        after.additions,
        after.deletions,
        after.staged,
        after.unstaged,
    )
}

pub fn changed_file_paths(previous: &GitDiffIndex, next: &GitDiffIndex) -> Vec<String> {
    let before = previous
        .files
        .iter()
        .map(|file| (file.relative.as_str(), file))
        .collect::<HashMap<_, _>>();
    let current = next
        .files
        .iter()
        .map(|file| file.relative.as_str())
        .collect::<HashSet<_>>();
    let mut paths = next
        .files
        .iter()
        .filter(|file| {
            before
                .get(file.relative.as_str())
                .is_none_or(|before| !same_entry(before, file))
        })
        .map(|file| file.path.clone())
        .collect::<Vec<_>>();
    for file in &previous.files {
        if !current.contains(file.relative.as_str()) && !paths.contains(&file.path) {
            paths.push(file.path.clone());
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_connection::minicode_protocol::git::{GitFileStatus, GitSync};

    fn file(relative: &str, additions: u64, staged: bool) -> GitChangedFile {
        GitChangedFile {
            path: format!("/p/{relative}"),
            relative: relative.into(),
            status: GitFileStatus::Modified,
            additions,
            deletions: 0,
            staged,
            unstaged: !staged,
        }
    }

    fn index(files: Vec<GitChangedFile>) -> GitDiffIndex {
        GitDiffIndex {
            branch: None,
            head: None,
            files,
            additions: 0,
            deletions: 0,
            truncated: false,
            total: 0,
            staged_total: 0,
            unstaged_total: 0,
            sync: GitSync::default(),
        }
    }

    #[test]
    fn only_files_whose_entry_changed_appeared_or_left_are_reloaded() {
        let before = index(vec![
            file("same.rs", 1, false),
            file("edited.rs", 1, false),
            file("staged.rs", 2, false),
            file("gone.rs", 1, false),
        ]);
        let after = index(vec![
            file("same.rs", 1, false),
            file("edited.rs", 3, false),
            file("staged.rs", 2, true),
            file("new.rs", 1, false),
        ]);
        assert_eq!(
            changed_file_paths(&before, &after),
            ["/p/edited.rs", "/p/staged.rs", "/p/new.rs", "/p/gone.rs"]
        );
        assert!(changed_file_paths(&after, &after).is_empty());
    }
}
