use gpui::{
    Bounds, Context, InteractiveElement, IntoElement, ParentElement, Pixels, Render, Styled,
    TestAppContext, VisualTestContext, Window, div, px, red,
};
use minicode_ui::row_fill::{ROW_FILL_INSET, row_fill};

struct TwoRows;

impl Render for TwoRows {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let row = |name: &'static str| {
            div()
                .debug_selector(move || format!("{name}-row"))
                .relative()
                .flex()
                .h(px(28.))
                .px(px(10.))
                .child(
                    row_fill()
                        .rounded(px(6.))
                        .debug_selector(move || format!("{name}-fill"))
                        .bg(red()),
                )
                .child(
                    div()
                        .debug_selector(move || format!("{name}-text"))
                        .w(px(40.))
                        .h(px(12.)),
                )
        };
        div()
            .flex()
            .flex_col()
            .w(px(200.))
            .child(row("upper"))
            .child(row("lower"))
    }
}

fn drawn(cx: &mut VisualTestContext, name: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(name).expect(name)
}

#[gpui::test]
fn adjacent_row_fills_leave_two_points_between_them_inside_unchanged_rows(cx: &mut TestAppContext) {
    let (_, cx) = cx.add_window_view(|_, _| TwoRows);
    cx.run_until_parked();
    let mut bounds = |name: &'static str| drawn(cx, name);
    let (upper_row, lower_row) = (bounds("upper-row"), bounds("lower-row"));
    let (upper, lower) = (bounds("upper-fill"), bounds("lower-fill"));
    assert_eq!(upper_row.size.height, px(28.));
    assert_eq!(lower_row.top(), upper_row.bottom());
    assert_eq!(upper.top(), upper_row.top() + ROW_FILL_INSET);
    assert_eq!(upper.bottom(), upper_row.bottom() - ROW_FILL_INSET);
    assert_eq!(
        (upper.left(), upper.right()),
        (upper_row.left(), upper_row.right())
    );
    assert_eq!(lower.top() - upper.bottom(), px(2.));
    assert_eq!(bounds("upper-text").left(), upper_row.left() + px(10.));
}
