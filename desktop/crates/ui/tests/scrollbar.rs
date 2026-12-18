use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    Bounds, Context, Hsla, InteractiveElement, IntoElement, Modifiers, MouseButton, ParentElement,
    Render, ScrollHandle, StatefulInteractiveElement, Styled, TestAppContext, VisualTestContext,
    Window, div, list, point, px, size,
};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::list::{Feed, Row, RowList};
use minicode_ui::scrollbar::{
    GONE_AFTER, Gutter, MIN_THUMB, SHOWN_FOR, ScrollbarState, Thumb, horizontal_scroll_handle_bar,
    offset_for_thumb_top, scroll_handle_bar, scrollbar_in, shown_alpha, thumb, thumb_bounds,
};

const SIDE: f32 = 200.;
const ROW: f32 = 50.;

const REACT_THIN: Gutter = Gutter {
    width: px(13.),
    thumb: px(7.),
    color: Hsla {
        h: 0.,
        s: 0.,
        l: 0.5,
        a: 1.,
    },
};

struct Rail {
    rail: Rc<RefCell<RowList<u32>>>,
    gutter: Option<Gutter>,
    drag: ScrollbarState,
}

impl Render for Rail {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let rail = self.rail.borrow();
        div()
            .flex()
            .flex_row()
            .w(px(SIDE))
            .h(px(SIDE))
            .child(
                list(rail.state().clone(), |_, _, _| {
                    div().h(px(ROW)).w_full().into_any_element()
                })
                .flex_1()
                .h_full(),
            )
            .child(match self.gutter {
                Some(gutter) => scrollbar_in(rail.state(), &self.drag, gutter).into_any_element(),
                None => rail.scrollbar().into_any_element(),
            })
    }
}

fn open(
    count: u32,
    cx: &mut TestAppContext,
) -> (Rc<RefCell<RowList<u32>>>, &mut VisualTestContext) {
    open_with(count, None, cx)
}

fn open_with(
    count: u32,
    gutter: Option<Gutter>,
    cx: &mut TestAppContext,
) -> (Rc<RefCell<RowList<u32>>>, &mut VisualTestContext) {
    cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
    let rail = Rc::new(RefCell::new(RowList::new(px(0.))));
    rail.borrow_mut()
        .sync((0..count).map(|key| Row { key, signature: 0 }).collect());
    let (_, cx) = cx.add_window_view(|_, _| Rail {
        rail: rail.clone(),
        gutter,
        drag: ScrollbarState::default(),
    });
    for _ in 0..3 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
    (rail, cx)
}

struct Transcript {
    feed: Rc<RefCell<Feed<u32>>>,
}

impl Render for Transcript {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let feed = self.feed.borrow();
        div()
            .flex()
            .flex_row()
            .w(px(SIDE))
            .h(px(SIDE))
            .child(
                list(feed.state().clone(), |_, _, _| {
                    div().h(px(ROW)).w_full().into_any_element()
                })
                .flex_1()
                .h_full(),
            )
            .child(feed.scrollbar())
    }
}

fn open_feed(
    count: u32,
    cx: &mut TestAppContext,
) -> (Rc<RefCell<Feed<u32>>>, &mut VisualTestContext) {
    cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
    let feed = Rc::new(RefCell::new(Feed::new(px(count as f32 * ROW))));
    feed.borrow_mut()
        .sync((0..count).map(|key| Row { key, signature: 0 }).collect());
    let (_, cx) = cx.add_window_view(|_, _| Transcript { feed: feed.clone() });
    for _ in 0..3 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
    (feed, cx)
}

fn row_width(rail: &RowList<u32>) -> f32 {
    f32::from(
        rail.state()
            .bounds_for_item(0)
            .expect("a laid-out row")
            .size
            .width,
    )
}

fn scrolled(rail: &RowList<u32>) -> f32 {
    -f32::from(rail.state().scroll_px_offset_for_scrollbar().y)
}

