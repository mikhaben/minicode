use minicode_editor::lint::{MAX_DIAGNOSTICS, diagnostics, is_lintable};
use minicode_editor::structure::analyse;
use minicode_editor::{Document, Revision};
use minicode_syntax::editor::EditorLanguage as L;

fn lint(language: L, text: &str) -> Vec<minicode_editor::lint::Diagnostic> {
    let doc = Document::from_text(text);
    let snapshot = analyse(Some(language), &doc, Revision(1));
    diagnostics(&snapshot, &doc)
}

#[test]
fn rust_and_markdown_are_not_linted() {
    assert!(!is_lintable(Some(L::Rust)));
    assert!(!is_lintable(Some(L::Markdown)));
    assert!(lint(L::Rust, "fn main( {").is_empty());
    assert!(!lint(L::TypeScript, "function f( {").is_empty());
}

#[test]
fn a_600_kib_file_is_not_linted() {
    let text = format!("{}\nconst = ;\n", "let a = 1;\n".repeat(600 * 1024 / 11));
    assert!(text.len() > 600 * 1024 - 32);
    assert!(lint(L::JavaScript, &text).is_empty());
}

#[test]
fn sixty_errors_show_fifty() {
    let text = "let x = );\n".repeat(60);
    let found = lint(L::JavaScript, &text);
    assert_eq!(found.len(), MAX_DIAGNOSTICS);
}

#[test]
fn zero_width_error_at_the_end_widens_to_one_character() {
    let text = "{\"a\": 1";
    let found = lint(L::Json, text);
    let last = found.last().expect("a diagnostic");
    assert_eq!(last.range.len(), 1, "{found:?}");
    assert!(last.range.end <= text.len());
}

#[test]
fn messages_name_the_unexpected_token() {
    let found = lint(L::Json, "{\"a\": }");
    assert_eq!(found.len(), 1);
    assert!(
        found[0].message.starts_with("Unexpected") || found[0].message.starts_with("Expected"),
        "{found:?}"
    );
}
