use super::*;
use crate::inbox::control_tests::{mount_shell, tab_activate};
use crate::settings::flow_tests::until;
use gpui::TestAppContext;
use minicode_connection::minicode_protocol::inbox::InboxKind;

#[gpui::test]
fn tab_expands_collapses_files_and_reveals_each_fold_direction(cx: &mut TestAppContext) {
    let (inbox, cx, fixture) = mount_shell(cx);
    crate::workspace::linked_panels::tests::isolate_surface(
        fixture.workspace(),
        inbox.clone().into(),
        cx,
    );
    let item = inbox.read_with(cx, |inbox, cx| {
        inbox
            .visible(cx)
            .into_iter()
            .find(|item| item.kind == InboxKind::Pr)
            .expect("PR")
    });
    inbox.update(cx, |inbox, cx| inbox.select(&item, cx));
    let detail = inbox.read_with(cx, |inbox, _| inbox.detail().expect("detail").clone());
    tab_activate(cx, "Tab", "Code", "enter");
    until(cx, "diff loaded", |cx| {
        detail.read(cx).pr().expect("PR").diff.data.is_some()
    });
    let diff = detail.read_with(cx, |detail, _| detail.pr().expect("PR").view.clone());
    let lines: Vec<_> = (1..=60)
        .map(|number| UnifiedLine {
            kind: UnifiedLineKind::Context,
            text: format!("line {number}"),
            old_number: Some(number),
            new_number: Some(number),
            pos: None,
        })
        .collect();
    let file = DiffFileModel {
        id: "keyboard.txt".into(),
        path: "keyboard.txt".into(),
        label: "keyboard.txt".into(),
        binary: false,
        too_large: false,
        empty_message: None,
        additions: 1,
        deletions: 0,
        blocks: Arc::new(vec![UnifiedBlock::Fold {
            id: "middle".into(),
            lines: lines.clone(),
        }]),
        lines: Arc::new(lines),
        can_stage: false,
        can_discard: false,
        can_stage_hunk: false,
    };
    diff.update(cx, |diff, cx| diff.set_files(vec![file], cx));
    tab_activate(cx, "Button", "Collapse all files", "space");
    assert!(!diff.read_with(cx, |diff, _| diff.is_open("keyboard.txt")));
    tab_activate(cx, "Button", "Expand all files", "enter");
    assert!(diff.read_with(cx, |diff, _| diff.is_open("keyboard.txt")));
    tab_activate(cx, "Button", "keyboard.txt", "space");
    assert!(!diff.read_with(cx, |diff, _| diff.is_open("keyboard.txt")));
    tab_activate(cx, "Button", "keyboard.txt", "enter");
    assert!(diff.read_with(cx, |diff, _| diff.is_open("keyboard.txt")));
    for (name, key, start, end) in [
        ("Expand unmodified lines upward", "space", 0, 20),
        ("Expand unmodified lines downward", "enter", 20, 20),
        ("Expand all unmodified lines", "space", 60, 0),
    ] {
        tab_activate(cx, "Button", name, key);
        let reveal = diff.read_with(cx, |diff, _| diff.reveals["keyboard.txt"]["middle"]);
        assert_eq!((reveal.start, reveal.end), (start, end));
    }
}
