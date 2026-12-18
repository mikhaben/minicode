use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    AppContext, Context, FollowMode, InteractiveElement, IntoElement, ListAlignment, ListOffset,
    ListState, ParentElement, Render, ScrollDelta, ScrollWheelEvent, Styled, TestAppContext,
    VisualTestContext, Window, div, list, point, px, size,
};
use minicode_ui::list::{FAR_FROM_END, Feed, Row, RowList};

struct FeedView {
    feed: Rc<RefCell<Feed<u32>>>,
    heights: Rc<RefCell<Vec<f32>>>,
}

#[gpui::test]
fn a_short_feed_starts_at_the_top_and_keeps_following_new_rows(cx: &mut TestAppContext) {
    let mut harness = Harness::open(0..2, cx);
    let bounds = harness
        .feed
        .borrow()
        .state()
        .bounds_for_item(0)
        .expect("the short feed's first row is laid out");
    assert_eq!(bounds.top(), px(0.), "{bounds:?}");
    assert!(harness.feed.borrow().is_following());
    *harness.heights.borrow_mut() = vec![50.; 6];
    harness.sync(rows(0..6));
    let bounds = harness
        .feed
        .borrow()
        .state()
        .bounds_for_item(5)
        .expect("the appended tail is laid out");
    assert_eq!(bounds.bottom(), px(200.), "{bounds:?}");
    assert!(harness.feed.borrow().is_following());
}

impl Render for FeedView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let heights = self.heights.clone();
        div().h(px(200.)).w(px(200.)).child(
            list(self.feed.borrow().state().clone(), move |ix, _, _| {
                div()
                    .h(px(heights.borrow()[ix]))
                    .w_full()
                    .into_any_element()
            })
            .size_full(),
        )
    }
}

fn rows(keys: std::ops::Range<u32>) -> Vec<Row<u32>> {
    keys.map(|key| Row { key, signature: 0 }).collect()
}

struct Harness<'a> {
    feed: Rc<RefCell<Feed<u32>>>,
    heights: Rc<RefCell<Vec<f32>>>,
    view: gpui::Entity<FeedView>,
    cx: &'a mut VisualTestContext,
}

impl Harness<'_> {
    fn open(keys: std::ops::Range<u32>, cx: &mut TestAppContext) -> Harness<'_> {
        let feed = Rc::new(RefCell::new(Feed::new(px(0.))));
        let heights = Rc::new(RefCell::new(vec![50.; keys.len()]));
        feed.borrow_mut().sync(rows(keys));
        let cx = cx.add_empty_window();
        let view = cx.update(|_, cx| {
            cx.new(|_| FeedView {
                feed: feed.clone(),
                heights: heights.clone(),
            })
        });
        let mut harness = Harness {
            feed,
            heights,
            view,
            cx,
        };
        harness.draw();
        harness
    }

    fn draw(&mut self) {
        let view = self.view.clone();
        self.cx
            .draw(point(px(0.), px(0.)), size(px(200.), px(200.)), |_, _| {
                view.into_any_element()
            });
    }

    fn sync(&mut self, rows: Vec<Row<u32>>) {
        self.feed.borrow_mut().sync(rows);
        self.draw();
    }

    fn read_up_to(&mut self, item_ix: usize) {
        self.cx.simulate_event(ScrollWheelEvent {
            position: point(px(100.), px(100.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(10.))),
            ..Default::default()
        });
        self.feed.borrow().state().scroll_to(ListOffset {
            item_ix,
            offset_in_item: px(0.),
        });
        self.draw();
    }
}

struct RailView {
    rail: Rc<RefCell<RowList<u32>>>,
}

impl Render for RailView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        list(self.rail.borrow().state().clone(), |_, _, _| {
            div().h(px(50.)).w_full().into_any_element()
        })
        .size_full()
    }
}

fn open_rail(
    keys: std::ops::Range<u32>,
    cx: &mut TestAppContext,
) -> (
    Rc<RefCell<RowList<u32>>>,
    gpui::Entity<RailView>,
    &mut VisualTestContext,
) {
    let rail = Rc::new(RefCell::new(RowList::new(px(0.))));
    rail.borrow_mut().sync(rows(keys));
    let cx = cx.add_empty_window();
    let view = cx.update(|_, cx| cx.new(|_| RailView { rail: rail.clone() }));
    draw_rail(&view, cx);
    (rail, view, cx)
}

