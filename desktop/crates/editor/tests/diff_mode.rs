use gpui::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, TestAppContext,
    VisualTestContext, Window, div, px,
};
use minicode_editor::diff_mode::{DiffKind, DiffMode};
use minicode_editor::element::{self, Editor, EditorLook};
use minicode_editor::{EditorModel, Selection};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};

fn original() -> String {
    (0..200).map(|line| format!("line {line}\n")).collect()
}

fn edited() -> String {
    original()
        .replace("line 20\n", "line twenty\nline 20b\n")
        .replace("line 120\nline 121\n", "")
}

struct Host {
    editor: Entity<Editor>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(500.)).h(px(400.)).child(self.editor.clone())
    }
}

fn open<'a>(text: &str, cx: &'a mut TestAppContext) -> (Entity<Editor>, &'a mut VisualTestContext) {
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    cx.update(|cx| {
        cx.set_global(theme);
        element::bind_keys(cx);
    });
    let text = text.to_owned();
    let (host, cx) = cx.add_window_view(move |_, cx| {
        let look = EditorLook::minicode(&theme, "Menlo", "Inter");
        Host {
            editor: cx.new(|cx| Editor::new(&text, None, look, cx)),
        }
    });
    let editor = host.read_with(cx, |host, _| host.editor.clone());
    settle(cx);
    (editor, cx)
}

fn settle(cx: &mut VisualTestContext) {
    for _ in 0..3 {
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
    }
    cx.run_until_parked();
}

mod editor {
    mod diff_mode {
        use super::super::*;

        #[test]
        fn an_edit_inside_a_hunk_matches_a_full_rebuild() {
            let original = original();
            let mut model = EditorModel::new(&edited());
            let mut mode = DiffMode::new(&original, DiffKind::Unstaged, &model.text());
            let at = model.text().find("twenty").expect("hunk text") + 3;
            model.set_selection(Selection::cursor(at));
            model.insert("X");
            let applied = model.take_applied();
            mode.apply(&applied, &model.text());
            let rebuilt = DiffMode::new(&original, DiffKind::Unstaged, &model.text());
            assert_eq!(mode.chunks(), rebuilt.chunks());
            assert_eq!(mode.chunks().len(), 2);
        }

        #[test]
        fn stage_is_offered_only_for_unstaged_changes() {
            let text = edited();
            assert!(DiffMode::new(&original(), DiffKind::Unstaged, &text).can_stage());
            assert!(!DiffMode::new(&original(), DiffKind::Staged, &text).can_stage());
            assert!(!DiffMode::new(&original(), DiffKind::Head, &text).can_stage());
        }

        #[gpui::test]
        fn the_navigator_counts_changes_and_steps_between_them(cx: &mut TestAppContext) {
            let (editor, cx) = open(&edited(), cx);
            editor.update(cx, |editor, cx| {
                editor.set_diff(Some((&original(), DiffKind::Unstaged)), cx)
            });
            settle(cx);
            assert!(cx.debug_bounds("editor-diff-navigator").is_some());
            let (stats, active) = editor.read_with(cx, |editor, _| {
                (editor.diff().map(DiffMode::stats), editor.active_chunk())
            });
            assert_eq!(stats, Some((2, 3)));
            assert_eq!(active, Some(0));

            editor.update_in(cx, |editor, window, cx| editor.step_chunk(1, window, cx));
            settle(cx);
            let (active, head, target) = editor.read_with(cx, |editor, _| {
                let doc = editor.doc();
                (
                    editor.active_chunk(),
                    editor.model().selection().head,
                    doc.line_start(121),
                )
            });
            assert_eq!(active, Some(1));
            assert_eq!(head, target);
        }

        #[gpui::test]
        fn removed_lines_draw_above_the_line_that_follows_them(cx: &mut TestAppContext) {
            let (editor, cx) = open(&edited(), cx);
            editor.update(cx, |editor, cx| {
                editor.set_diff(Some((&original(), DiffKind::Head)), cx);
                editor.navigate(120, 1, cx);
            });
            settle(cx);
            let (earlier, before, after) = editor.read_with(cx, |editor, _| {
                let doc = editor.doc();
                (
                    editor.caret_bounds(doc.line_start(119)),
                    editor.caret_bounds(doc.line_start(120)),
                    editor.caret_bounds(doc.line_start(121)),
                )
            });
            let row = before.expect("line 121 laid out").top()
                - earlier.expect("line 120 laid out").top();
            let gap =
                after.expect("line 122 laid out").top() - before.expect("line 121 laid out").top();
            assert!(
                (gap - row * 3.).abs() < px(1.),
                "gap {gap:?} for rows of {row:?}"
            );
        }

