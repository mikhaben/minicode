use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    Context, FontId, GlyphId, IntoElement, LineLayout, ParentElement, Render, SPACER_GLYPH,
    ShapedGlyph, ShapedRun, Styled, StyledText, TestAppContext, TextGap, TextLayout, Window, div,
    point, px,
};

const TEXT: &str = "run pnpm now";
const TWO_LINES: &str = "first\nrun pnpm now";
const FOUR_LINES: &str = "first\n\na longer third line\nrun pnpm now";
const PAD: f32 = 6.;

#[derive(Default)]
struct Layouts {
    plain: TextLayout,
    gapped: TextLayout,
    second_line: TextLayout,
    fourth_line: TextLayout,
}

struct Gapped(Rc<RefCell<Layouts>>);

fn gaps(start: usize, end: usize) -> Vec<TextGap> {
    [(start, true), (end, false)]
        .map(|(at, opens)| TextGap {
            at,
            width: px(PAD),
            opens,
        })
        .to_vec()
}

impl Render for Gapped {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let plain = StyledText::new(TEXT);
        let gapped = StyledText::new(TEXT).with_gaps(gaps(4, 8));
        let second_line = StyledText::new(TWO_LINES).with_gaps(gaps(10, 14));
        let fourth_start = FOUR_LINES.len() - TEXT.len();
        let fourth_line =
            StyledText::new(FOUR_LINES).with_gaps(gaps(fourth_start + 4, fourth_start + 8));
        *self.0.borrow_mut() = Layouts {
            plain: plain.layout().clone(),
            gapped: gapped.layout().clone(),
            second_line: second_line.layout().clone(),
            fourth_line: fourth_line.layout().clone(),
        };
        div()
            .flex()
            .flex_col()
            .items_start()
            .text_size(px(14.))
            .child(div().flex_none().child(plain))
            .child(div().flex_none().child(gapped))
            .child(div().flex_none().child(second_line))
            .child(div().flex_none().child(fourth_line))
    }
}

fn x(layout: &TextLayout, index: usize) -> f32 {
    f32::from(layout.position_for_index(index).expect("a position").x)
        - f32::from(layout.bounds().left())
}

fn width(layout: &TextLayout, index: usize) -> f32 {
    f32::from(
        layout
            .line_layout_for_index(index)
            .expect("a line")
            .unwrapped_layout
            .width,
    )
}

fn open(cx: &mut TestAppContext) -> Rc<RefCell<Layouts>> {
    let layouts = Rc::new(RefCell::new(Layouts::default()));
    let view = layouts.clone();
    let (_, cx) = cx.add_window_view(move |_, _| Gapped(view));
    cx.run_until_parked();
    layouts
}

#[gpui::test]
fn a_gap_opens_before_its_character_and_widens_the_line(cx: &mut TestAppContext) {
    let layouts = open(cx);
    let layouts = layouts.borrow();
    let (plain, gapped) = (&layouts.plain, &layouts.gapped);
    assert_eq!(x(gapped, 3), x(plain, 3));
    assert_eq!(x(gapped, 4), x(plain, 4) + PAD);
    assert_eq!(x(gapped, 8), x(plain, 8) + 2. * PAD);
    assert_eq!(x(gapped, 11), x(plain, 11) + 2. * PAD);
    assert_eq!(width(gapped, 0), width(plain, 0) + 2. * PAD);
}

#[gpui::test]
fn a_gap_after_a_line_break_lands_on_its_own_line(cx: &mut TestAppContext) {
    let layouts = open(cx);
    let layouts = layouts.borrow();
    let (plain, second) = (&layouts.plain, &layouts.second_line);
    let line_start = "first\n".len();
    for index in [0, 4, 8, 11] {
        let gaps_before = [4, 8].iter().filter(|at| **at <= index).count() as f32;
        assert_eq!(
            x(second, line_start + index),
            x(plain, index) + gaps_before * PAD,
            "byte {index} of the second line"
        );
    }
    assert_eq!(width(second, line_start), width(plain, 0) + 2. * PAD);
}

