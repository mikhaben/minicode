use minicode_editor::highlight::{color, map_runs, runs, visible};
use minicode_syntax::editor::{EditorCategory, EditorLanguage};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};

#[test]
fn painted_colours_equal_editor_syntax_for_each_category() {
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    let syntax = theme.editor_syntax();
    let pairs = [
        (EditorCategory::Keyword, syntax.keyword),
        (EditorCategory::Heading, syntax.heading),
        (EditorCategory::Callable, syntax.callable),
        (EditorCategory::String, syntax.string),
        (EditorCategory::Type, syntax.type_),
        (EditorCategory::Number, syntax.number),
        (EditorCategory::Comment, syntax.comment),
        (EditorCategory::Property, syntax.property),
        (EditorCategory::Meta, syntax.meta),
        (EditorCategory::Invalid, syntax.invalid),
    ];
    for (category, expected) in pairs {
        assert_eq!(color(category, &syntax), expected, "{category:?}");
    }
}

#[test]
fn runs_come_from_the_shared_token_map() {
    let text = "const a = \"x\";";
    let found = runs(Some(EditorLanguage::TypeScript), text);
    assert_eq!(
        found,
        minicode_syntax::editor::categories(EditorLanguage::TypeScript, text)
    );
    assert!(
        found
            .iter()
            .any(|(_, category)| *category == EditorCategory::Keyword)
    );
    assert!(runs(None, text).is_empty());
}

#[test]
fn runs_shift_after_an_edit_and_drop_inside_it() {
    let mut found = vec![
        (0..5, EditorCategory::Keyword),
        (10..12, EditorCategory::String),
        (20..22, EditorCategory::Number),
    ];
    map_runs(&mut found, 9..13, 1);
    assert_eq!(
        found,
        vec![
            (0..5, EditorCategory::Keyword),
            (17..19, EditorCategory::Number)
        ]
    );
    assert_eq!(visible(&found, 6..18), &[(17..19, EditorCategory::Number)]);
}
