use gpui::Hsla;
use minicode_syntax::editor::{EditorCategory, EditorLanguage, categories};
use minicode_theme::EditorSyntax;
use std::ops::Range;

pub type Runs = Vec<(Range<usize>, EditorCategory)>;

pub fn runs(language: Option<EditorLanguage>, text: &str) -> Runs {
    language.map_or_else(Vec::new, |language| categories(language, text))
}

pub fn color(category: EditorCategory, syntax: &EditorSyntax) -> Hsla {
    match category {
        EditorCategory::Keyword => syntax.keyword,
        EditorCategory::Heading => syntax.heading,
        EditorCategory::Callable => syntax.callable,
        EditorCategory::String => syntax.string,
        EditorCategory::Type => syntax.type_,
        EditorCategory::Number => syntax.number,
        EditorCategory::Comment => syntax.comment,
        EditorCategory::Property => syntax.property,
        EditorCategory::Meta => syntax.meta,
        EditorCategory::Invalid => syntax.invalid,
    }
}

pub fn underlined(category: EditorCategory) -> bool {
    category == EditorCategory::Invalid
}

pub fn map_runs(runs: &mut Runs, edit: Range<usize>, inserted: usize) {
    let removed = edit.end - edit.start;
    runs.retain_mut(|(range, _)| {
        if range.end <= edit.start {
            return true;
        }
        if range.start >= edit.end {
            *range = range.start - removed + inserted..range.end - removed + inserted;
            return true;
        }
        false
    });
}

pub fn visible(runs: &Runs, window: Range<usize>) -> &[(Range<usize>, EditorCategory)] {
    let start = runs.partition_point(|(range, _)| range.end <= window.start);
    let end = runs.partition_point(|(range, _)| range.start < window.end);
    &runs[start..end.max(start)]
}