        fn small_original() -> String {
            (0..10).map(|line| format!("line {line}\n")).collect()
        }

        fn small_edited() -> String {
            small_original().replace("line 4\n", "line 4\nnew a\nnew b\nnew c\n")
        }

        #[gpui::test]
        fn a_selection_covering_part_of_a_hunk_stages_only_its_lines(cx: &mut TestAppContext) {
            let (editor, cx) = open(&small_edited(), cx);
            let staged: std::rc::Rc<std::cell::RefCell<Vec<String>>> = Default::default();
            let log = staged.clone();
            editor.update(cx, |editor, cx| {
                editor.set_diff(Some((&small_original(), DiffKind::Unstaged)), cx);
                editor.on_stage(move |text, _, _| log.borrow_mut().push(text));
                let start = editor.doc().line_start(6);
                let end = editor.doc().line_end(6);
                editor.update_model(cx, |model| model.set_selection(Selection::new(start, end)));
            });
            let done = editor.update_in(cx, |editor, window, cx| editor.stage_hunk(0, window, cx));
            assert!(done);
            assert_eq!(
                staged.borrow().as_slice(),
                [small_original().replace("line 4\n", "line 4\nnew b\n")]
            );
        }

        #[gpui::test]
        fn stage_is_unavailable_in_staged_mode(cx: &mut TestAppContext) {
            let (editor, cx) = open(&small_edited(), cx);
            editor.update(cx, |editor, cx| {
                editor.set_diff(Some((&small_original(), DiffKind::Staged)), cx);
                editor.on_stage(|_, _, _| {});
            });
            let done = editor.update_in(cx, |editor, window, cx| editor.stage_hunk(0, window, cx));
            assert!(!done);
        }

        #[gpui::test]
        fn revert_is_one_undo_step(cx: &mut TestAppContext) {
            let (editor, cx) = open(&small_edited(), cx);
            editor.update(cx, |editor, cx| {
                editor.set_diff(Some((&small_original(), DiffKind::Head)), cx);
                editor.update_model(cx, |model| model.set_selection(Selection::cursor(0)));
                assert!(editor.revert_hunk(0, cx));
            });
            let text = |cx: &mut VisualTestContext| {
                editor.read_with(cx, |editor, _| editor.model().text())
            };
            assert_eq!(text(cx), small_original());
            editor.update(cx, |editor, cx| {
                editor.update_model(cx, |model| model.undo())
            });
            assert_eq!(text(cx), small_edited());
            editor.update(cx, |editor, cx| {
                editor.update_model(cx, |model| model.redo())
            });
            assert_eq!(text(cx), small_original());
            let chunks = editor.read_with(cx, |editor, _| {
                editor.diff().map(|diff| diff.chunks().len())
            });
            assert_eq!(chunks, Some(0));
        }

        #[gpui::test]
        fn rail_ticks_follow_the_rendered_height_of_wrapped_lines(cx: &mut TestAppContext) {
            let long = "word ".repeat(40);
            let original: String = std::iter::once(format!("{long}\n"))
                .chain((1..20).map(|line| format!("line {line}\n")))
                .collect();
            let edited = original.replace("line 5\n", "line five\n");
            let (editor, cx) = open(&edited, cx);
            editor.update(cx, |editor, cx| {
                editor.set_diff(Some((&original, DiffKind::Head)), cx)
            });
            settle(cx);
            let (spans, total, caret, viewport, rows) = editor.read_with(cx, |editor, _| {
                let (spans, total) = editor.git_tick_spans();
                (
                    spans,
                    total,
                    editor.caret_bounds(editor.doc().line_start(5)),
                    editor.viewport(),
                    editor.visual_rows(0).len(),
                )
            });
            assert!(rows > 3, "line 1 wraps: {rows} rows");
            let removed_row = 13. * 1.6;
            let block_top =
                f32::from(caret.expect("line 6 laid out").top() - viewport.top()) - removed_row;
            let (top, _) = spans[0];
            assert!(
                (top * total - block_top).abs() < 2.,
                "tick at {} px, removed row drawn at {block_top} px",
                top * total
            );
        }
    }
}
