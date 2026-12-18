use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    Context, IntoElement, ListAlignment, ListOffset, ListState, ParentElement, Render, Styled,
    TestAppContext, Window, div, list, px,
};

struct Rows {
    state: ListState,
    height: f32,
}

impl Render for Rows {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let height = self.height;
        div().w(px(200.)).h(px(120.)).child(
            list(self.state.clone(), move |_, _, _| {
                gpui::frame_stats::add("observed row height", height as u32);
                div().h(px(height)).into_any_element()
            })
            .size_full(),
        )
    }
}

struct Observing;

#[test]
fn invalidation_receipts_name_the_exact_list_and_owner_rows() {
    let first = ListState::new(8, ListAlignment::Top, px(0.));
    let second = ListState::new(8, ListAlignment::Top, px(0.));
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    first.remeasure_items(3..4);
    second.remeasure_items(6..7);
    assert_eq!(
        gpui::frame_stats::take().list_invalidations,
        [
            (first.diagnostic_id(), 3..4),
            (second.diagnostic_id(), 6..7)
        ]
    );
}

impl Drop for Observing {
    fn drop(&mut self) {
        gpui::frame_stats::stop_observing_draws();
    }
}

#[gpui::test]
fn a_correct_final_layout_does_not_hide_an_intermediate_wrong_draw(cx: &mut TestAppContext) {
    let state = ListState::new(8, ListAlignment::Top, px(80.));
    let observed = state.clone();
    let frames = Rc::new(RefCell::new(Vec::new()));
    let recorded = frames.clone();
    gpui::frame_stats::enable();
    gpui::frame_stats::observe_draws(move |_, _, _, counters, _| {
        recorded.borrow_mut().push((
            observed
                .measured_item_bounds(0)
                .map(|bounds| bounds.size.height),
            counters
                .iter()
                .find(|(name, _)| *name == "observed row height")
                .map(|(_, value)| *value),
        ));
    });
    let _observing = Observing;
    let (host, cx) = cx.add_window_view(|_, _| Rows {
        state: state.clone(),
        height: 40.,
    });
    cx.run_until_parked();
    for height in [1., 40.] {
        host.update(cx, |host, cx| {
            host.height = height;
            host.state.splice(0..8, 8);
            cx.notify();
        });
        cx.run_until_parked();
    }
    assert_eq!(
        state
            .measured_item_bounds(0)
            .expect("final row")
            .size
            .height,
        px(40.)
    );
    let frames = frames.borrow();
    let bad = frames
        .iter()
        .position(|(height, _)| *height == Some(px(1.)))
        .expect("the intermediate draw is observed");
    assert!(
        frames[..bad]
            .iter()
            .any(|(height, _)| *height == Some(px(40.)))
    );
    assert!(
        frames[bad + 1..]
            .iter()
            .any(|(height, _)| *height == Some(px(40.)))
    );
    assert!(
        frames.iter().any(|(_, counter)| *counter == Some(8)),
        "per-draw counters include only the eight short rows: {frames:?}"
    );
}

#[gpui::test]
fn retained_measured_rows_above_the_viewport_keep_diagnostic_bounds(cx: &mut TestAppContext) {
    let state = ListState::new(8, ListAlignment::Top, px(80.));
    let (_, cx) = cx.add_window_view(|_, _| Rows {
        state: state.clone(),
        height: 40.,
    });
    cx.run_until_parked();
    state.scroll_to(ListOffset {
        item_ix: 3,
        offset_in_item: px(0.),
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(
        state.bounds_for_item(0).is_none(),
        "visible-row API stays unchanged"
    );
    let above = state.measured_item_bounds(0).expect("retained measurement");
    assert_eq!(above.size.height, px(40.));
    assert_eq!(above.top(), state.viewport_bounds().top() - px(120.));
}
