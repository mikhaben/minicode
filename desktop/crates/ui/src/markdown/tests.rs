use gpui::{Font, Hsla, font};
use minicode_syntax::{CodeHighlighter, CodeTheme, highlight};
use minicode_theme::{DEFAULT_APPEARANCE, MiniMode, derive_theme, minibot_tokens};

use super::{CodeLook, MarkdownLook, code_runs, shiki_color};

fn minicode() -> CodeLook {
    MarkdownLook::minicode(&derive_theme(&DEFAULT_APPEARANCE), "Mono").code
}

fn minibot() -> CodeLook {
    MarkdownLook::minibot(&minibot_tokens(MiniMode::Night)).code
}

fn mono() -> Font {
    font("Mono")
}

fn colors(look: &CodeLook, language: Option<&str>, code: &str) -> Vec<(usize, Hsla)> {
    let mut highlighter = CodeHighlighter::default();
    code_runs(look, &mut highlighter, mono(), language, code)
        .into_iter()
        .map(|run| (run.len, run.color))
        .collect()
}

fn plain() -> Hsla {
    shiki_color(CodeTheme::github_dark().plain().color)
}

#[test]
fn runs_cover_the_code_with_github_dark_colors() {
    let code = "fn main() {\n    let s = \"hi\";\n}";
    let runs = colors(&minicode(), Some("rust"), code);
    assert_eq!(runs.iter().map(|(len, _)| len).sum::<usize>(), code.len());
    let shiki: Vec<(usize, Hsla)> = CodeTheme::github_dark()
        .runs(&highlight("rust", code))
        .into_iter()
        .map(|run| (run.range.len(), shiki_color(run.style.color)))
        .collect();
    assert_eq!(runs, shiki);
    assert!(runs.iter().any(|(_, color)| *color != plain()));
}

#[test]
fn minicode_colors_a_plain_or_untagged_fence_as_javascript() {
    let code = "let total = 42 // \"done\"";
    let javascript = colors(&minicode(), Some("js"), code);
    assert!(javascript.len() > 1);
    for fence in [None, Some(""), Some("text"), Some("TXT"), Some("plaintext")] {
        assert_eq!(colors(&minicode(), fence, code), javascript, "{fence:?}");
    }
}

#[test]
fn minibot_leaves_a_plain_or_untagged_fence_plain() {
    let code = "let total = 42 // \"done\"";
    for fence in [None, Some("text")] {
        assert_eq!(
            colors(&minibot(), fence, code),
            [(code.len(), plain())],
            "{fence:?}"
        );
    }
}
