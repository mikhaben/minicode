use std::{cell::Cell, rc::Rc};

use gpui::{
    Context, IntoElement, ListAlignment, ListOffset, ListState, ParentElement, Render, Styled,
    TestAppContext, Window, div, list, px,
};

struct Estimated {
    state: ListState,
    rendered: Rc<Cell<usize>>,
}

impl Render for Estimated {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let rendered = self.rendered.clone();
        div().w(px(200.)).h(px(200.)).child(
            list(self.state.clone(), move |_, _, _| {
                rendered.set(rendered.get() + 1);
                div().h(px(50.)).into_any_element()
            })
            .size_full(),
        )
    }
}

#[gpui::test]
fn estimated_rows_inserted_after_open_keep_a_full_scroll_range_without_measuring_every_row(
    cx: &mut TestAppContext,
) {
    let state = ListState::new(0, ListAlignment::Top, px(0.)).with_uniform_item_height(px(40.));
    let rendered = Rc::new(Cell::new(0));
    let (_, cx) = cx.add_window_view(|_, _| Estimated {
        state: state.clone(),
        rendered: rendered.clone(),
    });
    state.splice(0..0, 10_000);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(state.max_offset_for_scrollbar().y >= px(399_800.));
    assert!(rendered.get() < 100, "rendered {} rows", rendered.get());
    state.scroll_to(ListOffset {
        item_ix: 9_999,
        offset_in_item: px(0.),
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert_eq!(state.item_is_below_viewport(9_999), Some(false));
    assert_eq!(state.item_is_above_viewport(9_999), Some(false));
    state.splice(10_000..10_000, 1_000);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(state.max_offset_for_scrollbar().y >= px(439_800.));
    state.reset_with_uniform_height(10_000, px(60.));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(state.max_offset_for_scrollbar().y >= px(599_000.));
}
