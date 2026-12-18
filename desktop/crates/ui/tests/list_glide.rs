use std::{cell::RefCell, rc::Rc, time::Duration};

use gpui::{
    Context, Entity, IntoElement, ListOffset, ListState, ParentElement, Pixels, Render,
    ScrollDelta, ScrollWheelEvent, Styled, TestAppContext, VisualTestContext, Window, div, list,
    point, px,
};
use minicode_ui::glide::{GLIDE, GlideTarget};
use minicode_ui::list::{Feed, Row, after_scroll};

const ROWS: usize = 200;
const ROW: f32 = 50.;
const VIEWPORT: f32 = 400.;
const INSET: Pixels = px(48.);
const FRAME: Duration = Duration::from_nanos(16_666_667);

struct Rows {
    feed: Rc<RefCell<Feed<usize>>>,
}

impl Render for Rows {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let feed = self.feed.borrow();
        div().w(px(200.)).h(px(VIEWPORT)).child(
            list(feed.state().clone(), |_, _, _| {
                div().h(px(ROW)).into_any_element()
            })
            .size_full(),
        )
    }
}

struct Glider<'a> {
    feed: Rc<RefCell<Feed<usize>>>,
    view: Entity<Rows>,
    cx: &'a mut VisualTestContext,
}

fn glider(cx: &mut TestAppContext, overdraw: f32) -> Glider<'_> {
    let feed = Rc::new(RefCell::new(Feed::new(px(overdraw))));
    feed.borrow_mut()
        .sync((0..ROWS).map(|key| Row { key, signature: 0 }).collect());
    let stopped = feed.clone();
    after_scroll(feed.borrow().state(), move |_| {
        stopped.borrow().glide().stop()
    });
    let (view, cx) = cx.add_window_view(|_, _| Rows { feed: feed.clone() });
    cx.run_until_parked();
    Glider { feed, view, cx }
}

impl Glider<'_> {
    fn state(&self) -> ListState {
        self.feed.borrow().state().clone()
    }

    fn scrolled(&self) -> Pixels {
        -self.state().scroll_px_offset_for_scrollbar().y
    }

    fn start(&mut self, target: GlideTarget) {
        let feed = self.feed.clone();
        let view = self.view.entity_id();
        self.cx.update(|window, cx| {
            let feed = feed.borrow();
            feed.glide().start(feed.state(), target, view, window, cx);
            cx.notify(view);
        });
    }

    fn draw(&mut self) {
        self.cx.run_until_parked();
    }

    fn top(&self) -> (usize, Pixels) {
        let top = self.state().logical_scroll_top();
        (top.item_ix, top.offset_in_item)
    }

    fn row_top(&self, row: usize) -> Option<Pixels> {
        let state = self.state();
        let viewport = state.viewport_bounds().top();
        state.bounds_for_item(row).map(|row| row.top() - viewport)
    }

    fn rest_at_end(&mut self) {
        self.feed.borrow().jump_to_end();
        self.cx.update(|window, _| window.refresh());
        self.cx.run_until_parked();
    }

    fn frame(&mut self) {
        self.cx.executor().advance_clock(FRAME);
        self.cx.update(|window, cx| window.simulate_next_frame(cx));
        self.cx.run_until_parked();
    }

    fn finish(&mut self) {
        let frames = GLIDE.as_nanos() / FRAME.as_nanos() + 4;
        for _ in 0..frames {
            self.frame();
        }
        assert!(
            !self.feed.borrow().glide().is_running(),
            "the glide lands within {frames} frames"
        );
        self.frame();
    }

    fn rest_at(&mut self, offset: ListOffset) {
        self.state().scroll_to(offset);
        self.cx.update(|window, _| window.refresh());
        self.cx.run_until_parked();
    }

    fn landing_without_motion(&mut self, from: ListOffset, target: GlideTarget) -> Pixels {
        self.rest_at(from);
        self.cx.update(|_, cx| cx.set_reduce_motion(true));
        self.start(target);
        self.frame();
        self.frame();
        self.cx.update(|_, cx| cx.set_reduce_motion(false));
        self.scrolled()
    }
}

fn top_of(row: usize) -> Pixels {
    px(row as f32 * ROW)
}

fn row(row: usize) -> GlideTarget {
    GlideTarget::Row { row, inset: INSET }
}

fn at(item_ix: usize) -> ListOffset {
    ListOffset {
        item_ix,
        offset_in_item: px(0.),
    }
}

#[gpui::test]
fn a_glide_passes_strictly_between_and_lands_where_the_jump_lands(cx: &mut TestAppContext) {
    let mut glider = glider(cx, 2000.);
    let jumped = glider.landing_without_motion(at(10), row(16));
    assert_eq!(jumped, top_of(16) - INSET);
    glider.rest_at(at(10));
    glider.start(row(16));
    glider.frame();
    let moving = glider.scrolled();
    assert!(
        moving > top_of(10) && moving < jumped,
        "one frame in sits between {:?} and {jumped:?}: {moving:?}",
        top_of(10)
    );
    let mut last = moving;
    for _ in 0..4 {
        glider.frame();
        let now = glider.scrolled();
        assert!(now > last && now < jumped, "{last:?} then {now:?}");
        last = now;
    }
    glider.finish();
    assert_eq!(glider.scrolled(), jumped);
}

