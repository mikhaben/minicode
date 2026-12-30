use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use gpui::{
    AnyElement, ClipboardItem, Context, IntoElement, ParentElement, Pixels, Styled, div,
    prelude::FluentBuilder, px,
};
use minicode_markdown::Block;
use minicode_ui::theme::theme;

use super::{COLLISION_TOP_PAD_Y, DocumentPreview, PAD_X, PAD_Y, PreviewEvent, look};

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
    pub(super) fn first_row_collides_with_pill(&self) -> bool {
        if self.document.lead() > 0 {
            return true;
        }
        let Some(first) = self.document.rows().first() else {
            return false;
        };
        let width = self.viewport_width();
        let available = if width <= 0. {
            440. - PAD_X
        } else {
            let pill_reserve = if width < 320. { 148. } else { 224. };
            width - pill_reserve - PAD_X
        };
        if available <= 0. {
            return true;
        }
        let (inlines, char_px) = match &first.block.block {
            Block::Code { .. } | Block::Table { .. } | Block::Rule => return true,
            Block::Heading { level, inlines } => {
                let char_px = match level {
                    1 => 14.,
                    2 => 11.5,
                    _ => 10.,
                };
                (inlines.as_slice(), char_px)
            }
            Block::Paragraph(inlines) => (inlines.as_slice(), 8.5),
            _ => return true,
        };
        let max_chars = (available / char_px).floor().max(0.) as usize;
        if inlines
            .iter()
            .take(max_chars + 1)
            .any(|inline| inline.image.is_some())
        {
            return true;
        }
        inlines
            .iter()
            .flat_map(|inline| inline.text.chars())
            .take_while(|&ch| ch != '\n')
            .take(max_chars + 1)
            .count()
            > max_chars
    }

    pub(super) fn render_row(&self, row: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = *theme(cx);
        let lead = self.document.lead();
        if let Some(metadata) = self.metadata().filter(|_| row < lead) {
            return div()
                .px(px(PAD_X))
                .pt(px(COLLISION_TOP_PAD_Y))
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
        let first_pad = if self.top_collision {
            COLLISION_TOP_PAD_Y
        } else {
            PAD_Y
        };
        div()
            .px(px(PAD_X))
            .pt(gap)
            .when(index == 0 && lead == 0, |block| block.pt(px(first_pad)))
            .when(last, |block| block.pb(px(PAD_Y)))
            .child(markdown)
            .into_any_element()
    }
}

#[cfg(test)]
#[path = "document_rows_tests.rs"]
mod tests;