fn draw_rail(view: &gpui::Entity<RailView>, cx: &mut VisualTestContext) {
    let view = view.clone();
    cx.draw(point(px(0.), px(0.)), size(px(200.), px(200.)), |_, _| {
        view.into_any_element()
    });
}

struct Rows {
    state: ListState,
}

impl Render for Rows {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().h(px(200.)).w(px(200.)).child(
            list(self.state.clone(), |_, _, _| {
                div().h(px(50.)).w_full().into_any_element()
            })
            .size_full(),
        )
    }
}

struct PaddedRows {
    state: ListState,
}

const PADDED_TOP: f32 = 6.;

impl Render for PaddedRows {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().h(px(200.)).w(px(200.)).child(
            list(self.state.clone(), |ix, _, _| {
                div()
                    .h(px(50.))
                    .w_full()
                    .debug_selector(move || format!("padded-row-{ix}"))
                    .into_any_element()
            })
            .pt(px(PADDED_TOP))
            .size_full(),
        )
    }
}

#[gpui::test]
fn item_bounds_include_the_lists_top_padding(cx: &mut TestAppContext) {
    let state = ListState::new(10, ListAlignment::Top, px(0.));
    let (_, cx) = cx.add_window_view(|_, _| PaddedRows {
        state: state.clone(),
    });
    cx.run_until_parked();
    let drawn = cx
        .debug_bounds("padded-row-0")
        .expect("the first row is drawn");
    assert_eq!(drawn.top(), px(PADDED_TOP));
    assert_eq!(state.bounds_for_item(0), Some(drawn));
    state.scroll_to(ListOffset {
        item_ix: 1,
        offset_in_item: px(10.),
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let drawn = cx
        .debug_bounds("padded-row-2")
        .expect("the third row is drawn");
    assert_eq!(drawn.top(), px(PADDED_TOP + 40.));
    assert_eq!(state.bounds_for_item(2), Some(drawn));
}

struct TallRow {
    state: ListState,
}

const TALL_ROW: usize = 3;

impl Render for TallRow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().h(px(200.)).w(px(200.)).child(
            list(self.state.clone(), |ix, _, _| {
                let height = if ix == TALL_ROW { 120. } else { 50. };
                div().h(px(height)).w_full().into_any_element()
            })
            .size_full(),
        )
    }
}

mod ui {
    mod list {
        use super::super::*;

        #[gpui::test]
        fn a_forward_scroll_from_a_negative_item_offset_does_not_seek_backward(
            cx: &mut TestAppContext,
        ) {
            let state = ListState::new(10, ListAlignment::Top, px(0.));
            let (_, cx) = cx.add_window_view(|_, _| Rows {
                state: state.clone(),
            });
            cx.run_until_parked();
            state.scroll_to(ListOffset {
                item_ix: 3,
                offset_in_item: px(-30.),
            });
            state.scroll_by(px(10.));
            let top = state.logical_scroll_top();
            assert_eq!((top.item_ix, top.offset_in_item), (2, px(30.)));
        }

        fn feed(
            count: usize,
            cx: &mut TestAppContext,
        ) -> (ListState, &mut gpui::VisualTestContext) {
            let state = ListState::new(count, ListAlignment::Bottom, px(0.));
            state.set_follow_mode(FollowMode::Tail);
            let (_, cx) = cx.add_window_view(|_, _| Rows {
                state: state.clone(),
            });
            cx.run_until_parked();
            (state, cx)
        }

