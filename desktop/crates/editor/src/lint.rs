use crate::buffer::Document;
use crate::structure::StructureSnapshot;
use minicode_syntax::editor::EditorLanguage as L;
use std::ops::Range;
use std::time::Duration;

pub const LINT_DELAY: Duration = Duration::from_millis(700);
pub const MAX_DIAGNOSTICS: usize = 50;
pub const MAX_LINT_CHARS: usize = 512 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub range: Range<usize>,
    pub message: String,
}

pub fn is_lintable(language: Option<L>) -> bool {
    matches!(
        language,
        Some(
            L::JavaScript
                | L::Jsx
                | L::TypeScript
                | L::Tsx
                | L::Json
                | L::Css
                | L::Html
                | L::Python
        )
    )
}

pub fn diagnostics(snapshot: &StructureSnapshot, doc: &Document) -> Vec<Diagnostic> {
    if !is_lintable(snapshot.language) || doc.len_utf16() > MAX_LINT_CHARS {
        return Vec::new();
    }
    snapshot
        .queries()
        .diagnostics()
        .iter()
        .take(MAX_DIAGNOSTICS)
        .map(|error| {
            let (mut start, mut end) = (error.range.start, error.range.end);
            if start == end {
                let line = doc.line_range(doc.line_of(start));
                if end < line.end {
                    end = doc.next_char_boundary(end);
                } else if start > line.start {
                    start = doc.prev_char_boundary(start);
                }
            }
            Diagnostic {
                range: start..end,
                message: error.message.clone(),
            }
        })
        .collect()
}

pub fn lines_with_errors(diagnostics: &[Diagnostic], doc: &Document) -> Vec<usize> {
    let mut lines: Vec<usize> = diagnostics
        .iter()
        .map(|diagnostic| doc.line_of(diagnostic.range.start))
        .collect();
    lines.dedup();
    lines
}