#[gpui::test]
fn a_click_during_a_glide_retargets_from_where_it_is_without_jumping_back(cx: &mut TestAppContext) {
    let mut glider = glider(cx, 2000.);
    let upper = glider.landing_without_motion(at(20), row(18));
    glider.rest_at(at(20));
    glider.start(row(26));
    for _ in 0..4 {
        glider.frame();
    }
    let turned = glider.scrolled();
    assert!(turned > top_of(20));
    glider.start(row(18));
    assert_eq!(
        glider.scrolled(),
        turned,
        "a retarget within reach does not jump"
    );
    glider.frame();
    let back = glider.scrolled();
    assert!(
        back < turned && back > upper,
        "the retarget leaves {turned:?} toward {upper:?}: {back:?}"
    );
    glider.finish();
    assert_eq!(glider.scrolled(), upper);
}

#[gpui::test]
fn a_wheel_during_a_glide_cancels_it_and_the_wheel_wins(cx: &mut TestAppContext) {
    let mut glider = glider(cx, 2000.);
    glider.rest_at(at(10));
    glider.start(row(17));
    for _ in 0..3 {
        glider.frame();
    }
    let gliding = glider.scrolled();
    glider.cx.simulate_event(ScrollWheelEvent {
        position: point(px(100.), px(100.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(30.))),
        ..Default::default()
    });
    glider.cx.run_until_parked();
    let wheeled = glider.scrolled();
    assert_eq!(wheeled, gliding - px(30.));
    assert!(!glider.feed.borrow().glide().is_running());
    glider.finish();
    assert_eq!(glider.scrolled(), wheeled, "the cancelled glide stays put");
}

#[gpui::test]
fn reduced_motion_jumps_as_before(cx: &mut TestAppContext) {
    let mut glider = glider(cx, 2000.);
    glider.rest_at(at(10));
    glider.cx.update(|_, cx| cx.set_reduce_motion(true));
    glider.start(row(60));
    assert!(!glider.feed.borrow().glide().is_running());
    assert_eq!(glider.top(), (60, px(0.)));
    glider.frame();
    glider.frame();
    assert_eq!(glider.scrolled(), top_of(60) - INSET);
    glider.start(GlideTarget::End);
    assert!(glider.feed.borrow().is_following());
}

#[gpui::test]
fn a_far_target_first_jumps_to_one_viewport_short_on_its_approach_side(cx: &mut TestAppContext) {
    let mut glider = glider(cx, 20_000.);
    let below = top_of(120) - INSET;
    glider.rest_at(at(10));
    glider.start(row(120));
    assert_eq!(below - glider.scrolled(), px(VIEWPORT));
    glider.frame();
    assert!(glider.scrolled() > below - px(VIEWPORT) && glider.scrolled() < below);
    glider.finish();
    assert_eq!(glider.scrolled(), below);

    let above = top_of(30) - INSET;
    glider.start(row(30));
    assert_eq!(glider.scrolled() - above, px(VIEWPORT));
    glider.frame();
    assert!(glider.scrolled() < above + px(VIEWPORT) && glider.scrolled() > above);
    glider.finish();
    assert_eq!(glider.scrolled(), above);
}

#[gpui::test]
fn targets_among_rows_never_drawn_land_where_the_jump_lands(cx: &mut TestAppContext) {
    let mut glider = glider(cx, 100.);
    glider.rest_at_end();
    glider.start(row(150));
    glider.draw();
    let start = glider
        .row_top(150)
        .expect("the far row is laid out at once");
    assert!(
        start >= INSET - px(VIEWPORT) && start < INSET,
        "a target far above starts within one viewport below its landing: {start:?}"
    );
    glider.frame();
    assert!(glider.row_top(150).is_none_or(|top| top < INSET));
    glider.finish();
    assert_eq!(glider.row_top(150), Some(INSET));
    let glided = glider.top();
    glider.rest_at_end();
    let end = glider.state().logical_scroll_top();
    glider.landing_without_motion(end, row(150));
    assert_eq!(glider.top(), glided);

    glider.rest_at(at(0));
    glider.start(row(190));
    glider.finish();
    assert_eq!(glider.row_top(190), Some(INSET));
    let glided = glider.top();
    glider.landing_without_motion(at(0), row(190));
    assert_eq!(glider.top(), glided);
}

#[gpui::test]
fn jump_to_latest_glides_to_the_end_and_follows_again(cx: &mut TestAppContext) {
    let mut glider = glider(cx, 20_000.);
    let end = top_of(ROWS) - px(VIEWPORT);
    glider.rest_at(at(150));
    assert!(!glider.feed.borrow().is_following());
    glider.start(GlideTarget::End);
    assert_eq!(end - glider.scrolled(), px(VIEWPORT));
    glider.frame();
    assert!(glider.scrolled() > end - px(VIEWPORT) && glider.scrolled() < end);
    assert!(!glider.feed.borrow().is_following());
    glider.finish();
    assert_eq!(glider.scrolled(), end);
    assert!(glider.feed.borrow().is_following());
}
