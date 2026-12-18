use minicode_editor::structure::{
    Context, IndentHint, LocalName, NodeKind, StructureQueries, SyntaxError, TagPair, analyse,
};
use minicode_editor::typing::{
    Typing, backspace, insert_newline, paste, reindent_after_input, tab, type_char,
};
use minicode_editor::{EditorModel, Revision, Selection};
use minicode_syntax::editor::EditorLanguage as L;
use std::ops::Range;

fn at(text: &str, caret: usize) -> EditorModel {
    let mut model = EditorModel::new(text);
    model.set_selection(Selection::cursor(caret));
    model
}

fn plain(language: Option<L>) -> Typing<'static> {
    Typing {
        language,
        structure: None,
    }
}

#[test]
fn open_paren_inserts_a_pair_and_close_types_through() {
    let mut m = at("", 0);
    type_char(&mut m, '(', plain(Some(L::TypeScript)));
    assert_eq!(m.text(), "()");
    assert_eq!(m.selection(), Selection::cursor(1));
    type_char(&mut m, ')', plain(Some(L::TypeScript)));
    assert_eq!(m.text(), "()");
    assert_eq!(m.selection(), Selection::cursor(2));
}

#[test]
fn quote_after_a_word_is_not_paired() {
    let mut m = at("don", 3);
    type_char(&mut m, '\'', plain(Some(L::Markdown)));
    assert_eq!(m.text(), "don'");
}

#[test]
fn backspace_between_a_pair_deletes_both() {
    let mut m = at("[]", 1);
    backspace(&mut m, plain(Some(L::Json)));
    assert_eq!(m.text(), "");
}

#[test]
fn greater_than_after_an_open_tag_closes_it() {
    let mut m = at("<div", 4);
    let snapshot = analyse(Some(L::Html), m.doc(), m.revision());
    let revision = m.revision();
    type_char(
        &mut m,
        '>',
        Typing {
            language: Some(L::Html),
            structure: snapshot.for_edit(revision),
        },
    );
    assert_eq!(m.text(), "<div></div>");
    assert_eq!(m.selection(), Selection::cursor(5));
}

#[test]
fn greater_than_after_a_void_tag_does_not_close_it() {
    let mut m = at("<br", 3);
    type_char(&mut m, '>', plain(Some(L::Html)));
    assert_eq!(m.text(), "<br>");
}

#[test]
fn slash_after_angle_completes_the_innermost_open_tag() {
    let mut m = at("<ul><li>a<", 10);
    type_char(&mut m, '/', plain(Some(L::Html)));
    assert_eq!(m.text(), "<ul><li>a</li>");
}

#[test]
fn enter_continues_a_markdown_list_and_ends_an_empty_item() {
    let mut m = at("- item", 6);
    insert_newline(&mut m, plain(Some(L::Markdown)));
    assert_eq!(m.text(), "- item\n- ");
    insert_newline(&mut m, plain(Some(L::Markdown)));
    assert_eq!(m.text(), "- item\n");
}

#[test]
fn enter_continues_numbered_and_task_items() {
    let mut m = at("1. one", 6);
    insert_newline(&mut m, plain(Some(L::Markdown)));
    assert_eq!(m.text(), "1. one\n2. ");
    let mut m = at("- [x] done", 10);
    insert_newline(&mut m, plain(Some(L::Markdown)));
    assert_eq!(m.text(), "- [x] done\n- [ ] ");
}

#[test]
fn enter_inside_braces_explodes_and_indents() {
    let mut m = at("function f() {}", 14);
    let snapshot = analyse(Some(L::JavaScript), m.doc(), m.revision());
    let revision = m.revision();
    insert_newline(
        &mut m,
        Typing {
            language: Some(L::JavaScript),
            structure: snapshot.for_edit(revision),
        },
    );
    assert_eq!(m.text(), "function f() {\n  \n}");
    assert_eq!(m.selection(), Selection::cursor(17));
}

