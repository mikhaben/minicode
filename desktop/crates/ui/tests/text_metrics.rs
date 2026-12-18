use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, Styled, StyledText,
    TestAppContext, TextLayout, TextStyle, VisualTestContext, Window, div, px, relative,
};

const PARAGRAPH: &str = "alpha beta gamma delta epsilon zeta eta theta";
const LABEL: &str = "Preview · iii";
const SIZE: f32 = 14.;
const LINE_RATIO: f32 = 1.42;
const STACKED: usize = 10;

#[derive(Default)]
struct Layouts {
    paragraph: TextLayout,
    label: TextLayout,
}

struct Metrics(Rc<RefCell<Layouts>>);

impl Render for Metrics {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let paragraph = StyledText::new(PARAGRAPH);
        let label = StyledText::new(LABEL);
        *self.0.borrow_mut() = Layouts {
            paragraph: paragraph.layout().clone(),
            label: label.layout().clone(),
        };
        div()
            .flex()
            .flex_col()
            .items_start()
            .text_size(px(SIZE))
            .line_height(relative(LINE_RATIO))
            .child(
                div()
                    .debug_selector(|| "paragraph".into())
                    .w(px(120.))
                    .child(paragraph),
            )
            .child(
                div()
                    .debug_selector(|| "label".into())
                    .flex_none()
                    .child(label),
            )
            .children((0..STACKED).map(|row| {
                div()
                    .debug_selector(move || format!("row-{row}"))
                    .child("one line")
            }))
    }
}

fn open(cx: &mut TestAppContext) -> (Rc<RefCell<Layouts>>, &mut VisualTestContext) {
    let layouts = Rc::new(RefCell::new(Layouts::default()));
    let view = layouts.clone();
    let (_, cx) = cx.add_window_view(move |_, _| Metrics(view));
    cx.run_until_parked();
    (layouts, cx)
}

fn within_half_a_device_pixel(cx: &mut VisualTestContext, actual: f32, expected: f32, what: &str) {
    let half = cx.update(|window, _| 0.5 / window.scale_factor());
    assert!(
        (actual - expected).abs() <= half,
        "{what}: {actual} is not within half a device pixel of {expected}"
    );
}

fn rows(layout: &TextLayout) -> usize {
    layout
        .line_layouts()
        .iter()
        .map(|line| line.wrap_boundaries.len() + 1)
        .sum()
}

#[test]
fn a_line_height_resolves_unrounded_as_css_computes_it() {
    let style = TextStyle {
        font_size: px(15.).into(),
        line_height: relative(1.5),
        ..TextStyle::default()
    };
    assert_eq!(style.line_height_in_pixels(px(16.)), px(22.5));
}

#[gpui::test]
fn a_wrapped_paragraph_is_its_rows_times_the_fractional_line_height(cx: &mut TestAppContext) {
    let (layouts, cx) = open(cx);
    let line_height = SIZE * LINE_RATIO;
    let paragraph_rows = {
        let layouts = layouts.borrow();
        assert_eq!(f32::from(layouts.paragraph.line_height()), line_height);
        rows(&layouts.paragraph)
    };
    assert!(paragraph_rows > 2, "the paragraph wraps");
    let height = f32::from(cx.debug_bounds("paragraph").expect("paragraph").size.height);
    within_half_a_device_pixel(
        cx,
        height,
        paragraph_rows as f32 * line_height,
        "paragraph height",
    );
}

#[gpui::test]
fn stacked_lines_sit_where_css_puts_them_without_drifting(cx: &mut TestAppContext) {
    let (_, cx) = open(cx);
    let first = f32::from(cx.debug_bounds("row-0").expect("row").top());
    let last = f32::from(
        cx.debug_bounds(format!("row-{}", STACKED - 1).leak())
            .expect("row")
            .top(),
    );
    within_half_a_device_pixel(
        cx,
        last - first,
        (STACKED - 1) as f32 * SIZE * LINE_RATIO,
        "the last row's offset",
    );
}

#[gpui::test]
fn a_shrink_wrapped_label_keeps_its_fractional_width_on_one_line(cx: &mut TestAppContext) {
    let (layouts, cx) = open(cx);
    let (shaped, label_rows) = {
        let layouts = layouts.borrow();
        let line = layouts.label.line_layout_for_index(0).expect("a line");
        (f32::from(line.unwrapped_layout.width), rows(&layouts.label))
    };
    assert!(
        shaped.ceil() - shaped > 0.25,
        "the label's width {shaped} has a fraction a whole-point ceiling would visibly widen"
    );
    assert_eq!(label_rows, 1);
    let width = f32::from(cx.debug_bounds("label").expect("label").size.width);
    within_half_a_device_pixel(cx, width, shaped, "label width");
}
