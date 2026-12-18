use gpui::{
    AppContext, Context, Entity, IntoElement, Modifiers, MouseButton, ParentElement, Pixels, Point,
    Render, Styled, TestAppContext, VisualTestContext, Window, div, point, px,
};
use minicode_editor::element::{self, Editor, EditorLook};
use minicode_editor::{FileRange, Selection};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use std::cell::RefCell;
use std::rc::Rc;

const WIDTH: f32 = 420.;
const HEIGHT: f32 = 300.;

struct Host {
    editor: Entity<Editor>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(WIDTH)).h(px(HEIGHT)).child(self.editor.clone())
    }
}

fn open<'a>(text: &str, cx: &'a mut TestAppContext) -> (Entity<Editor>, &'a mut VisualTestContext) {
    open_in(text, None, cx)
}

fn open_in<'a>(
    text: &str,
    language: Option<minicode_syntax::editor::EditorLanguage>,
    cx: &'a mut TestAppContext,
) -> (Entity<Editor>, &'a mut VisualTestContext) {
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    cx.update(|cx| {
        cx.set_global(theme);
        cx.set_reduce_motion(true);
        element::bind_keys_with(cx, &element::SearchKeys::default());
        minicode_ui::field::bind_keys(cx);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
    });
    let text = text.to_owned();
    let (host, cx) = cx.add_window_view(move |_, cx| {
        let look = EditorLook::minicode(&theme, "Menlo", "Inter");
        Host {
            editor: cx.new(|cx| Editor::new(&text, language, look, cx)),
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

fn focus(editor: &Entity<Editor>, cx: &mut VisualTestContext) {
    editor.update_in(cx, |editor, window, cx| {
        window.focus(&gpui::Focusable::focus_handle(editor, cx), cx)
    });
}

fn select(editor: &Entity<Editor>, anchor: usize, head: usize, cx: &mut VisualTestContext) {
    editor.update(cx, |editor, cx| {
        editor.update_model(cx, |model| {
            model.set_selection(Selection::new(anchor, head))
        })
    });
    settle(cx);
}

fn selection(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> std::ops::Range<usize> {
    editor.read_with(cx, |editor, _| editor.model().selection().range())
}

fn inside(editor: &Entity<Editor>, offset: usize, cx: &mut VisualTestContext) -> Point<Pixels> {
    let caret = editor
        .read_with(cx, |editor, _| editor.caret_bounds(offset))
        .expect("offset laid out");
    point(caret.left() + px(1.), caret.center().y)
}

fn drag_text(
    editor: &Entity<Editor>,
    from: usize,
    to: usize,
    modifiers: Modifiers,
    cx: &mut VisualTestContext,
) {
    let start = inside(editor, from, cx);
    let end = inside(editor, to, cx);
    cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    settle(cx);
    cx.simulate_mouse_move(end, MouseButton::Left, modifiers);
    settle(cx);
    cx.simulate_mouse_up(end, MouseButton::Left, modifiers);
    settle(cx);
}

const SYNTAX_RIGHT: &str = if cfg!(target_os = "macos") {
    "ctrl-right"
} else {
    "alt-right"
};
const SYNTAX_LEFT: &str = if cfg!(target_os = "macos") {
    "ctrl-left"
} else {
    "alt-left"
};
const SELECT_PARENT: &str = if cfg!(target_os = "macos") {
    "cmd-i"
} else {
    "ctrl-i"
};

const UNDO: &str = if cfg!(target_os = "macos") {
    "cmd-z"
} else {
    "ctrl-z"
};

fn line_start(editor: &Entity<Editor>, line: usize, cx: &mut VisualTestContext) -> usize {
    editor.read_with(cx, |editor, _| editor.doc().line_start(line))
}

mod editor {
    mod element {
        use super::super::*;

        #[gpui::test]
        fn a_wrapped_indented_line_continues_at_its_indent(cx: &mut TestAppContext) {
            let text = format!("        {}", "word ".repeat(60));
            let (editor, cx) = open(&text, cx);
            let (rows, first_word, continuation) = editor.read_with(cx, |editor, _| {
                let rows = editor.visual_rows(0);
                let first_word = editor.caret_bounds(8).expect("first word laid out");
                let continuation = rows
                    .get(1)
                    .and_then(|row| editor.caret_bounds(row.start))
                    .expect("continuation row laid out");
                (rows, first_word, continuation)
            });
            assert!(rows.len() > 1, "line wraps: {rows:?}");
            assert_eq!(continuation.left(), first_word.left());
            assert!(continuation.top() > first_word.top());
        }

        #[gpui::test]
        fn navigate_past_the_loaded_range_lands_once_the_line_loads(cx: &mut TestAppContext) {
            let (editor, cx) = open(&"short\n".repeat(10), cx);
            editor.update(cx, |editor, cx| editor.navigate(500, 3, cx));
            settle(cx);
            assert!(editor.read_with(cx, |editor, _| editor.pending_navigation().is_some()));

            let loaded: String = (0..800).map(|line| format!("line {line}\n")).collect();
            editor.update(cx, |editor, cx| {
                editor.replace_from_disk(&loaded, cx);
            });
            settle(cx);
            let target = line_start(&editor, 499, cx) + 2;
            let (head, pending, caret, viewport) = editor.read_with(cx, |editor, _| {
                let head = editor.model().selection().head;
                (
                    head,
                    editor.pending_navigation(),
                    editor.caret_bounds(head),
                    editor.viewport(),
                )
            });
            assert_eq!(head, target);
            assert_eq!(pending, None);
            let caret = caret.expect("target line is laid out");
            assert!(caret.top() >= viewport.top() && caret.bottom() <= viewport.bottom());
        }

        #[gpui::test]
        fn the_selection_menu_hides_when_its_head_scrolls_away(cx: &mut TestAppContext) {
            let text: String = (0..400)
                .map(|line| format!("let value{line} = {line};\n"))
                .collect();
            let (editor, cx) = open(&text, cx);
            let sent: Rc<RefCell<Vec<FileRange>>> = Rc::default();
            let log = sent.clone();
            editor.update(cx, |editor, cx| {
                editor.on_selection_to_chat(move |range, _, _| log.borrow_mut().push(range));
                editor.update_model(cx, |model| model.set_selection(Selection::new(4, 10)));
            });
            settle(cx);
            assert!(editor.read_with(cx, |editor, _| editor.selection_menu_visible()));
            assert!(cx.debug_bounds("editor-add-to-chat").is_some());

            editor.update(cx, |editor, cx| editor.scroll_by(px(2000.), cx));
            settle(cx);
            assert!(!editor.read_with(cx, |editor, _| editor.selection_menu_visible()));
            assert!(cx.debug_bounds("editor-add-to-chat").is_none());
        }

        #[gpui::test]
        fn the_selection_menu_pads_its_button_as_the_desktop_does(cx: &mut TestAppContext) {
            let (editor, cx) = open("let a = 1;\n", cx);
            editor.update(cx, |editor, cx| {
                editor.on_selection_to_chat(|_, _, _| {});
                editor.update_model(cx, |model| model.set_selection(Selection::new(0, 3)));
            });
            settle(cx);
            let menu = cx
                .debug_bounds("editor-selection-menu")
                .expect("the menu is drawn");
            let button = cx
                .debug_bounds("editor-add-to-chat")
                .expect("its button is drawn");
            assert_eq!(button.origin - menu.origin, point(px(4.), px(4.)));
        }

        #[gpui::test]
        fn a_seven_mib_file_opens_and_lays_out_only_the_viewport(cx: &mut TestAppContext) {
            let line = format!("{}\n", "x".repeat(63));
            let text = line.repeat(7 * 1024 * 1024 / line.len());
            let lines = text.lines().count();
            let (editor, cx) = open(&text, cx);
            let (len, layouts) =
                editor.read_with(cx, |editor, _| (editor.doc().len(), editor.layout_count()));
            assert_eq!(len, text.len());
            let line_height = 13. * 1.6;
            let visible = (HEIGHT / line_height).ceil() as usize;
            let budget = 8 * (visible + (200. / line_height).ceil() as usize);
            assert!(
                layouts <= budget,
                "{layouts} line layouts for {lines} lines; budget {budget}"
            );
        }

        #[gpui::test]
        fn the_search_panel_counts_steps_and_closes_from_the_keyboard(cx: &mut TestAppContext) {
            let (editor, cx) = open(&"foo bar\n".repeat(1200), cx);
            editor.update_in(cx, |editor, window, cx| {
                window.focus(&gpui::Focusable::focus_handle(editor, cx), cx)
            });
            cx.simulate_keystrokes("cmd-f");
            settle(cx);
            assert!(cx.debug_bounds("editor-search-panel").is_some());
            cx.simulate_input("foo");
            settle(cx);
            let (counter, selection) = editor.read_with(cx, |editor, _| {
                (editor.search_counter(), editor.model().selection().range())
            });
            assert_eq!(counter, "1 of 999+");
            assert_eq!(selection, 0..3);

            cx.simulate_keystrokes("enter");
            settle(cx);
            assert_eq!(
                editor.read_with(cx, |editor, _| editor.model().selection().range()),
                8..11
            );
            cx.simulate_keystrokes("shift-enter");
            settle(cx);
            assert_eq!(
                editor.read_with(cx, |editor, _| editor.model().selection().range()),
                0..3
            );

            cx.simulate_keystrokes("escape");
            settle(cx);
            assert!(cx.debug_bounds("editor-search-panel").is_none());
            let focused = editor.update_in(cx, |editor, window, _| editor.is_focused(window));
            assert!(focused);
        }

        #[gpui::test]
        fn typing_opens_completion_and_enter_accepts_it(cx: &mut TestAppContext) {
            let (editor, cx) = open_in(
                "",
                Some(minicode_syntax::editor::EditorLanguage::JavaScript),
                cx,
            );
            editor.update_in(cx, |editor, window, cx| {
                window.focus(&gpui::Focusable::focus_handle(editor, cx), cx)
            });
            for ch in ["c", "o", "n", "s"] {
                cx.simulate_input(ch);
            }
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(150));
            settle(cx);
            assert!(cx.debug_bounds("editor-completion-list").is_some());
            let label = editor.read_with(cx, |editor, _| {
                editor
                    .completion()
                    .and_then(|popup| popup.selected())
                    .map(|item| item.label.clone())
            });
            assert_eq!(label.as_deref(), Some("const"));

            cx.simulate_keystrokes("enter");
            settle(cx);
            assert!(cx.debug_bounds("editor-completion-list").is_none());
            assert_eq!(
                editor.read_with(cx, |editor, _| editor.model().text()),
                "const"
            );
        }

        #[gpui::test]
        fn syntax_motion_steps_over_a_whole_bracketed_group(cx: &mut TestAppContext) {
            let (editor, cx) = open_in(
                "foo(a, b) + c",
                Some(minicode_syntax::editor::EditorLanguage::JavaScript),
                cx,
            );
            focus(&editor, cx);
            select(&editor, 3, 3, cx);
            cx.simulate_keystrokes(SYNTAX_RIGHT);
            settle(cx);
            assert_eq!(selection(&editor, cx), 9..9);
            cx.simulate_keystrokes(SYNTAX_LEFT);
            settle(cx);
            assert_eq!(selection(&editor, cx), 3..3);
        }

        #[gpui::test]
        fn select_parent_syntax_widens_one_node_at_a_time(cx: &mut TestAppContext) {
            let (editor, cx) = open_in(
                "let x = foo(alpha, b);",
                Some(minicode_syntax::editor::EditorLanguage::JavaScript),
                cx,
            );
            focus(&editor, cx);
            select(&editor, 14, 14, cx);
            let mut steps = Vec::new();
            for _ in 0..3 {
                cx.simulate_keystrokes(SELECT_PARENT);
                settle(cx);
                steps.push(selection(&editor, cx));
            }
            assert_eq!(steps, [12..17, 11..21, 8..21]);
        }

        #[gpui::test]
        fn dragging_selected_text_moves_it_as_one_undo_step(cx: &mut TestAppContext) {
            let (editor, cx) = open("alpha beta gamma", cx);
            focus(&editor, cx);
            select(&editor, 0, 6, cx);
            drag_text(&editor, 2, 16, Modifiers::default(), cx);
            let (text, range) = editor.read_with(cx, |editor, _| {
                (editor.model().text(), editor.model().selection().range())
            });
            assert_eq!(text, "beta gammaalpha ");
            assert_eq!(range, 10..16);
            cx.simulate_keystrokes(UNDO);
            settle(cx);
            assert_eq!(
                editor.read_with(cx, |editor, _| editor.model().text()),
                "alpha beta gamma"
            );
        }

        #[gpui::test]
        fn dragging_with_the_copy_modifier_leaves_the_source(cx: &mut TestAppContext) {
            let (editor, cx) = open("alpha beta gamma", cx);
            focus(&editor, cx);
            select(&editor, 0, 6, cx);
            let copy = if cfg!(target_os = "macos") {
                Modifiers::alt()
            } else {
                Modifiers::control()
            };
            drag_text(&editor, 2, 16, copy, cx);
            assert_eq!(
                editor.read_with(cx, |editor, _| editor.model().text()),
                "alpha beta gammaalpha "
            );
        }

        #[gpui::test]
        fn a_click_inside_the_selection_without_moving_places_the_caret(cx: &mut TestAppContext) {
            let (editor, cx) = open("alpha beta gamma", cx);
            focus(&editor, cx);
            select(&editor, 0, 10, cx);
            let at = inside(&editor, 4, cx);
            cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::default());
            settle(cx);
            assert_eq!(selection(&editor, cx), 0..10);
            cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::default());
            settle(cx);
            assert_eq!(selection(&editor, cx), 4..4);
        }

        #[gpui::test]
        fn the_caret_blinks_every_600_ms_and_typing_shows_it_again(cx: &mut TestAppContext) {
            let (editor, cx) = open("", cx);
            focus(&editor, cx);
            cx.simulate_input("a");
            settle(cx);
            let visible = |cx: &mut VisualTestContext| {
                editor.read_with(cx, |editor, _| editor.caret_visible())
            };
            assert!(visible(cx));
            cx.executor().advance_clock(element::CARET_BLINK);
            settle(cx);
            assert!(!visible(cx));
            cx.simulate_input("b");
            settle(cx);
            assert!(visible(cx));
            cx.executor().advance_clock(element::CARET_BLINK * 2);
            settle(cx);
            assert!(visible(cx));
        }
    }
}
