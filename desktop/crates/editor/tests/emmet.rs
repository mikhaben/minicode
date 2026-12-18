use minicode_editor::emmet::{EmmetSyntax, try_expand_emmet};
use minicode_editor::structure::analyse;
use minicode_editor::typing::{Typing, tab};
use minicode_editor::{EditorModel, Selection};
use minicode_syntax::editor::EditorLanguage as L;

fn expand(language: Option<L>, text: &str, caret: usize) -> (bool, String, usize) {
    let mut model = EditorModel::new(text);
    model.set_selection(Selection::cursor(caret));
    let snapshot = analyse(language, model.doc(), model.revision());
    let revision = model.revision();
    let expanded = try_expand_emmet(
        &mut model,
        EmmetSyntax::for_language(language),
        snapshot.for_edit(revision),
    );
    (expanded, model.text(), model.selection().head)
}

#[test]
fn list_abbreviation_expands_to_two_items_in_html() {
    let (expanded, text, caret) = expand(Some(L::Html), "ul>li*2", 7);
    assert!(expanded);
    assert_eq!(text, "<ul>\n  <li></li>\n  <li></li>\n</ul>");
    assert_eq!(caret, 11);
}

#[test]
fn tab_inside_an_attribute_value_inserts_spaces_instead() {
    let text = "<a href=\"ul>li\"></a>";
    let mut model = EditorModel::new(text);
    model.set_selection(Selection::cursor(14));
    let snapshot = analyse(Some(L::Html), model.doc(), model.revision());
    let revision = model.revision();
    tab(
        &mut model,
        Typing {
            language: Some(L::Html),
            structure: snapshot.for_edit(revision),
        },
    );
    assert_eq!(model.text(), "<a href=\"ul>li  \"></a>");
}

#[test]
fn jsx_uses_class_name_and_components() {
    let source = "const a = <section>\n  div.box\n</section>;";
    let caret = source.find("box").map_or(0, |at| at + 3);
    let (expanded, text, _) = expand(Some(L::Tsx), source, caret);
    assert!(expanded, "{text}");
    assert_eq!(
        text,
        "const a = <section>\n  <div className=\"box\"></div>\n</section>;"
    );
    let (in_member, _, _) = expand(Some(L::Tsx), "a.b(div.box);", 11);
    assert!(!in_member);
}

#[test]
fn keyword_before_the_abbreviation_blocks_it() {
    let (expanded, _, _) = expand(Some(L::Tsx), "const div", 9);
    assert!(!expanded);
}

#[test]
fn emmet_identifier_syntax_matches_the_desktops_ascii_word_characters() {
    for source in ["div.café", "div#名字", "Componenté"] {
        let (expanded, _, _) = expand(Some(L::Tsx), source, source.len());
        assert!(!expanded, "unsupported abbreviation {source}");
    }
}

#[test]
fn emmet_separators_follow_javascript_whitespace_not_rust_unicode_whitespace() {
    for (source, expected) in [("\u{feff}div.box", true), ("\u{85}div.box", false)] {
        let (expanded, _, _) = expand(Some(L::Html), source, source.len());
        assert_eq!(expanded, expected, "{source:?}");
    }
}

#[test]
fn void_tags_self_close_and_id_class_default_to_div() {
    let (_, text, _) = expand(Some(L::Html), "img", 3);
    assert_eq!(text, "<img />");
    let (_, text, _) = expand(Some(L::Html), "#main.wide", 10);
    assert_eq!(text, "<div id=\"main\" class=\"wide\"></div>");
}

#[test]
fn markdown_expands_html() {
    let (expanded, text, _) = expand(Some(L::Markdown), "p", 1);
    assert!(expanded);
    assert_eq!(text, "<p></p>");
}

#[test]
fn unknown_tag_or_plain_language_does_not_expand() {
    assert!(!expand(Some(L::Html), "foo", 3).0);
    assert!(!expand(Some(L::Rust), "div", 3).0);
}
