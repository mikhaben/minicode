use std::{cell::RefCell, rc::Rc};

use gpui::{
    Context, IntoElement, ParentElement, Render, ScrollDelta, ScrollWheelEvent, Styled,
    TestAppContext, Window, div, list, point, px,
};
use minicode_ui::list::{Feed, Row, after_scroll};

#[gpui::test]
fn a_line_wheel_moves_on_its_next_frame_without_another_input(cx: &mut TestAppContext) {
    let feed = Rc::new(RefCell::new(Feed::new(px(1000.))));
    feed.borrow_mut()
        .sync((0..20).map(|key| Row { key, signature: 0 }).collect());
    let observed = feed.clone();
    after_scroll(feed.borrow().state(), move |_| {
        observed.borrow().resume_at_end()
    });
    let (_, cx) = cx.add_window_view(|_, _| PaddedFeed {
        feed: feed.clone(),
        padding: (40., 0.),
    });
    cx.run_until_parked();
    let state = feed.borrow().state().clone();
    let before = -state.scroll_px_offset_for_scrollbar().y;
    cx.simulate_event(ScrollWheelEvent {
        position: point(px(100.), px(100.)),
        delta: ScrollDelta::Lines(point(0., 1.)),
        ..Default::default()
    });
    cx.executor()
        .advance_clock(std::time::Duration::from_nanos(16_666_667));
    cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
    assert!(-state.scroll_px_offset_for_scrollbar().y < before);
    assert!(!feed.borrow().is_following());
}

struct PaddedFeed {
    feed: Rc<RefCell<Feed<usize>>>,
    padding: (f32, f32),
}

impl Render for PaddedFeed {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let feed = self.feed.borrow();
        div().w(px(200.)).h(px(200.)).child(
            list(feed.state().clone(), |_, _, _| {
                div().h(px(50.)).into_any_element()
            })
            .size_full()
            .pt(px(self.padding.0))
            .pb(px(self.padding.1)),
        )
    }
}

#[gpui::test]
fn tiny_upward_inputs_leave_the_padded_tail_and_returning_resumes_follow(cx: &mut TestAppContext) {
    for padding in [(40., 0.), (0., 40.), (20., 20.), (0., 0.)] {
        let feed = Rc::new(RefCell::new(Feed::new(px(1000.))));
        feed.borrow_mut()
            .sync((0..20).map(|key| Row { key, signature: 0 }).collect());
        let observed = feed.clone();
        after_scroll(feed.borrow().state(), move |_| {
            observed.borrow().resume_at_end();
        });
        let (_, cx) = cx.add_window_view(|_, _| PaddedFeed {
            feed: feed.clone(),
            padding,
        });
        cx.run_until_parked();
        let state = feed.borrow().state().clone();
        let end = -state.scroll_px_offset_for_scrollbar().y;
        for step in 1..=3 {
            cx.simulate_event(ScrollWheelEvent {
                position: point(px(100.), px(100.)),
                delta: ScrollDelta::Pixels(point(px(0.), px(1.))),
                ..Default::default()
            });
            cx.run_until_parked();
            assert_eq!(
                -state.scroll_px_offset_for_scrollbar().y,
                end - px(step as f32),
                "padding {padding:?}, input {step}"
            );
            if step > 1 {
                assert!(!feed.borrow().is_following());
            }
        }
        cx.simulate_event(ScrollWheelEvent {
            position: point(px(100.), px(100.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(-100.))),
            ..Default::default()
        });
        cx.run_until_parked();
        assert!(feed.borrow().is_following(), "padding {padding:?}");
        state.scrollbar_drag_started();
        let frozen_end = state.max_offset_for_scrollbar().y;
        state.set_offset_from_scrollbar(point(px(0.), -frozen_end / 2.));
        cx.refresh().ok();
        cx.run_until_parked();
        assert_eq!(-state.scroll_px_offset_for_scrollbar().y, frozen_end / 2.);
        state.set_offset_from_scrollbar(point(px(0.), -frozen_end));
        state.scrollbar_drag_ended();
        cx.refresh().ok();
        cx.run_until_parked();
        feed.borrow().resume_at_end();
        assert!(feed.borrow().is_following());
    }
}

#[gpui::test]
fn one_upward_pixel_survives_later_frames_and_appends_while_following_is_paused(
    cx: &mut TestAppContext,
) {
    for distance in [0.25, 1.] {
        let feed = Rc::new(RefCell::new(Feed::new(px(1000.))));
        feed.borrow_mut()
            .sync((0..20).map(|key| Row { key, signature: 0 }).collect());
        let observed = feed.clone();
        after_scroll(feed.borrow().state(), move |_| {
            observed.borrow().resume_at_end()
        });
        let (_, cx) = cx.add_window_view(|_, _| PaddedFeed {
            feed: feed.clone(),
            padding: (20., 20.),
        });
        cx.run_until_parked();
        let state = feed.borrow().state().clone();
        let end = -state.scroll_px_offset_for_scrollbar().y;
        cx.simulate_event(ScrollWheelEvent {
            position: point(px(100.), px(100.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(distance))),
            touch_phase: gpui::TouchPhase::Started,
            ..Default::default()
        });
        for _ in 0..3 {
            cx.executor()
                .advance_clock(std::time::Duration::from_nanos(16_666_667));
            cx.update(|window, cx| {
                window.simulate_next_frame(cx);
                window.refresh();
            });
            cx.run_until_parked();
            assert_eq!(
                -state.scroll_px_offset_for_scrollbar().y,
                end - px(distance)
            );
            assert!(!feed.borrow().is_following());
        }
        feed.borrow_mut()
            .sync((0..21).map(|key| Row { key, signature: 0 }).collect());
        cx.refresh().ok();
        cx.run_until_parked();
        assert_eq!(
            -state.scroll_px_offset_for_scrollbar().y,
            end - px(distance)
        );
        assert!(!feed.borrow().is_following());
        cx.simulate_event(ScrollWheelEvent {
            position: point(px(100.), px(100.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(-100.))),
            ..Default::default()
        });
        cx.run_until_parked();
        assert!(feed.borrow().is_following());
    }
}

#[gpui::test]
fn a_wheel_on_a_feed_that_fits_keeps_following_when_its_observer_reads_it(cx: &mut TestAppContext) {
    for padding in [(0., 0.), (20., 20.)] {
        let feed = Rc::new(RefCell::new(Feed::new(px(1000.))));
        feed.borrow_mut()
            .sync((0..2).map(|key| Row { key, signature: 0 }).collect());
        let observed = feed.clone();
        let seen = Rc::new(RefCell::new(Vec::new()));
        let heard = seen.clone();
        after_scroll(feed.borrow().state(), move |_| {
            let feed = observed.borrow();
            feed.resume_at_end();
            heard.borrow_mut().push(feed.is_following());
        });
        let (_, cx) = cx.add_window_view(|_, _| PaddedFeed {
            feed: feed.clone(),
            padding,
        });
        cx.run_until_parked();
        let state = feed.borrow().state().clone();
        assert_eq!(state.max_offset_for_scrollbar().y, px(0.), "the rows fit");
        for distance in [40., -40., 1.] {
            cx.simulate_event(ScrollWheelEvent {
                position: point(px(100.), px(100.)),
                delta: ScrollDelta::Pixels(point(px(0.), px(distance))),
                ..Default::default()
            });
            cx.run_until_parked();
            assert_eq!(-state.scroll_px_offset_for_scrollbar().y, px(0.));
        }
        assert_eq!(
            *seen.borrow(),
            [true, true, true],
            "padding {padding:?}: a wheel that moves nothing never pauses following"
        );
    }
}