        #[gpui::test]
        fn a_bottom_feed_follows_appended_items_until_scrolled_up(cx: &mut TestAppContext) {
            let (state, cx) = feed(10, cx);
            assert_eq!(state.item_is_below_viewport(9), Some(false));
            state.splice(10..10, 3);
            cx.refresh().ok();
            cx.run_until_parked();
            assert_eq!(state.item_is_below_viewport(12), Some(false));
            assert!(state.is_following_tail());
            state.scroll_by(px(-100.));
            cx.refresh().ok();
            cx.run_until_parked();
            assert!(!state.is_following_tail());
            let before = state.logical_scroll_top();
            state.splice(13..13, 3);
            cx.refresh().ok();
            cx.run_until_parked();
            let after = state.logical_scroll_top();
            assert_eq!(
                (after.item_ix, after.offset_in_item),
                (before.item_ix, before.offset_in_item)
            );
        }

        #[gpui::test]
        fn prepending_an_older_page_keeps_the_rows_in_view(cx: &mut TestAppContext) {
            let (state, cx) = feed(10, cx);
            state.scroll_to(ListOffset {
                item_ix: 3,
                offset_in_item: px(10.),
            });
            state.splice(0..0, 4);
            cx.refresh().ok();
            cx.run_until_parked();
            let top = state.logical_scroll_top();
            assert_eq!((top.item_ix, top.offset_in_item), (7, px(10.)));
        }

        #[gpui::test]
        fn the_feed_is_away_only_when_read_up_past_far_from_end(cx: &mut TestAppContext) {
            let mut feed = Harness::open(0..10, cx);
            feed.heights.borrow_mut().extend([50., 50.]);
            feed.sync(rows(0..12));
            assert!(feed.feed.borrow().is_following());
            feed.read_up_to(7);
            assert!(!feed.feed.borrow().is_following());
            assert!(
                !feed.feed.borrow().is_away(),
                "the last row ends 50 px below, within {FAR_FROM_END:?}"
            );
            feed.read_up_to(5);
            assert!(
                feed.feed.borrow().is_away(),
                "the last row ends 150 px below"
            );
            feed.feed.borrow().jump_to_end();
            feed.draw();
            assert!(feed.feed.borrow().is_following());
            assert!(!feed.feed.borrow().is_away());
        }

        #[gpui::test]
        fn syncing_an_older_page_before_the_rows_keeps_the_view(cx: &mut TestAppContext) {
            let mut feed = Harness::open(10..20, cx);
            feed.feed.borrow().state().scroll_to(ListOffset {
                item_ix: 3,
                offset_in_item: px(10.),
            });
            feed.draw();
            feed.heights.borrow_mut().splice(0..0, [50.; 4]);
            feed.sync(rows(6..20));
            let state = feed.feed.borrow().state().clone();
            let top = state.logical_scroll_top();
            assert_eq!((top.item_ix, top.offset_in_item), (7, px(10.)));
            assert_eq!(state.item_count(), 14);
        }

        #[gpui::test]
        fn a_short_feed_held_at_its_end_without_following_is_not_away(cx: &mut TestAppContext) {
            let mut feed = Harness::open(0..2, cx);
            let state = feed.feed.borrow().state().clone();
            state.set_follow_mode(FollowMode::Normal);
            state.scroll_to(ListOffset {
                item_ix: 1,
                offset_in_item: px(0.),
            });
            feed.draw();
            assert!(!feed.feed.borrow().is_following());
            assert!(
                !feed.feed.borrow().is_away(),
                "two 50 px rows fill a quarter of the view, so the feed is at its end"
            );
        }

        #[gpui::test]
        fn a_row_growing_below_the_view_puts_the_feed_away(cx: &mut TestAppContext) {
            let mut feed = Harness::open(0..10, cx);
            feed.read_up_to(5);
            assert!(
                !feed.feed.borrow().is_away(),
                "the last row ends 50 px below"
            );
            feed.heights.borrow_mut()[9] = 200.;
            let mut next = rows(0..10);
            next[9].signature = 1;
            feed.sync(next);
            assert!(
                feed.feed.borrow().is_away(),
                "the last row now ends 200 px below"
            );
        }

        #[gpui::test]
        fn the_rail_starts_at_its_first_row(cx: &mut TestAppContext) {
            let (rail, _, _) = open_rail(0..10, cx);
            let state = rail.borrow().state().clone();
            let first = state.bounds_for_item(0).expect("the first row is laid out");
            assert_eq!(first.top(), state.viewport_bounds().top());
        }

