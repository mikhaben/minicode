use std::time::Duration;

use gpui::{
    AnyElement, Bounds, Context, Entity, IntoElement, ParentElement, Pixels, Render, Styled,
    TestAppContext, VisualTestContext, Window, div, point, px, size,
};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::orb::{HOLD, MORPH, Orb, OrbState, OrbTrack, TRACKS_STARTED, layer, layer_root};

const SLOT: f32 = 34.;
const REST: f32 = 24.;
const PILL_SLOT: f32 = 14.;
const PAD: f32 = 8.;

struct Kept {
    track: OrbTrack,
    state: OrbState,
    slot: f32,
    rest: Option<f32>,
    then_idle: bool,
    shown: bool,
    hosted: bool,
}

impl Render for Kept {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let orb = Orb::new("kept")
            .state(self.state)
            .size(px(self.slot))
            .track(self.track.clone());
        let orb = match self.rest {
            Some(rest) => orb.rest_size(px(rest)),
            None => orb,
        };
        let orb = if self.then_idle { orb.then_idle() } else { orb };
        let row = div().flex().p(px(PAD)).children(self.shown.then_some(orb));
        let page: AnyElement = if self.hosted {
            layer("orbs", layer_root(row)).into_any_element()
        } else {
            row.into_any_element()
        };
        div().size_full().child(page)
    }
}

fn open(
    cx: &mut TestAppContext,
    state: OrbState,
    hosted: bool,
) -> (Entity<Kept>, &mut VisualTestContext) {
    cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
    let (view, cx) = cx.add_window_view(|_, _| Kept {
        track: OrbTrack::default(),
        state,
        slot: SLOT,
        rest: Some(REST),
        then_idle: false,
        shown: true,
        hosted,
    });
    cx.run_until_parked();
    (view, cx)
}

fn set(view: &Entity<Kept>, cx: &mut VisualTestContext, change: impl FnOnce(&mut Kept)) {
    view.update(cx, |kept, cx| {
        change(kept);
        cx.notify();
    });
    cx.run_until_parked();
}

fn wait(cx: &mut VisualTestContext, seconds: f64) {
    cx.executor()
        .advance_clock(Duration::from_secs_f64(seconds));
    cx.run_until_parked();
}

fn running(cx: &mut VisualTestContext) -> bool {
    cx.update(|_, cx| minicode_ui::motion::running(cx))
}

fn square(side: f32) -> Bounds<Pixels> {
    let slot = Bounds::new(point(px(PAD), px(PAD)), size(px(SLOT), px(SLOT)));
    Bounds::centered_at(slot.center(), size(px(side), px(side)))
}

fn pill_slot() -> Bounds<Pixels> {
    Bounds::new(point(px(PAD), px(PAD)), size(px(PILL_SLOT), px(PILL_SLOT)))
}

fn painted(cx: &mut VisualTestContext) -> Bounds<Pixels> {
    let near = Bounds::new(point(px(0.), px(0.)), size(px(SLOT * 2.), px(SLOT * 2.)));
    cx.update(|window, _| {
        let scale = window.scale_factor();
        window
            .painted_quads()
            .iter()
            .map(|quad| {
                Bounds::new(
                    point(
                        px(quad.bounds.origin.x.0 / scale),
                        px(quad.bounds.origin.y.0 / scale),
                    ),
                    size(
                        px(quad.bounds.size.width.0 / scale),
                        px(quad.bounds.size.height.0 / scale),
                    ),
                )
            })
            .filter(|quad| quad.intersects(&near))
            .reduce(|a, b| a.union(&b))
            .expect("the orb paints its dots")
    })
}

fn inside(inner: Bounds<Pixels>, outer: Bounds<Pixels>) -> bool {
    inner.left() >= outer.left() - px(0.5)
        && inner.right() <= outer.right() + px(0.5)
        && inner.top() >= outer.top() - px(0.5)
        && inner.bottom() <= outer.bottom() + px(0.5)
}

fn tracks_started() -> u32 {
    gpui::frame_stats::take()
        .counters
        .into_iter()
        .find_map(|(name, count)| (name == TRACKS_STARTED).then_some(count))
        .unwrap_or(0)
}

#[gpui::test]
fn under_reduced_motion_a_kept_orb_that_turns_done_holds_it_then_rests(cx: &mut TestAppContext) {
    cx.update(|cx| cx.set_reduce_motion(true));
    for hosted in [false, true] {
        let (view, cx) = open(cx, OrbState::Working, hosted);
        assert!(
            !running(cx),
            "hosted {hosted}: a still working orb asks for no frame"
        );
        set(&view, cx, |kept| {
            kept.state = OrbState::Done;
            kept.then_idle = true;
        });
        assert!(
            running(cx),
            "hosted {hosted}: the Done hold needs a frame when it ends"
        );
        wait(cx, HOLD + 0.5);
        assert!(
            !running(cx),
            "hosted {hosted}: after the hold the orb holds still"
        );
        let rested = painted(cx);
        assert!(
            inside(rested, square(REST)),
            "hosted {hosted}: the orb ends at its idle rest: {rested:?}"
        );
    }
}

#[gpui::test]
fn a_kept_orb_moved_into_a_smaller_slot_draws_at_that_slot_at_once(cx: &mut TestAppContext) {
    for hosted in [false, true] {
        let (view, cx) = open(cx, OrbState::Working, hosted);
        wait(cx, 1.);
        set(&view, cx, |kept| {
            kept.slot = PILL_SLOT;
            kept.rest = None;
        });
        let moved = painted(cx);
        assert!(
            inside(moved, pill_slot()),
            "hosted {hosted}: the orb fits its new 14 px slot in the first frame: {moved:?}"
        );
    }
}

#[gpui::test]
fn a_kept_orb_shown_again_after_a_turn_away_draws_its_new_state_at_once(cx: &mut TestAppContext) {
    gpui::frame_stats::enable();
    for hosted in [false, true] {
        tracks_started();
        let (view, cx) = open(cx, OrbState::Working, hosted);
        assert!(
            tracks_started() >= 1,
            "hosted {hosted}: the first draw starts the track"
        );
        wait(cx, 1.);
        set(&view, cx, |kept| kept.shown = false);
        set(&view, cx, |kept| kept.state = OrbState::Reading);
        wait(cx, MORPH + 0.1);
        set(&view, cx, |kept| kept.shown = true);
        wait(cx, MORPH / 2.);
        let back = painted(cx);
        wait(cx, MORPH);
        let settled = painted(cx);
        assert!(
            back.size.width >= settled.size.width * 0.9,
            "hosted {hosted}: the returning orb is already open in its new state: {back:?} then {settled:?}"
        );
        assert_eq!(
            tracks_started(),
            0,
            "hosted {hosted}: the kept track carries on"
        );
        set(&view, cx, |kept| kept.state = OrbState::Editing);
        wait(cx, MORPH / 2.);
        let morphing = painted(cx);
        wait(cx, MORPH);
        let open = painted(cx);
        assert!(
            morphing.size.width >= open.size.width * 0.5,
            "hosted {hosted}: a change on screen morphs in place instead of turning edge-on: {morphing:?} then {open:?}"
        );
    }
}
