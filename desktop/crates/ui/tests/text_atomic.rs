use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    Context, IntoElement, ParentElement, Render, Styled, StyledText, TestAppContext, TextGap,
    TextLayout, VisualTestContext, Window, div, px,
};

const SIZE: f32 = 10.;
const ADVANCE: f32 = 6.;
const PAD: f32 = 4.;
const STRADDLES: &str = "alpha beta gamma delta";
const STRADDLING: Range<usize> = 11..22;
const OVERFLOWS: &str = "go a1 bbbbbbb c3 now";
const OVERFLOWING: Range<usize> = 3..16;

struct Wrapped {
    text: &'static str,
    range: Range<usize>,
    atomic: bool,
    width: f32,
    layout: Rc<RefCell<TextLayout>>,
}

impl Render for Wrapped {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let gaps = vec![
            TextGap {
                at: self.range.start,
                width: px(PAD),
                opens: true,
            },
            TextGap {
                at: self.range.end,
                width: px(PAD),
                opens: false,
            },
        ];
        let atomic = if self.atomic {
            vec![self.range.clone()]
        } else {
            Vec::new()
        };
        let text = StyledText::new(self.text)
            .with_gaps(gaps)
            .with_atomic(atomic);
        *self.layout.borrow_mut() = text.layout().clone();
        div()
            .flex()
            .flex_col()
            .items_start()
            .text_size(px(SIZE))
            .child(div().w(px(self.width)).child(text))
    }
}

fn wrapped(
    text: &'static str,
    range: Range<usize>,
    atomic: bool,
    width: f32,
    cx: &mut TestAppContext,
) -> TextLayout {
    let layout = Rc::new(RefCell::new(TextLayout::default()));
    let view = layout.clone();
    let (_, cx): (_, &mut VisualTestContext) = cx.add_window_view(move |_, _| Wrapped {
        text,
        range,
        atomic,
        width,
        layout: view,
    });
    cx.run_until_parked();
    layout.borrow().clone()
}

fn rows(layout: &TextLayout) -> Vec<String> {
    layout
        .wrapped_text()
        .split('\n')
        .map(str::to_owned)
        .collect()
}

#[gpui::test]
fn an_atomic_range_that_would_straddle_a_row_starts_the_next_one_whole(cx: &mut TestAppContext) {
    let width = 18. * ADVANCE;
    let split = wrapped(STRADDLES, STRADDLING, false, width, cx);
    assert_eq!(rows(&split), ["alpha beta gamma ", "delta"]);

    let whole = wrapped(STRADDLES, STRADDLING, true, width, cx);
    assert_eq!(rows(&whole), ["alpha beta ", "gamma delta"]);
    let left = whole.bounds().left();
    let start = whole
        .position_for_index(STRADDLING.start + 1)
        .expect("a position");
    assert_eq!(
        (start.x - left, start.y - whole.bounds().top()),
        (px(PAD + ADVANCE), whole.line_height()),
        "the range's opening gap moves with it to the new row"
    );
}

#[gpui::test]
fn an_atomic_range_longer_than_a_row_breaks_only_inside_itself_between_its_words(
    cx: &mut TestAppContext,
) {
    let layout = wrapped(OVERFLOWS, OVERFLOWING, true, 10. * ADVANCE, cx);
    let rows = rows(&layout);
    assert_eq!(rows[0], "go ", "{rows:?}");
    let words: Vec<&str> = OVERFLOWS.split(' ').collect();
    assert!(
        rows.iter()
            .flat_map(|row| row.split_whitespace())
            .all(|word| words.contains(&word)),
        "a row broke inside a word: {rows:?}"
    );
}