        #[gpui::test]
        fn a_rail_drawn_empty_opens_at_its_first_row_once_filled(cx: &mut TestAppContext) {
            let (rail, view, cx) = open_rail(0..0, cx);
            rail.borrow_mut().sync(rows(0..30));
            draw_rail(&view, cx);
            let top = rail.borrow().state().logical_scroll_top();
            assert_eq!((top.item_ix, top.offset_in_item), (0, px(0.)));
            let state = rail.borrow().state().clone();
            let first = state.bounds_for_item(0).expect("the first row is laid out");
            assert_eq!(first.top(), state.viewport_bounds().top());
        }

        #[gpui::test]
        fn a_feed_drawn_empty_opens_at_its_end_once_filled(cx: &mut TestAppContext) {
            let (state, cx) = feed(0, cx);
            state.splice(0..0, 30);
            cx.refresh().ok();
            cx.run_until_parked();
            assert_eq!(state.item_is_below_viewport(29), Some(false));
            assert!(state.is_following_tail());
        }

        #[gpui::test]
        fn rows_synced_in_above_the_rail_view_keep_it(cx: &mut TestAppContext) {
            let (rail, view, cx) = open_rail(10..30, cx);
            rail.borrow().state().scroll_to(ListOffset {
                item_ix: 5,
                offset_in_item: px(10.),
            });
            draw_rail(&view, cx);
            rail.borrow_mut().sync(rows(8..30));
            draw_rail(&view, cx);
            let top = rail.borrow().state().logical_scroll_top();
            assert_eq!((top.item_ix, top.offset_in_item), (7, px(10.)));
        }

        #[gpui::test]
        fn revealing_a_row_in_view_leaves_the_rail_at_its_start_when_rows_arrive_above(
            cx: &mut TestAppContext,
        ) {
            let (rail, view, cx) = open_rail(10..70, cx);
            rail.borrow().reveal(&10);
            draw_rail(&view, cx);
            rail.borrow_mut().sync(rows(9..70));
            draw_rail(&view, cx);
            let top = rail.borrow().state().logical_scroll_top();
            assert_eq!((top.item_ix, top.offset_in_item), (0, px(0.)));
            assert_eq!(rail.borrow().state().item_is_above_viewport(0), Some(false));
        }

        #[gpui::test]
        fn a_rail_scrolled_to_its_start_shows_rows_inserted_above(cx: &mut TestAppContext) {
            let (rail, view, cx) = open_rail(10..70, cx);
            rail.borrow().state().scroll_to(ListOffset {
                item_ix: 0,
                offset_in_item: px(0.),
            });
            draw_rail(&view, cx);
            rail.borrow_mut().sync(rows(8..70));
            draw_rail(&view, cx);
            let top = rail.borrow().state().logical_scroll_top();
            assert_eq!((top.item_ix, top.offset_in_item), (0, px(0.)));
        }

        #[gpui::test]
        fn revealing_a_row_in_view_keeps_a_scrolled_list_where_it_is(cx: &mut TestAppContext) {
            let state = ListState::new(20, ListAlignment::Top, px(0.)).measure_all();
            let (_, cx) = cx.add_window_view(|_, _| TallRow {
                state: state.clone(),
            });
            state.scroll_to(ListOffset {
                item_ix: TALL_ROW,
                offset_in_item: px(60.),
            });
            cx.run_until_parked();
            let visible = state.bounds_for_item(5).expect("row 5 is laid out");
            assert!(visible.top() >= state.viewport_bounds().top());
            assert!(visible.bottom() <= state.viewport_bounds().bottom());
            state.scroll_to_reveal_item(5);
            cx.refresh().ok();
            cx.run_until_parked();
            let top = state.logical_scroll_top();
            assert_eq!((top.item_ix, top.offset_in_item), (TALL_ROW, px(60.)));
            state.scroll_to_reveal_item(TALL_ROW);
            let top = state.logical_scroll_top();
            assert_eq!((top.item_ix, top.offset_in_item), (TALL_ROW, px(0.)));
        }

