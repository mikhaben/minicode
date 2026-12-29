use super::*;
use gpui::{
    Context, Entity, IntoElement, ParentElement, Render, Styled, TestAppContext, Window, div, px,
    size,
};
use minicode_app_core::testing::keyboard::tab_activate;

struct Host(Entity<DiffView>);

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .on_key_down(minicode_ui::focus::traverse)
            .child(self.0.clone())
    }
}

#[gpui::test]
fn tab_expands_collapses_files_and_reveals_each_fold_direction(cx: &mut TestAppContext) {
    cx.update(minicode_app_core::testing::init_theme);
    let diff = cx.new(|_| DiffView::new());
    let (_, cx) = cx.add_window_view(|window, _| {
        window.activate_window();
        Host(diff.clone())
    });
    cx.simulate_resize(size(px(1440.), px(900.)));
    cx.simulate_a11y_activation();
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
