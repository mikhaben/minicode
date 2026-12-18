use gpui::{
    Context, IntoElement, ParentElement, Render, Styled, TestAppContext, Window, div, list, px,
};
use minicode_ui::list::{Row, RowList};

struct Rows {
    list: RowList<usize>,
    heights: Vec<f32>,
}

impl Render for Rows {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let heights = self.heights.clone();
        div().w(px(200.)).h(px(200.)).child(
            list(self.list.state().clone(), move |ix, _, _| {
                div().h(px(heights[ix])).into_any_element()
            })
            .size_full(),
        )
    }
}

fn rows(heights: &[f32]) -> Vec<Row<usize>> {
    (0..heights.len())
        .map(|key| Row { key, signature: 0 })
        .collect()
}

#[gpui::test]
fn a_row_list_counts_rows_taller_than_its_viewport_and_only_those(cx: &mut TestAppContext) {
    let heights = vec![40., 199., 201., 40., 600.];
    let (view, cx) = cx.add_window_view(|_, _| {
        let mut list = RowList::new(px(0.));
        list.sync(rows(&heights));
        Rows {
            list,
            heights: heights.clone(),
        }
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let tall = view.read_with(cx, |rows, _| rows.list.record_tall_rows());
    assert_eq!(
        tall, 2,
        "the 201- and 600-point rows outgrow a 200-point viewport"
    );
    view.update(cx, |rows, _| {
        rows.heights = vec![40.; 5];
        rows.list.state().remeasure();
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |rows, _| rows.list.record_tall_rows()),
        0
    );
}
