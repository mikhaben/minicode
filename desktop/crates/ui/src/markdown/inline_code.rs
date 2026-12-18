use std::ops::Range;

use gpui::{Bounds, Pixels, TextLayout, Window, WrappedLineLayout, fill, point, size};

use super::{GlyphMetrics, InlineCodeHeight, InlineCodeLook};

pub(super) fn paint_inline_code(
    layout: &TextLayout,
    ranges: &[Range<usize>],
    chip: &InlineCodeLook,
    code: GlyphMetrics,
    window: &mut Window,
) {
    let line_height = layout.line_height();
    let bounds = layout.bounds();
    let visible = window.content_mask().bounds;
    if !bounds.intersects(&visible) {
        return;
    }
    let mut line_top = bounds.top();
    let mut line_start = 0;
    let mut ranges = ranges.iter().peekable();
    for line in layout.line_layouts() {
        let line_end = line_start + line.len();
        if ranges.peek().is_none() {
            break;
        }
        if ranges.peek().is_some_and(|range| range.start <= line_end) {
            let glyphs = &line.unwrapped_layout;
            let mut glyphs_by_index = glyphs
                .runs
                .iter()
                .flat_map(|run| &run.glyphs)
                .filter(|glyph| glyph.id != gpui::SPACER_GLYPH)
                .peekable();
            let mut x_for_index = |index| {
                while glyphs_by_index
                    .peek()
                    .is_some_and(|glyph| glyph.index < index)
                {
                    glyphs_by_index.next();
                }
                glyphs_by_index
                    .peek()
                    .map_or(glyphs.width, |glyph| glyph.position.x)
            };
            let rows = ChipRows::new(&line, line_height, chip, code);
            while let Some(range) = ranges.next_if(|range| range.start <= line_end) {
                let start = x_for_index(range.start - line_start) - chip.pad_x;
                let end = x_for_index(range.end.min(line_end) - line_start);
                for rect in rows.rects(start..end, bounds.left(), line_top) {
                    if rect.intersects(&visible) {
                        window.paint_quad(fill(rect, chip.fill).corner_radii(chip.radius));
                    }
                }
            }
        }
        line_top += line_height * (line.wrap_boundaries.len() + 1);
        line_start = line_end + 1;
    }
}

pub(super) struct ChipRows {
    edges: Vec<Pixels>,
    ordered: bool,
    line_height: Pixels,
    top: Pixels,
    height: Pixels,
}

impl ChipRows {
    pub(super) fn new(
        line: &WrappedLineLayout,
        line_height: Pixels,
        chip: &InlineCodeLook,
        code: GlyphMetrics,
    ) -> Self {
        let glyphs = &line.unwrapped_layout;
        let edges: Vec<Pixels> = std::iter::once(Pixels::ZERO)
            .chain(line.wrap_boundaries.iter().map(|boundary| {
                glyphs.runs[boundary.run_ix].glyphs[boundary.glyph_ix]
                    .position
                    .x
            }))
            .chain(std::iter::once(glyphs.width))
            .collect();
        let baseline = (line_height - glyphs.ascent - glyphs.descent) / 2. + glyphs.ascent;
        let height = match chip.height {
            InlineCodeHeight::Box(height) => height,
            InlineCodeHeight::Glyphs { pad_y } => code.ascent + code.descent + pad_y * 2.,
        };
        Self {
            ordered: edges.is_sorted(),
            edges,
            line_height,
            top: baseline - code.ascent - (height - code.ascent - code.descent) / 2.,
            height,
        }
    }

    pub(super) fn rects(
        &self,
        x: Range<Pixels>,
        left: Pixels,
        line_top: Pixels,
    ) -> impl Iterator<Item = Bounds<Pixels>> {
        let rows = if self.ordered {
            let last = self.edges.len() - 1;
            let first = self.edges[1..].partition_point(|edge| *edge <= x.start);
            let end = self.edges[..last].partition_point(|edge| *edge < x.end);
            first..end.max(first)
        } else {
            0..self.edges.len() - 1
        };
        rows.filter_map(move |row| {
            let row_start = self.edges[row];
            let from = x.start.max(row_start);
            let to = x.end.min(self.edges[row + 1]);
            (to > from).then(|| {
                Bounds::new(
                    point(
                        left + from - row_start,
                        line_top + self.line_height * row + self.top,
                    ),
                    size(to - from, self.height),
                )
            })
        })
    }
}
