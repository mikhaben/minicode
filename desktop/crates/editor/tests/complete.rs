use minicode_editor::complete::{Apply, CompletionPopup, candidates};
use minicode_editor::structure::{StructureSnapshot, analyse};
use minicode_editor::{EditorModel, Selection};
use minicode_syntax::editor::EditorLanguage as L;

fn setup(language: Option<L>, text: &str, caret: usize) -> (EditorModel, StructureSnapshot) {
    let mut model = EditorModel::new(text);
    model.set_selection(Selection::cursor(caret));
    let snapshot = analyse(language, model.doc(), model.revision());
    (model, snapshot)
}

fn labels(language: Option<L>, text: &str, caret: usize) -> Vec<String> {
    let (model, snapshot) = setup(language, text, caret);
    candidates(&model, language, Some(&snapshot), false)
        .map(|found| found.items.into_iter().map(|item| item.label).collect())
        .unwrap_or_default()
}

#[test]
fn dictionary_prefixes_follow_the_reference_order_when_the_first_match_is_accepted() {
    let (mut model, snapshot) = setup(Some(L::Sql), "n", 1);
    let found = candidates(&model, Some(L::Sql), Some(&snapshot), false).expect("SQL dictionary");
    let _ = CompletionPopup::new(found).accept(&mut model);
    assert_eq!(model.text(), "names");
}

#[test]
fn fuzzy_queries_do_not_offer_inner_single_letters_or_gapped_pairs() {
    assert!(!labels(Some(L::Python), "i", 1).contains(&"print".to_owned()));
    assert!(!labels(Some(L::JavaScript), "rt", 2).contains(&"return".to_owned()));
}

#[test]
fn for_snippet_lands_in_field_one_and_tab_moves_to_field_two() {
    let (mut model, snapshot) = setup(Some(L::TypeScript), "for", 3);
    let found =
        candidates(&model, Some(L::TypeScript), Some(&snapshot), false).expect("candidates");
    let index = found
        .items
        .iter()
        .position(|item| item.label == "for" && matches!(item.apply, Apply::Snippet(_)))
        .expect("for snippet");
    let mut popup = CompletionPopup::new(found);
    popup.selected = index;
    let mut session = popup.accept(&mut model).expect("snippet session");
    assert_eq!(
        model.text(),
        "for (let index = 0; index < bound; index++) {\n  \n}"
    );
    assert_eq!(model.selected_text(), "index");
    assert_eq!(model.selection(), Selection::new(9, 14));
    assert!(session.next(&mut model));
    assert_eq!(model.selected_text(), "bound");
}

#[test]
fn linked_placeholders_edit_together() {
    let (mut model, snapshot) = setup(Some(L::TypeScript), "for", 3);
    let found =
        candidates(&model, Some(L::TypeScript), Some(&snapshot), false).expect("candidates");
    let index = found
        .items
        .iter()
        .position(|item| item.detail == "loop" && item.label == "for")
        .expect("for loop");
    let mut popup = CompletionPopup::new(found);
    popup.selected = index;
    let mut session = popup.accept(&mut model).expect("session");
    assert!(session.replace_selection(&mut model, "i"));
    assert_eq!(model.text(), "for (let i = 0; i < bound; i++) {\n  \n}");
    assert!(model.undo());
    assert_eq!(
        model.text(),
        "for (let index = 0; index < bound; index++) {\n  \n}"
    );
}

#[test]
fn css_property_completes_only_inside_a_declaration() {
    let inside = labels(Some(L::Css), "a { col: red }", 7);
    assert!(inside.contains(&"color".to_owned()), "{inside:?}");
    let outside = labels(Some(L::Css), "col", 3);
    assert!(!outside.contains(&"color".to_owned()), "{outside:?}");
}

#[test]
fn css_value_after_a_colon() {
    let values = labels(Some(L::Css), "a { display: fl }", 15);
    assert!(values.contains(&"flex".to_owned()), "{values:?}");
}

#[test]
fn html_tag_after_an_angle_bracket() {
    let tags = labels(Some(L::Html), "<di", 3);
    assert_eq!(tags.first().map(String::as_str), Some("div"));
}

#[test]
fn html_attribute_inside_an_open_tag() {
    let attributes = labels(Some(L::Markdown), "<div cl", 7);
    assert!(attributes.contains(&"class".to_owned()), "{attributes:?}");
}

#[test]
fn local_const_is_offered_later_in_javascript() {
    let text = "const fooBar = 1;\nfoo";
    let found = labels(Some(L::JavaScript), text, text.len());
    assert_eq!(found.first().map(String::as_str), Some("fooBar"));
}

#[test]
fn stale_snapshot_gives_keywords_only() {
    let text = "const fooBar = 1;\nfoo";
    let (mut model, snapshot) = setup(Some(L::JavaScript), text, text.len());
    model.insert("B");
    let found = candidates(&model, Some(L::JavaScript), Some(&snapshot), true)
        .map(|found| {
            found
                .items
                .into_iter()
                .map(|item| item.label)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    assert!(!found.contains(&"fooBar".to_owned()));
}

#[test]
fn nothing_inside_a_string_or_comment() {
    assert!(labels(Some(L::JavaScript), "const a = \"cons\"", 15).is_empty());
    assert!(labels(Some(L::JavaScript), "// cons", 7).is_empty());
}

#[test]
fn python_and_sql_and_rust_tables() {
    assert!(labels(Some(L::Python), "pri", 3).contains(&"print".to_owned()));
    assert!(
        labels(Some(L::Sql), "SEL", 3)
            .iter()
            .any(|l| l.eq_ignore_ascii_case("select"))
    );
    assert!(labels(Some(L::Rust), "imp", 3).contains(&"impl".to_owned()));
}

#[test]
fn popup_moves_wraps_and_pages() {
    let (model, snapshot) = setup(Some(L::Rust), "s", 1);
    let found = candidates(&model, Some(L::Rust), Some(&snapshot), false).expect("candidates");
    let len = found.items.len();
    let mut popup = CompletionPopup::new(found);
    popup.move_by(-1);
    assert_eq!(popup.selected, len - 1);
    popup.move_by(1);
    assert_eq!(popup.selected, 0);
    popup.page(1, 100);
    assert_eq!(popup.selected, len - 1);
}