fn press(cx: &mut VisualTestContext, from: f32, to: f32) {
    let x = px(SIDE - 3.);
    cx.simulate_mouse_move(point(x, px(from)), None, Modifiers::none());
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.simulate_mouse_down(point(x, px(from)), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(point(x, px(to)), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(point(x, px(to)), MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

struct Panel {
    scroll: ScrollHandle,
    drag: ScrollbarState,
    content_height: f32,
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .w(px(SIDE))
            .h(px(SIDE))
            .child(
                div()
                    .id("panel")
                    .debug_selector(|| "panel".into())
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(div().h(px(self.content_height)).w_full().flex_none()),
            )
            .child(scroll_handle_bar(
                &self.scroll,
                &self.drag,
                minicode_ui::scrollbar::ScrollbarColors::minibot(&minicode_theme::minibot_tokens(
                    minicode_theme::MiniMode::Night,
                )),
            ))
    }
}

#[gpui::test]
fn a_scroll_handle_overlays_its_content_and_supports_drag_and_paging(cx: &mut TestAppContext) {
    let scroll = ScrollHandle::new();
    let (panel, cx) = cx.add_window_view(|_, _| Panel {
        scroll: scroll.clone(),
        drag: ScrollbarState::default(),
        content_height: 500.,
    });
    for _ in 0..3 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
    assert_eq!(
        cx.debug_bounds("panel").expect("panel").size.width,
        px(SIDE),
        "the bar reserves no gutter"
    );
    press(cx, 10., 50.);
    assert_eq!(scroll.offset().y, px(-100.));
    press(cx, 190., 190.);
    assert_eq!(scroll.offset().y, px(-300.));
    panel.update(cx, |panel, cx| {
        panel.content_height = 100.;
        cx.notify();
    });
    for _ in 0..3 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
    assert_eq!(
        cx.debug_bounds("panel").expect("panel").size.width,
        px(SIDE)
    );
    assert_eq!(scroll.offset().y, px(0.));
}

struct Shelf {
    scroll: ScrollHandle,
    drag: ScrollbarState,
}

impl Render for Shelf {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .w(px(SIDE))
            .h(px(SIDE))
            .child(
                div()
                    .id("shelf")
                    .debug_selector(|| "shelf".into())
                    .size_full()
                    .flex()
                    .overflow_x_scroll()
                    .track_scroll(&self.scroll)
                    .child(div().w(px(500.)).h_full().flex_none()),
            )
            .child(horizontal_scroll_handle_bar(
                &self.scroll,
                &self.drag,
                minicode_ui::scrollbar::ScrollbarColors::minicode(&derive_theme(
                    &DEFAULT_APPEARANCE,
                )),
            ))
    }
}

fn press_along(cx: &mut VisualTestContext, from: f32, to: f32) {
    let y = px(SIDE - 3.);
    cx.simulate_mouse_move(point(px(from), y), None, Modifiers::none());
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.simulate_mouse_down(point(px(from), y), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(point(px(to), y), MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(point(px(to), y), MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn a_horizontal_scroll_handle_bar_overlays_the_bottom_edge_and_supports_drag_and_paging(
    cx: &mut TestAppContext,
) {
    let scroll = ScrollHandle::new();
    let (_, cx) = cx.add_window_view(|_, _| Shelf {
        scroll: scroll.clone(),
        drag: ScrollbarState::default(),
    });
    for _ in 0..3 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
    assert_eq!(
        cx.debug_bounds("shelf").expect("shelf").size.height,
        px(SIDE),
        "the bar reserves no gutter"
    );
    press_along(cx, 10., 50.);
    assert_eq!(scroll.offset(), point(px(-100.), px(0.)));
    press_along(cx, 190., 190.);
    assert_eq!(scroll.offset(), point(px(-300.), px(0.)));
}

mod scrollbar {
    use super::*;

    #[test]
    fn the_thumb_spans_the_viewports_share_of_the_content() {
        let half = thumb(px(200.), px(200.), px(0.)).expect("a thumb");
        assert_eq!(
            half,
            Thumb {
                top: px(0.),
                height: px(100.)
            }
        );
        assert_eq!(
            thumb(px(200.), px(200.), px(200.)).map(|thumb| thumb.top),
            Some(px(100.))
        );
        assert_eq!(thumb(px(200.), px(0.), px(0.)), None);
        assert_eq!(
            thumb(px(200.), px(1_000_000.), px(0.)).map(|thumb| thumb.height),
            Some(MIN_THUMB)
        );
        assert_eq!(
            thumb(px(60.), px(1_000_000.), px(0.)).map(|thumb| thumb.height),
            Some(px(30.)),
            "a short viewport keeps room for the thumb to travel"
        );
        assert_eq!(offset_for_thumb_top(px(50.), px(200.), px(200.)), px(100.));
        assert_eq!(offset_for_thumb_top(px(-10.), px(200.), px(200.)), px(0.));
    }

    #[test]
    fn the_thumb_holds_for_two_seconds_after_a_scroll_then_fades_out_by_three() {
        assert_eq!(shown_alpha(std::time::Duration::ZERO), 1.);
        assert_eq!(shown_alpha(SHOWN_FOR), 1.);
        let halfway = shown_alpha(SHOWN_FOR + (GONE_AFTER - SHOWN_FOR) / 2);
        assert!((halfway - 0.5).abs() < 0.01, "{halfway}");
        assert_eq!(shown_alpha(GONE_AFTER), 0.);
    }

    #[gpui::test]
    fn an_overflowing_list_keeps_its_rows_full_width_under_the_overlay(cx: &mut TestAppContext) {
        let (rail, _) = open(10, cx);
        assert_eq!(row_width(&rail.borrow()), SIDE);
    }

    #[gpui::test]
    fn a_gutter_look_overlays_without_narrowing_rows(cx: &mut TestAppContext) {
        let (rail, _) = open_with(10, Some(REACT_THIN), cx);
        assert_eq!(row_width(&rail.borrow()), SIDE);
        let (rail, _) = open_with(2, Some(REACT_THIN), cx);
        assert_eq!(row_width(&rail.borrow()), SIDE);
    }

    #[gpui::test]
    fn an_idle_overlay_asks_for_no_frames(cx: &mut TestAppContext) {
        let (_, cx) = open_with(10, Some(REACT_THIN), cx);
        let mut frames = 0;
        while cx.update(|window, cx| window.simulate_next_frame(cx)) > 0 {
            cx.run_until_parked();
            frames += 1;
            assert!(frames < 4, "the overlay keeps asking for frames");
        }
    }

    #[gpui::test]
    fn a_hidden_thumb_lets_clicks_through_until_a_scroll_shows_it_and_it_fades_again(
        cx: &mut TestAppContext,
    ) {
        let (rail, cx) = open(10, cx);
        let band = point(px(SIDE - 3.), px(190.));
        let tap = |cx: &mut VisualTestContext| {
            cx.simulate_mouse_down(band, MouseButton::Left, Modifiers::none());
            cx.simulate_mouse_up(band, MouseButton::Left, Modifiers::none());
            cx.run_until_parked();
        };
        let redraw = |cx: &mut VisualTestContext| {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
        };
        tap(cx);
        assert_eq!(
            scrolled(&rail.borrow()),
            0.,
            "a hidden track takes no click"
        );
        rail.borrow().state().scroll_by(px(10.));
        redraw(cx);
        cx.simulate_mouse_move(point(px(10.), px(10.)), None, Modifiers::none());
        redraw(cx);
        tap(cx);
        assert_eq!(scrolled(&rail.borrow()), 210., "a shown track pages");
        cx.simulate_mouse_move(point(px(10.), px(10.)), None, Modifiers::none());
        redraw(cx);
        cx.executor().advance_clock(SHOWN_FOR);
        redraw(cx);
        tap(cx);
        assert_eq!(
            scrolled(&rail.borrow()),
            300.,
            "still shown at the end of the hold"
        );
        rail.borrow().state().scroll_by(px(-200.));
        cx.simulate_mouse_move(point(px(10.), px(10.)), None, Modifiers::none());
        redraw(cx);
        cx.executor().advance_clock(GONE_AFTER);
        redraw(cx);
        tap(cx);
        assert_eq!(
            scrolled(&rail.borrow()),
            100.,
            "a faded track lets the click through again"
        );
    }

    #[test]
    fn a_narrower_thumb_sits_centred_in_its_track() {
        let track = Bounds::new(point(px(100.), px(0.)), size(px(13.), px(200.)));
        let shown = Thumb {
            top: px(40.),
            height: px(60.),
        };
        assert_eq!(
            thumb_bounds(track, shown, px(7.)),
            Bounds::new(point(px(103.), px(40.)), size(px(7.), px(60.)))
        );
        assert_eq!(thumb_bounds(track, shown, px(20.)).size.width, px(13.));
    }

    #[gpui::test]
    fn a_list_that_fits_keeps_its_full_width(cx: &mut TestAppContext) {
        let (rail, _) = open(2, cx);
        assert_eq!(row_width(&rail.borrow()), SIDE);
    }

    #[gpui::test]
    fn dragging_the_thumb_scrolls_by_the_content_it_stands_for(cx: &mut TestAppContext) {
        let (rail, cx) = open(8, cx);
        press(cx, 10., 60.);
        assert_eq!(scrolled(&rail.borrow()), 100.);
        assert!(!rail.borrow().state().is_scrollbar_dragging());
    }

    #[gpui::test]
    fn a_click_on_the_track_below_the_thumb_pages_down(cx: &mut TestAppContext) {
        let (rail, cx) = open(10, cx);
        press(cx, 190., 190.);
        assert_eq!(scrolled(&rail.borrow()), SIDE);
    }

    #[gpui::test]
    fn a_click_above_the_thumb_of_a_feed_resting_on_its_tail_pages_up(cx: &mut TestAppContext) {
        let (feed, cx) = open_feed(10, cx);
        let resting = 10. * ROW - SIDE;
        let top = |feed: &Feed<u32>| -f32::from(feed.state().scroll_px_offset_for_scrollbar().y);
        assert_eq!(top(&feed.borrow()), resting);
        press(cx, 10., 10.);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert_eq!(top(&feed.borrow()), resting - SIDE);
    }

    #[gpui::test]
    fn feed_scrollbar_track_click_and_thumb_drag_notify_scroll_callback(cx: &mut TestAppContext) {
        let (feed, cx) = open_feed(10, cx);
        let calls = Rc::new(std::cell::Cell::new(0usize));
        let count = calls.clone();
        feed.borrow().after_scroll(move |_| {
            count.set(count.get() + 1);
        });

        press(cx, 10., 10.);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let after_track = calls.get();
        assert!(
            after_track >= 1,
            "track click must invoke the scrollbar scroll callback"
        );

        let resting_thumb = thumb(
            px(SIDE),
            feed.borrow().state().max_offset_for_scrollbar().y,
            -feed.borrow().state().scroll_px_offset_for_scrollbar().y,
        )
        .expect("visible thumb");
        let thumb_mid = f32::from(resting_thumb.top + resting_thumb.height / 2.);
        press(cx, thumb_mid, (thumb_mid - 40.).max(8.));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert!(
            calls.get() > after_track,
            "thumb drag must invoke the scrollbar scroll callback"
        );
    }
}