#[gpui::test]
fn a_gap_after_several_line_breaks_lands_on_its_own_line(cx: &mut TestAppContext) {
    let layouts = open(cx);
    let layouts = layouts.borrow();
    let (plain, fourth) = (&layouts.plain, &layouts.fourth_line);
    let line_start = FOUR_LINES.len() - TEXT.len();
    for index in [0, 4, 8, 11] {
        let gaps_before = [4, 8].iter().filter(|at| **at <= index).count() as f32;
        assert_eq!(
            x(fourth, line_start + index),
            x(plain, index) + gaps_before * PAD,
            "byte {index} of the fourth line"
        );
    }
    assert_eq!(width(fourth, line_start), width(plain, 0) + 2. * PAD);
}

fn glyph(index: usize, x: f32) -> ShapedGlyph {
    ShapedGlyph {
        id: GlyphId(index as u32),
        position: point(px(x), px(0.)),
        index,
        is_emoji: false,
    }
}

fn line(runs: Vec<Vec<ShapedGlyph>>, width: f32, len: usize) -> LineLayout {
    LineLayout {
        font_size: px(12.),
        width: px(width),
        ascent: px(9.),
        descent: px(3.),
        runs: runs
            .into_iter()
            .enumerate()
            .map(|(font, glyphs)| ShapedRun {
                font_id: FontId(font),
                glyphs,
            })
            .collect(),
        len,
    }
}

fn gap(at: usize, width: f32, opens: bool) -> TextGap {
    TextGap {
        at,
        width: px(width),
        opens,
    }
}

fn positions(line: &LineLayout) -> Vec<(usize, f32, bool)> {
    line.runs
        .iter()
        .flat_map(|run| &run.glyphs)
        .map(|glyph| {
            (
                glyph.index,
                f32::from(glyph.position.x),
                glyph.id == SPACER_GLYPH,
            )
        })
        .collect()
}

#[test]
fn repeated_openings_keep_their_source_positions_and_order() {
    let original = line(
        vec![
            (0..4)
                .map(|index| glyph(index, index as f32 * 10.))
                .collect(),
        ],
        40.,
        4,
    );
    for gaps in [
        [
            gap(1, 2., true),
            gap(1, 4., true),
            gap(2, 3., false),
            gap(4, 5., true),
        ],
        [
            gap(2, 3., false),
            gap(1, 2., true),
            gap(1, 4., true),
            gap(4, 5., true),
        ],
    ] {
        let padded = original.with_gaps(&gaps);
        assert_eq!(
            positions(&padded),
            [
                (0, 0., false),
                (1, 10., true),
                (1, 14., true),
                (1, 16., false),
                (2, 29., false),
                (3, 39., false),
            ]
        );
        assert_eq!(padded.width, px(54.));
        assert_eq!(padded.len, 4);
    }
    assert_eq!(
        positions(&original),
        [
            (0, 0., false),
            (1, 10., false),
            (2, 20., false),
            (3, 30., false)
        ]
    );
}

#[test]
fn padding_handles_nonmonotonic_glyph_indices_across_font_runs() {
    let original = line(
        vec![
            vec![glyph(3, 0.), glyph(2, 10.)],
            vec![glyph(0, 20.), glyph(1, 30.)],
        ],
        40.,
        4,
    );
    let padded = original.with_gaps(&[gap(1, 2., true), gap(3, 4., false)]);
    assert_eq!(
        positions(&padded),
        [
            (3, 4., true),
            (3, 6., false),
            (2, 12., false),
            (0, 20., false),
            (1, 32., false)
        ]
    );
    assert_eq!(padded.width, px(46.));
    assert_eq!(
        padded
            .runs
            .iter()
            .map(|run| run.font_id)
            .collect::<Vec<_>>(),
        [FontId(0), FontId(1)]
    );
}
