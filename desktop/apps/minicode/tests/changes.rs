use std::collections::HashSet;

use minicode_app_client::rules::git_rules::working_tree::DiffSide;
use minicode_connection::minicode_protocol::git::{
    GitChangedFile, GitDiffIndex, GitFileStatus, GitSync,
};
use minicode_native::source_control::actions::{
    ChangesView, FileAction, Gate, GitCall, plan_all, plan_file,
};
use minicode_native::source_control::changes::{Layout, Line, change_lines};

fn file(relative: &str, status: GitFileStatus, staged: bool, unstaged: bool) -> GitChangedFile {
    GitChangedFile {
        path: format!("/repo/{relative}"),
        relative: relative.into(),
        status,
        additions: 1,
        deletions: 0,
        staged,
        unstaged,
    }
}

fn index(files: Vec<GitChangedFile>) -> GitDiffIndex {
    GitDiffIndex {
        branch: Some("feature".into()),
        head: Some("abc".into()),
        additions: 0,
        deletions: 0,
        truncated: false,
        total: files.len() as u64,
        staged_total: files.iter().filter(|file| file.staged).count() as u64,
        unstaged_total: files.iter().filter(|file| file.unstaged).count() as u64,
        files,
        sync: GitSync::default(),
    }
}

fn sections_of(lines: &[Line], wanted: usize) -> Vec<DiffSide> {
    lines
        .iter()
        .filter_map(|line| match line {
            Line::File { side, file, .. } if *file == wanted => Some(*side),
            _ => None,
        })
        .collect()
}

#[test]
fn a_file_both_staged_and_unstaged_appears_in_both_sections_in_list_and_tree() {
    let index = index(vec![
        file("src/both.ts", GitFileStatus::Modified, true, true),
        file("src/only.ts", GitFileStatus::Added, true, false),
    ]);
    let collapsed = HashSet::new();
    for view in [ChangesView::List, ChangesView::Tree] {
        let lines = change_lines(
            Some(&index),
            &Layout {
                view,
                staged_open: true,
                changes_open: true,
                collapsed: &collapsed,
            },
        );
        assert_eq!(
            sections_of(&lines, 0),
            [DiffSide::Staged, DiffSide::Unstaged],
            "{view:?}"
        );
        assert_eq!(sections_of(&lines, 1), [DiffSide::Staged], "{view:?}");
        let sections: Vec<_> = lines
            .iter()
            .filter(|line| matches!(line, Line::Section(_)))
            .collect();
        assert_eq!(sections.len(), 2, "{view:?}");
    }
}

#[test]
fn a_closed_section_keeps_its_header_and_hides_its_files() {
    let index = index(vec![file("a.ts", GitFileStatus::Modified, true, true)]);
    let collapsed = HashSet::new();
    let lines = change_lines(
        Some(&index),
        &Layout {
            view: ChangesView::List,
            staged_open: false,
            changes_open: true,
            collapsed: &collapsed,
        },
    );
    assert_eq!(
        lines,
        [
            Line::Section(DiffSide::Staged),
            Line::Section(DiffSide::Unstaged),
            Line::File {
                side: DiffSide::Unstaged,
                file: 0,
                depth: None
            },
        ]
    );
}

#[test]
fn discard_asks_first_and_names_what_it_deletes() {
    let tracked = file("src/a.ts", GitFileStatus::Modified, false, true);
    let untracked = file("notes.md", GitFileStatus::Untracked, false, true);
    let discard = plan_file(&tracked, FileAction::Discard);
    assert_eq!(discard.call, GitCall::DiscardFile("src/a.ts".into()));
    let question = discard.ask.expect("a discard asks before it runs");
    assert_eq!(
        question.message,
        "Discard changes in a.ts? This cannot be undone."
    );
    assert_eq!(question.ok, "Discard");
    let delete = plan_file(&untracked, FileAction::Discard)
        .ask
        .expect("deleting asks");
    assert_eq!(
        (delete.message.as_str(), delete.ok),
        ("Delete untracked file notes.md?", "Delete")
    );
    assert!(plan_file(&tracked, FileAction::Stage).ask.is_none());
    assert!(plan_file(&tracked, FileAction::Unstage).ask.is_none());

    let all = plan_all(
        FileAction::Discard,
        &[tracked.clone(), untracked.clone()],
        2,
    )
    .expect("two files to discard");
    assert_eq!(all.call, GitCall::DiscardAll);
    assert_eq!(
        all.ask.expect("discard all asks").message,
        "Discard all unstaged changes in 2 files? This cannot be undone."
    );
    assert_eq!(
        plan_all(FileAction::Discard, std::slice::from_ref(&untracked), 1)
            .and_then(|planned| planned.ask)
            .map(|question| question.ok),
        Some("Delete")
    );
    assert!(plan_all(FileAction::Discard, &[], 0).is_none());
    assert!(
        plan_all(FileAction::Stage, &[], 0)
            .expect("stage all")
            .ask
            .is_none()
    );
}

#[test]
fn commit_is_disabled_with_nothing_staged_unless_amending() {
    let unstaged = index(vec![file("a.ts", GitFileStatus::Modified, false, true)]);
    let staged = index(vec![file("a.ts", GitFileStatus::Modified, true, false)]);
    let gate = |index: &GitDiffIndex, amend: bool, busy: bool, message: &'static str| {
        let gate = Gate {
            index: Some(index),
            pr: None,
            busy,
            amend,
            message,
            remote: false,
        };
        gate.can_commit()
    };
    assert!(!gate(&unstaged, false, false, "Fix it"));
    assert!(gate(&unstaged, true, false, "Fix it"));
    assert!(gate(&staged, false, false, "Fix it"));
    assert!(!gate(&staged, false, false, " \n\u{feff}"));
    assert!(!gate(&staged, false, true, "Fix it"));
}
