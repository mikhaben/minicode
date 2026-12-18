use gpui::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, TestAppContext,
    VisualTestContext, Window, div, px,
};
use minicode_editor::Selection;
use minicode_editor::element::{Editor, EditorLook};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};

const FILE_BYTES: usize = 7 * 1024 * 1024;
const EDITS: usize = 41;
const LAYOUTS_PER_EDIT: usize = 88;
const LINE: &str = "    const value = compute(alpha, beta, gamma); // 60 columns\n";

struct Host {
    editor: Entity<Editor>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(900.)).h(px(700.)).child(self.editor.clone())
    }
}

fn open(cx: &mut TestAppContext) -> (Entity<Editor>, &mut VisualTestContext) {
    let text = LINE.repeat(FILE_BYTES / LINE.len());
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    cx.update(|cx| cx.set_global(theme));
    let (host, cx) = cx.add_window_view(move |_, cx| {
        let look = EditorLook::minicode(&theme, "Menlo", "Inter");
        Host {
            editor: cx.new(|cx| Editor::new(&text, None, look, cx)),
        }
    });
    let editor = host.read_with(cx, |host, _| host.editor.clone());
    cx.run_until_parked();
    (editor, cx)
}

fn middle(editor: &Entity<Editor>, cx: &mut VisualTestContext) -> usize {
    editor.read_with(cx, |editor, _| {
        let doc = editor.doc();
        doc.line_start(doc.line_count() / 2)
    })
}

fn edit(editor: &Entity<Editor>, at: usize, cx: &mut VisualTestContext) {
    editor.update(cx, |editor, cx| {
        editor.update_model(cx, |model| {
            model.set_selection(Selection::cursor(at));
            model.insert("x");
        });
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

mod editor {
    mod perf {
        use super::super::*;

        #[gpui::test]
        fn an_edit_in_a_seven_mib_file_lands_where_typed_and_lays_out_only_the_viewport(
            cx: &mut TestAppContext,
        ) {
            let (editor, cx) = open(cx);
            let before = editor.read_with(cx, |editor, _| editor.doc().len());
            let at = middle(&editor, cx);
            let mut widest = 0;
            for index in 0..EDITS {
                editor.read_with(cx, |editor, _| editor.reset_layout_count());
                edit(&editor, at + index, cx);
                widest = widest.max(editor.read_with(cx, |editor, _| editor.layout_count()));
            }
            editor.read_with(cx, |editor, _| {
                let doc = editor.doc();
                assert_eq!(doc.len(), before + EDITS);
                assert_eq!(
                    doc.line_text(doc.line_of(at)),
                    format!("{}{}", "x".repeat(EDITS), LINE.trim_end_matches('\n'))
                );
                assert_eq!(editor.model().selection().head, at + EDITS);
            });
            assert!(
                widest <= LAYOUTS_PER_EDIT,
                "an edit laid out {widest} lines, over the {LAYOUTS_PER_EDIT} a 700 px viewport needs"
            );
        }
    }
}
