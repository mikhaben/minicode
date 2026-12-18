use super::*;
use gpui::{
    AnyElement, App, AvailableSpace, IntoElement, ParentElement, Styled, TextGap, TextSize, div,
    img, prelude::*,
};

const INLINE_GLYPH_TEXT_GAP: Pixels = px(2.);
const COLLAPSED_GLYPH_LEAD_SIZE: Pixels = px(1.);

#[derive(Clone, Debug, PartialEq)]
pub enum ReplacementContent {
    Icon {
        glyph: crate::icon::Glyph,
        color: Hsla,
    },
    Image {
        asset: SharedString,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReplacementGlyph {
    pub range: Range<usize>,
    pub content: ReplacementContent,
    pub size: Pixels,
    pub indent: Pixels,
}

impl Field {
    pub fn set_glyphs(&mut self, glyphs: Vec<ReplacementGlyph>, cx: &mut Context<Self>) {
        if self.glyphs != glyphs {
            self.glyphs = glyphs;
            cx.notify();
        }
    }

    pub(super) fn active_glyphs(&self) -> Vec<ReplacementGlyph> {
        if self.masked {
            return Vec::new();
        }
        self.glyphs
            .iter()
            .filter(|glyph| {
                glyph.range.start < glyph.range.end
                    && glyph.range.end <= self.text.len_utf16()
                    && self
                        .text
                        .utf16_offset(self.text.byte_offset(glyph.range.start))
                        == glyph.range.start
                    && self
                        .text
                        .utf16_offset(self.text.byte_offset(glyph.range.end))
                        == glyph.range.end
            })
            .cloned()
            .collect()
    }

    pub(super) fn glyph_sizes(&self) -> Vec<TextSize> {
        self.active_glyphs()
            .iter()
            .filter_map(|glyph| {
                let end = self.text.byte_offset(glyph.range.end);
                let (last, _) = self.text.text()[..end].char_indices().next_back()?;
                let last = self.text.utf16_offset(last);
                (last > glyph.range.start).then(|| TextSize {
                    range: self.display_offset(glyph.range.start)..self.display_offset(last),
                    size: COLLAPSED_GLYPH_LEAD_SIZE,
                })
            })
            .collect()
    }

    pub(super) fn glyph_gaps(&self) -> Vec<TextGap> {
        self.active_glyphs()
            .iter()
            .filter(|glyph| glyph.indent > px(0.))
            .map(|glyph| TextGap {
                at: self.text.byte_offset(glyph.range.start),
                width: glyph.indent,
                opens: true,
            })
            .collect()
    }
}

pub(super) fn prepaint_glyphs(
    glyphs: Vec<(ReplacementGlyph, Range<usize>)>,
    lines: &[WrappedLine],
    bounds: Bounds<Pixels>,
    line_height: Pixels,
    scroll: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
        glyphs
            .into_iter()
            .map(|(glyph, source)| {
                let start = super::element::caret_in(lines, source.start, line_height);
                let end_x = super::element::span_end_x(lines, source.start, source.end);
                let left = end_x - INLINE_GLYPH_TEXT_GAP - glyph.size;
                let origin =
                    bounds.origin + point(left, start.y + (line_height - glyph.size) / 2.) - scroll;
                let content = match glyph.content {
                    ReplacementContent::Icon { glyph: icon, color } => {
                        crate::icon::Icon::new(icon, glyph.size, color).into_any_element()
                    }
                    ReplacementContent::Image { asset } => {
                        img(asset).size(glyph.size).into_any_element()
                    }
                };
                let mut element = div()
                    .debug_selector(move || format!("field-glyph-{}", glyph.range.start))
                    .size(glyph.size)
                    .child(content)
                    .into_any_element();
                element.layout_as_root(
                    size(
                        AvailableSpace::Definite(glyph.size),
                        AvailableSpace::Definite(glyph.size),
                    ),
                    window,
                    cx,
                );
                element.prepaint_at(origin, window, cx);
                element
            })
            .collect()
    })
}