#[test]
fn enter_after_a_python_colon_indents() {
    let mut m = at("def f():", 8);
    let snapshot = analyse(Some(L::Python), m.doc(), m.revision());
    let revision = m.revision();
    insert_newline(
        &mut m,
        Typing {
            language: Some(L::Python),
            structure: snapshot.for_edit(revision),
        },
    );
    assert_eq!(m.text(), "def f():\n  ");
}

#[test]
fn closing_brace_dedents_its_line() {
    let mut m = at("if (a) {\n  b();\n  ", 18);
    type_char(&mut m, '}', plain(Some(L::JavaScript)));
    let snapshot = analyse(Some(L::JavaScript), m.doc(), m.revision());
    let revision = m.revision();
    let changed = reindent_after_input(
        &mut m,
        Typing {
            language: Some(L::JavaScript),
            structure: snapshot.for_edit(revision),
        },
    );
    assert!(changed);
    assert_eq!(m.text(), "if (a) {\n  b();\n}");
}

#[test]
fn stale_analysis_is_not_used_for_an_edit() {
    let mut m = at("if (a) {\n  b();\n  ", 18);
    let stale = analyse(Some(L::JavaScript), m.doc(), m.revision());
    type_char(&mut m, '}', plain(Some(L::JavaScript)));
    let revision = m.revision();
    let changed = reindent_after_input(
        &mut m,
        Typing {
            language: Some(L::JavaScript),
            structure: stale.for_edit(revision),
        },
    );
    assert!(!changed);
    assert_eq!(m.text(), "if (a) {\n  b();\n  }");
}

#[test]
fn pasting_a_url_over_a_markdown_selection_makes_a_link() {
    let mut m = at("see docs", 0);
    m.set_selection(Selection::new(4, 8));
    paste(&mut m, "https://example.com/a", plain(Some(L::Markdown)));
    assert_eq!(m.text(), "see [docs](https://example.com/a)");
}

#[test]
fn tab_without_emmet_inserts_spaces_to_the_next_stop() {
    let mut m = at("a", 1);
    tab(&mut m, plain(Some(L::Rust)));
    assert_eq!(m.text(), "a ");
}

struct Fake {
    kinds: Vec<NodeKind>,
    indent: Option<IndentHint>,
}

impl StructureQueries for Fake {
    fn diagnostics(&self) -> &[SyntaxError] {
        &[]
    }
    fn folds(&self) -> &[Range<usize>] {
        &[]
    }
    fn tag_at(&self, _offset: usize) -> Option<TagPair> {
        None
    }
    fn context_at(&self, _offset: usize) -> Context {
        Context {
            kinds: self.kinds.clone(),
        }
    }
    fn indent_at(&self, _offset: usize) -> Option<IndentHint> {
        self.indent
    }
    fn indent_at_line(&self, _line: usize) -> Option<IndentHint> {
        self.indent
    }
    fn scopes_at(&self, _offset: usize) -> Vec<LocalName> {
        Vec::new()
    }
    fn syntax_move(&self, head: usize, _forward: bool) -> usize {
        head
    }
    fn parent_syntax(&self, _range: Range<usize>) -> Option<Range<usize>> {
        None
    }
}

#[test]
fn fake_adapter_drives_emmet_and_indent_through_node_kinds_alone() {
    let blocked = Fake {
        kinds: vec![NodeKind::String],
        indent: None,
    };
    let mut m = at("ul>li", 5);
    tab(
        &mut m,
        Typing {
            language: Some(L::Html),
            structure: Some(&blocked),
        },
    );
    assert_eq!(m.text(), "ul>li ");
    let open = Fake {
        kinds: vec![NodeKind::Block],
        indent: Some(IndentHint {
            base_line: 0,
            delta: 2,
        }),
    };
    let mut m = at("ul>li", 5);
    tab(
        &mut m,
        Typing {
            language: Some(L::Html),
            structure: Some(&open),
        },
    );
    assert_eq!(m.text(), "<ul>\n  <li></li>\n</ul>");
    let mut m = at("x", 1);
    insert_newline(
        &mut m,
        Typing {
            language: Some(L::Rust),
            structure: Some(&open),
        },
    );
    assert_eq!(m.text(), "x\n    ");
    let _ = Revision(0);
}
