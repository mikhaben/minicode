use std::collections::HashMap;

use gpui::{App, Global};
use minicode_app_client::rules::file_preview::{
    DocumentPreviewKind, DocumentViewMode, default_document_view_mode,
};

#[derive(Default)]
struct RememberedPreviewModes {
    by_file: HashMap<String, DocumentViewMode>,
    by_kind: HashMap<DocumentPreviewKind, DocumentViewMode>,
    by_review: HashMap<String, DocumentViewMode>,
}

impl Global for RememberedPreviewModes {}

pub fn remembered_view_mode(
    path: &str,
    kind: DocumentPreviewKind,
    review: bool,
    cx: &App,
) -> DocumentViewMode {
    let remembered = cx.try_global::<RememberedPreviewModes>();
    if review {
        return remembered
            .and_then(|modes| modes.by_review.get(path).copied())
            .unwrap_or(DocumentViewMode::Source);
    }
    remembered
        .and_then(|modes| {
            modes
                .by_file
                .get(path)
                .copied()
                .or_else(|| modes.by_kind.get(&kind).copied())
        })
        .unwrap_or_else(|| default_document_view_mode(kind))
}

pub fn remember_view_mode(
    path: &str,
    kind: DocumentPreviewKind,
    review: bool,
    mode: DocumentViewMode,
    cx: &mut App,
) {
    let modes = cx.default_global::<RememberedPreviewModes>();
    if review {
        modes.by_review.insert(path.to_owned(), mode);
        return;
    }
    modes.by_file.insert(path.to_owned(), mode);
    modes.by_kind.insert(kind, mode);
}

pub fn view_mode_label(kind: DocumentPreviewKind) -> &'static str {
    match kind {
        DocumentPreviewKind::Markdown => "Markdown view",
        DocumentPreviewKind::Svg => "SVG view",
        DocumentPreviewKind::Html => "HTML view",
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    #[gpui::test]
    fn defaults_per_file_and_per_kind_memory_stay_isolated_from_reviews(cx: &mut TestAppContext) {
        cx.update(|cx| {
            assert_eq!(
                remembered_view_mode("/a.md", DocumentPreviewKind::Markdown, false, cx),
                DocumentViewMode::Preview
            );
            assert_eq!(
                remembered_view_mode("/a.svg", DocumentPreviewKind::Svg, false, cx),
                DocumentViewMode::Source
            );
            assert_eq!(
                remembered_view_mode("/a.html", DocumentPreviewKind::Html, false, cx),
                DocumentViewMode::Preview
            );

            remember_view_mode(
                "/a.html",
                DocumentPreviewKind::Html,
                false,
                DocumentViewMode::Source,
                cx,
            );
            assert_eq!(
                remembered_view_mode("/a.html", DocumentPreviewKind::Html, false, cx),
                DocumentViewMode::Source
            );
            assert_eq!(
                remembered_view_mode("/b.html", DocumentPreviewKind::Html, false, cx),
                DocumentViewMode::Source
            );
            assert_eq!(
                remembered_view_mode("/a.md", DocumentPreviewKind::Markdown, false, cx),
                DocumentViewMode::Preview
            );

            remember_view_mode(
                "/b.html",
                DocumentPreviewKind::Html,
                false,
                DocumentViewMode::Preview,
                cx,
            );
            assert_eq!(
                remembered_view_mode("/a.html", DocumentPreviewKind::Html, false, cx),
                DocumentViewMode::Source
            );
            assert_eq!(
                remembered_view_mode("/c.html", DocumentPreviewKind::Html, false, cx),
                DocumentViewMode::Preview
            );

            assert_eq!(
                remembered_view_mode("/c.html", DocumentPreviewKind::Html, true, cx),
                DocumentViewMode::Source
            );
            remember_view_mode(
                "/c.html",
                DocumentPreviewKind::Html,
                true,
                DocumentViewMode::Preview,
                cx,
            );
            assert_eq!(
                remembered_view_mode("/d.html", DocumentPreviewKind::Html, true, cx),
                DocumentViewMode::Source
            );
            remember_view_mode(
                "/c.md",
                DocumentPreviewKind::Markdown,
                true,
                DocumentViewMode::Source,
                cx,
            );
            assert_eq!(
                remembered_view_mode("/d.md", DocumentPreviewKind::Markdown, false, cx),
                DocumentViewMode::Preview
            );
        });
    }
}
