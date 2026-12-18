use std::path::Path;
use std::sync::Arc;

use minicode_syntax::{
    CodeHighlighter, CodeTheme, Highlighted, MAX_CACHED_BYTES, MAX_ENTRIES, StyledRun, highlight,
    language_id, languages,
};

fn sample(id: &str) -> String {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../parity/corpus/code/{id}.sample"));
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()))
}

fn runs(highlighted: &Highlighted) -> Vec<StyledRun> {
    CodeTheme::github_dark().runs(highlighted)
}

fn prefixes(source: &str, step: usize) -> Vec<&str> {
    let mut ends: Vec<usize> = (0..source.len())
        .step_by(step)
        .filter(|end| source.is_char_boundary(*end))
        .collect();
    ends.push(source.len());
    ends.into_iter().map(|end| &source[..end]).collect()
}

#[test]
fn a_streamed_block_highlights_as_it_would_whole() {
    for id in ["rust", "markdown", "python", "typescript", "html"] {
        let source = sample(id);
        let mut highlighter = CodeHighlighter::default();
        for prefix in prefixes(&source, 37) {
            let streamed = highlighter.highlight(id, prefix);
            assert_eq!(
                runs(&streamed),
                runs(&highlight(id, prefix)),
                "{id} after {} bytes",
                prefix.len()
            );
        }
    }
}

fn clip(runs: &[StyledRun], end: usize) -> Vec<StyledRun> {
    runs.iter()
        .filter(|run| run.range.start < end)
        .map(|run| StyledRun {
            range: run.range.start..run.range.end.min(end),
            style: run.style,
        })
        .collect()
}

#[test]
fn every_language_streamed_line_by_line_continues_from_the_state_its_last_line_left() {
    let theme = CodeTheme::github_dark();
    let mut differing = Vec::new();
    for language in languages() {
        let source = sample(&language.id);
        let whole = theme.runs(&highlight(&language.id, &source));
        let mut highlighter = CodeHighlighter::default();
        for (newline, _) in source.match_indices('\n') {
            let complete = newline + 1;
            let next = source[complete..]
                .find('\n')
                .map_or(source.len(), |gap| complete + gap);
            highlighter.highlight(&language.id, &source[..complete]);
            let streamed = theme.runs(&highlighter.highlight(&language.id, &source[..next]));
            if streamed != clip(&whole, next) {
                differing.push(format!("{} after byte {complete}", language.id));
                break;
            }
        }
    }
    assert!(
        differing.is_empty(),
        "streaming differs from whole highlighting: {}",
        differing.join(", ")
    );
}

#[test]
fn a_new_language_with_the_same_text_starts_over() {
    let source = "const a = 1;\nlet b = `x`;\n";
    let mut highlighter = CodeHighlighter::default();
    highlighter.highlight("typescript", source);
    let python = highlighter.highlight("python", &format!("{source}c = 2"));
    assert_eq!(
        runs(&python),
        runs(&highlight("python", &format!("{source}c = 2")))
    );
}

#[test]
fn fence_names_resolve_like_shiki_aliases() {
    assert_eq!(language_id(" TS "), Some("typescript"));
    assert_eq!(language_id("js"), Some("javascript"));
    assert_eq!(language_id("Rust"), Some("rust"));
    assert_eq!(language_id("sh"), Some("shellscript"));
    assert_eq!(language_id("text"), None);
    assert_eq!(language_id(""), None);
}

#[test]
fn an_unknown_language_is_one_plain_run() {
    let mut highlighter = CodeHighlighter::default();
    let plain = highlighter.highlight("no-such-language", "a b\nc");
    assert_eq!(plain.language(), None);
    let theme = CodeTheme::github_dark();
    assert_eq!(
        runs(&plain),
        [StyledRun {
            range: 0..5,
            style: theme.plain()
        }]
    );
}

#[test]
fn the_cache_keeps_the_most_recent_hundred_blocks() {
    let mut highlighter = CodeHighlighter::default();
    let first = highlighter.highlight("rust", "fn first() {}");
    let second = highlighter.highlight("rust", "fn block_1() {}");
    for index in 2..MAX_ENTRIES {
        highlighter.highlight("rust", &format!("fn block_{index}() {{}}"));
    }
    assert_eq!(highlighter.cached_results(), MAX_ENTRIES);
    assert!(Arc::ptr_eq(
        &first,
        &highlighter.highlight("rust", "fn first() {}")
    ));
    highlighter.highlight("rust", "fn one_more() {}");
    assert_eq!(highlighter.cached_results(), MAX_ENTRIES);
    assert!(Arc::ptr_eq(
        &first,
        &highlighter.highlight("rust", "fn first() {}")
    ));
    assert!(!Arc::ptr_eq(
        &second,
        &highlighter.highlight("rust", "fn block_1() {}")
    ));
}

#[test]
fn the_cache_holds_at_most_its_byte_budget_and_skips_a_larger_block() {
    let mut highlighter = CodeHighlighter::default();
    let block = "x".repeat(MAX_CACHED_BYTES / 3);
    for index in 0..4 {
        highlighter.highlight("text", &format!("{index}{block}"));
    }
    assert_eq!(highlighter.cached_results(), 2);
    assert!(highlighter.cached_bytes() <= MAX_CACHED_BYTES);
    let huge = "y".repeat(MAX_CACHED_BYTES + 1);
    let delivered = highlighter.highlight("text", &huge);
    assert_eq!(delivered.len(), huge.len());
    assert_eq!(highlighter.cached_results(), 2);
}

#[test]
fn a_line_longer_than_eight_kibibytes_is_still_highlighted() {
    let line = format!("let s = \"{}\"; let n = 1;", "a".repeat(9 * 1024));
    let theme = CodeTheme::github_dark();
    let styled = runs(&highlight("rust", &line));
    assert!(
        styled.len() > 3,
        "a long line came back as {} runs",
        styled.len()
    );
    assert!(styled.iter().any(|run| run.style != theme.plain()));
}