        #[gpui::test]
        fn reveal_scrolls_a_row_into_the_rail(cx: &mut TestAppContext) {
            let (rail, view, cx) = open_rail(0..20, cx);
            assert_eq!(
                rail.borrow().state().item_is_below_viewport(15),
                Some(true),
                "row 15 starts below the rail's view"
            );
            rail.borrow().reveal(&15);
            draw_rail(&view, cx);
            assert_eq!(
                rail.borrow().state().item_is_below_viewport(15),
                Some(false)
            );
            assert_eq!(
                rail.borrow().state().item_is_above_viewport(15),
                Some(false)
            );
        }
    }
}

#[gpui::test]
fn a_scrolled_handler_reads_its_feed_once_the_wheel_scroll_has_landed(cx: &mut TestAppContext) {
    let harness = Harness::open(0..20, cx);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let (feed, record) = (harness.feed.clone(), seen.clone());
    minicode_ui::list::after_scroll(harness.feed.borrow().state(), move |_| {
        let feed = feed.borrow();
        let _away = feed.is_away();
        record.borrow_mut().push(feed.is_following());
    });
    harness.cx.simulate_event(ScrollWheelEvent {
        position: point(px(100.), px(100.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(300.))),
        ..Default::default()
    });
    harness.cx.run_until_parked();
    assert_eq!(
        *seen.borrow(),
        [false],
        "one call, after the scroll stopped following"
    );
}

#[test]
fn content_changes_preserve_topology_but_insertions_reorders_and_removals_change_it() {
    let mut feed = Feed::new(px(0.));
    feed.sync(rows(0..3));
    let initial = feed.topology_revision();
    let mut changed = rows(0..3);
    changed[1].signature = 1;
    feed.sync(changed);
    assert_eq!(feed.topology_revision(), initial);
    feed.sync(rows(0..4));
    let inserted = feed.topology_revision();
    assert_ne!(inserted, initial);
    let mut reordered = rows(0..4);
    reordered.swap(0, 3);
    feed.sync(reordered);
    let moved = feed.topology_revision();
    assert_ne!(moved, inserted);
    feed.sync(Vec::new());
    assert_ne!(feed.topology_revision(), moved);
}

#[gpui::test]
fn partial_updates_keep_the_reading_anchor_and_remeasure_only_changed_rows(
    cx: &mut TestAppContext,
) {
    let mut harness = Harness::open(0..20, cx);
    harness.read_up_to(7);
    let revision = harness.feed.borrow().topology_revision();
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    harness.feed.borrow_mut().splice(
        14..15,
        vec![Row {
            key: 14,
            signature: 1,
        }],
    );
    harness.draw();
    assert_eq!(harness.feed.borrow().topology_revision(), revision);
    let measured = gpui::frame_stats::take();
    assert_eq!(
        measured
            .counters
            .iter()
            .find(|(name, _)| *name == "list rows remeasured")
            .map(|(_, count)| *count),
        Some(1)
    );
    let anchor = harness.feed.borrow().state().logical_scroll_top();
    assert_eq!((anchor.item_ix, anchor.offset_in_item), (7, px(0.)));
    harness.heights.borrow_mut().splice(0..0, [50.; 2]);
    harness.feed.borrow_mut().splice(0..0, rows(30..32));
    harness.draw();
    let anchor = harness.feed.borrow().state().logical_scroll_top();
    assert_eq!((anchor.item_ix, anchor.offset_in_item), (9, px(0.)));
    assert_eq!(harness.feed.borrow().rows()[9].key, 7);
    harness.heights.borrow_mut().drain(2..4);
    harness.feed.borrow_mut().splice(2..4, Vec::new());
    harness.draw();
    let anchor = harness.feed.borrow().state().logical_scroll_top();
    assert_eq!((anchor.item_ix, anchor.offset_in_item), (7, px(0.)));
    assert_eq!(harness.feed.borrow().rows()[7].key, 7);
    harness.feed.borrow().jump_to_end();
    harness.heights.borrow_mut().push(50.);
    harness.feed.borrow_mut().splice(20..20, rows(50..51));
    harness.draw();
    assert!(harness.feed.borrow().is_following());
    assert_eq!(
        harness.feed.borrow().state().item_is_below_viewport(20),
        Some(false)
    );
}
