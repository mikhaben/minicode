use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use gpui::{
    AnyElement, ClipboardItem, Context, IntoElement, ParentElement, Pixels, Styled, div,
    prelude::FluentBuilder, px,
};
use minicode_ui::theme::theme;

use super::{DocumentPreview, PAD_X, PAD_Y, PreviewEvent, look};

pub(super) fn lead(metadata: Option<&str>) -> Vec<u64> {
    metadata
        .map(|metadata| {
            let mut hasher = DefaultHasher::new();
            metadata.hash(&mut hasher);
            hasher.finish()
        })
        .into_iter()
        .collect()
}

impl DocumentPreview {
    pub(super) fn render_row(&self, row: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = *theme(cx);
        let lead = self.document.lead();
        if let Some(metadata) = self.metadata().filter(|_| row < lead) {
            return div()
                .px(px(PAD_X))
                .pt(px(PAD_Y))
                .child(self.render_properties(metadata.to_owned(), &theme, cx))
                .into_any_element();
        }
        let index = row - lead;
        let look = Rc::new(look(cx));
        let gap: Pixels = self.document.gap(index, &look);
        let last = index + 1 == self.document.rows().len();
        let opening = cx.entity().downgrade();
        let root = self.images.as_ref().map(|images| images.root().to_owned());
        let mut markdown = self
            .document
            .markdown(index, "markdown-preview-block-", look.clone())
            .on_image(self.image_renderer(&look, cx))
            .on_copy(|text, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()))
            })
            .on_code_path(move |path, _, cx| {
                let path = path.clone();
                let _ = opening.update(cx, |_, cx| cx.emit(PreviewEvent::OpenFile(path)));
            })
            .link_root(root.as_deref(), None);
        if let Some((marks, matcher, current)) = self.marks(index, &theme) {
            markdown = markdown
                .find(Some(marks))
                .find_with(matcher)
                .current_match(current);
        }
        div()
            .px(px(PAD_X))
            .pt(gap)
            .when(index == 0 && lead == 0, |block| block.pt(px(PAD_Y)))
            .when(last, |block| block.pb(px(PAD_Y)))
            .child(markdown)
            .into_any_element()
    }
}

#[cfg(test)]
#[path = "document_rows_tests.rs"]
mod tests;
