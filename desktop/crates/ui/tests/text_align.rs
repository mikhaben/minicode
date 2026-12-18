use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    Context, HighlightStyle, InteractiveElement, IntoElement, ParentElement, Pixels, Render,
    Styled, StyledText, TestAppContext, TextAlign, TextLayout, VisualTestContext, Window, div, px,
    red,
};

const TEXT: &str = "alpha beta gamma delta epsilon zeta";
const WIDTH: f32 = 100.;

struct Aligned {
    align: TextAlign,
    layout: Rc<RefCell<TextLayout>>,
}

impl Render for Aligned {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let text = StyledText::new(TEXT).with_highlights([(
            0..TEXT.len(),
            HighlightStyle {
                background_color: Some(red()),
                ..HighlightStyle::default()
            },
        )]);
        *self.layout.borrow_mut() = text.layout().clone();
        let block = div()
            .debug_selector(|| "block".into())
            .w(px(WIDTH))
            .text_size(px(13.))
            .line_height(px(18.));
        match self.align {
            TextAlign::Center => block.text_center(),
            TextAlign::Right => block.text_right(),
            TextAlign::Left => block,
        }
        .child(text)
    }
}

struct FirstRow {
    end: Pixels,
    hung_end: Pixels,
}

fn first_row(layout: &TextLayout) -> FirstRow {
    let lines = layout.line_layouts();
    let line = lines.first().expect("one paragraph");
    let shaped = &line.unwrapped_layout;
    let boundary = line.wrap_boundaries.first().expect("the text wraps");
    let end = shaped.runs[boundary.run_ix].glyphs[boundary.glyph_ix]
        .position
        .x;
    let space = shaped
        .runs
        .iter()
        .flat_map(|run| &run.glyphs)
        .rev()
        .find(|glyph| glyph.position.x < end)
        .expect("the first row has glyphs");
    assert_eq!(
        TEXT[space.index..].chars().next(),
        Some(' '),
        "the first row ends in the space the wrap broke at"
    );
    FirstRow {
        end,
        hung_end: space.position.x,
    }
}

fn first_row_fill_left(cx: &mut VisualTestContext) -> f32 {
    let block = cx.debug_bounds("block").expect("block bounds");
    let (left, scale) = cx.update(|window, _| {
        let top = window
            .painted_quads()
            .into_iter()
            .filter(|quad| quad.background.as_solid() == Some(red()))
            .min_by(|a, b| a.bounds.top().partial_cmp(&b.bounds.top()).expect("finite"))
            .expect("a highlighted row");
        (top.bounds.left().0, window.scale_factor())
    });
    left / scale - f32::from(block.left())
}

fn open(align: TextAlign, cx: &mut TestAppContext) -> (FirstRow, f32) {
    let layout = Rc::new(RefCell::new(TextLayout::default()));
    let view_layout = layout.clone();
    let (_, cx) = cx.add_window_view(move |_, _| Aligned {
        align,
        layout: view_layout,
    });
    cx.run_until_parked();
    let row = first_row(&layout.borrow());
    (row, first_row_fill_left(cx))
}

mod text_align {
    use super::*;

    #[gpui::test]
    fn a_centred_wrapped_row_hangs_its_trailing_space_like_css(cx: &mut TestAppContext) {
        let (row, left) = open(TextAlign::Center, cx);
        assert!(row.hung_end < row.end);
        assert_eq!(left, (WIDTH - f32::from(row.hung_end)) / 2.);
    }

    #[gpui::test]
    fn a_right_aligned_wrapped_row_ends_its_last_word_at_the_edge(cx: &mut TestAppContext) {
        let (row, left) = open(TextAlign::Right, cx);
        assert_eq!(left + f32::from(row.hung_end), WIDTH);
    }

    #[gpui::test]
    fn a_left_aligned_row_keeps_its_origin_without_scanning_for_trailing_spaces(
        cx: &mut TestAppContext,
    ) {
        gpui::frame_stats::enable();
        gpui::frame_stats::take();
        let (_, left) = open(TextAlign::Left, cx);
        assert_eq!(left, 0.);
        let stats = gpui::frame_stats::take();
        assert!(stats.frames > 0);
        assert!(
            stats
                .counters
                .iter()
                .all(|(name, _)| *name != "text row alignment scans")
        );
    }
}
