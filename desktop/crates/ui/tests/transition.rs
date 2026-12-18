use std::time::Duration;

use gpui::{
    Context, Hsla, InteractiveElement, IntoElement, Modifiers, ParentElement, Render, Styled,
    TestAppContext, VisualTestContext, Window, div, point, px,
};
use minicode_theme::{DEFAULT_APPEARANCE, MiniMode, derive_theme, minibot_tokens};
use minicode_ui::controls::{MINIBOT_KNOB, MINIBOT_TRACK, Toggle, ToggleLook};
use minicode_ui::motion::CubicBezier;
use minicode_ui::transition::{self, Transition, ease, mix};

const FRAME: Duration = Duration::from_micros(16_667);
const DEVICE_PIXEL: f32 = 0.5;

struct Switch {
    on: bool,
    look: ToggleLook,
}

impl Render for Switch {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        div().size_full().child(
            Toggle::new("switch", "Sounds", self.on, self.look.clone()).on_change(
                move |on, _, cx| {
                    entity.update(cx, |host, cx| {
                        host.on = on;
                        cx.notify();
                    })
                },
            ),
        )
    }
}

struct Probe {
    target: f32,
    motion: Transition,
}

impl Render for Probe {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = transition::value("probe", self.target, self.motion, window, cx);
        div()
            .size_full()
            .child(div().debug_selector(|| "probe".into()).h_1().w(px(width)))
    }
}

fn open(look: ToggleLook, reduce_motion: bool, cx: &mut TestAppContext) -> &mut VisualTestContext {
    cx.update(|cx| cx.set_reduce_motion(reduce_motion));
    let (_, cx) = cx.add_window_view(move |_, _| Switch { on: false, look });
    cx.run_until_parked();
    cx
}

fn flip(cx: &mut VisualTestContext) {
    let track = cx.debug_bounds("switch").expect("the switch");
    cx.simulate_click(track.center(), Modifiers::none());
    cx.run_until_parked();
}

fn frame(cx: &mut VisualTestContext, elapsed: Duration) -> usize {
    cx.executor().advance_clock(elapsed);
    let asked = cx.update(|window, cx| window.simulate_next_frame(cx));
    cx.run_until_parked();
    asked
}

fn frames_asked(cx: &mut VisualTestContext) -> usize {
    cx.update(|window, cx| window.simulate_next_frame(cx))
}

struct Painted {
    knob_left: f32,
    knob: Hsla,
    track: Hsla,
}

fn painted(look: &ToggleLook, cx: &mut VisualTestContext) -> Painted {
    let bounds = cx.debug_bounds("switch").expect("the switch");
    cx.update(|window, _| {
        let scale = window.scale_factor();
        let quads = window.painted_quads();
        let unscale = |value: gpui::ScaledPixels| value.0 / scale;
        let fill = |quad: &gpui::Quad| quad.background.as_solid().expect("a solid fill");
        let track = quads
            .iter()
            .find(|quad| {
                (unscale(quad.bounds.size.width) - f32::from(look.width)).abs() < 0.01
                    && (unscale(quad.bounds.origin.x) - f32::from(bounds.left())).abs() < 0.01
            })
            .expect("the track is painted");
        let knob = quads
            .iter()
            .find(|quad| {
                (unscale(quad.bounds.size.width) - f32::from(look.knob)).abs() < 0.01
                    && bounds.contains(&point(
                        px(unscale(quad.bounds.origin.x) + 1.),
                        px(unscale(quad.bounds.origin.y) + 1.),
                    ))
            })
            .expect("the knob is painted");
        Painted {
            knob_left: unscale(knob.bounds.origin.x) - f32::from(bounds.left()),
            knob: fill(knob),
            track: fill(track),
        }
    })
}

fn css_at(curve: CubicBezier, duration: Duration, elapsed: Duration) -> f32 {
    curve.at(elapsed.as_secs_f32() / duration.as_secs_f32())
}

fn assert_within_a_frame(
    what: &str,
    got: f32,
    from: f32,
    to: f32,
    curve: CubicBezier,
    duration: Duration,
    elapsed: Duration,
) {
    let at = |when: Duration| from + (to - from) * css_at(curve, duration, when);
    let (early, late) = (
        at(elapsed.saturating_sub(FRAME)),
        at((elapsed + FRAME).min(duration)),
    );
    let (low, high) = (
        early.min(late) - DEVICE_PIXEL,
        early.max(late) + DEVICE_PIXEL,
    );
    assert!(
        got >= low && got <= high,
        "{what} at {elapsed:?}: {got}, CSS {low}..{high} (exact {})",
        at(elapsed)
    );
}

fn distance(a: Hsla, b: Hsla) -> f32 {
    let (a, b) = (a.to_rgb(), b.to_rgb());
    (a.r - b.r)
        .abs()
        .max((a.g - b.g).abs())
        .max((a.b - b.b).abs())
        .max((a.a - b.a).abs())
}

fn rest(look: &ToggleLook, on: bool) -> f32 {
    f32::from(if on {
        look.width - look.knob - look.inset
    } else {
        look.inset
    })
}

fn sample_every_frame(look: &ToggleLook, cx: &mut VisualTestContext) -> Vec<f32> {
    let (from, to) = (rest(look, false), rest(look, true));
    let longest = look.knob_motion.duration.max(look.track_motion.duration);
    let mut lefts = Vec::new();
    let mut elapsed = Duration::ZERO;
    flip(cx);
    while elapsed < longest {
        elapsed += FRAME;
        assert!(
            frame(cx, FRAME) > 0,
            "the frame before {elapsed:?} asked for no next frame"
        );
        let now = painted(look, cx);
        assert_within_a_frame(
            "the knob",
            now.knob_left,
            from,
            to,
            look.knob_motion.ease,
            look.knob_motion.duration,
            elapsed,
        );
        let share = css_at(look.track_motion.ease, look.track_motion.duration, elapsed);
        let expected = mix(look.track_off, look.track_on, share);
        let early = mix(
            look.track_off,
            look.track_on,
            css_at(
                look.track_motion.ease,
                look.track_motion.duration,
                elapsed.saturating_sub(FRAME),
            ),
        );
        assert!(
            distance(now.track, expected) <= distance(early, expected) + 0.01,
            "the track at {elapsed:?}: {:?}, CSS {:?}",
            now.track,
            expected
        );
        assert_eq!(
            now.knob, look.knob_on,
            "the knob colour does not transition"
        );
        lefts.push(now.knob_left);
    }
    assert_eq!(painted(look, cx).knob_left, to);
    assert_eq!(frames_asked(cx), 0, "a settled toggle asks for no frame");
    lefts
}

mod transition_motion {
    use super::*;

    #[gpui::test]
    fn the_minicode_toggle_follows_tailwinds_default_transition_every_frame(
        cx: &mut TestAppContext,
    ) {
        let look = ToggleLook::minicode(&derive_theme(&DEFAULT_APPEARANCE));
        assert_eq!(look.knob_motion, transition::TAILWIND);
        assert_eq!(look.track_motion, transition::TAILWIND);
        let cx = open(look.clone(), false, cx);
        let lefts = sample_every_frame(&look, cx);
        assert!(lefts.len() >= 9, "{lefts:?}");
        assert!(
            lefts[1] < 6.,
            "two frames in, the knob is a fifth of the way, as React's is: {lefts:?}"
        );
    }

    #[gpui::test]
    fn the_minibot_switch_springs_its_knob_past_its_rest_and_eases_its_track(
        cx: &mut TestAppContext,
    ) {
        let look = ToggleLook::minibot(&minibot_tokens(MiniMode::Night));
        assert_eq!(look.knob_motion.duration, MINIBOT_KNOB);
        assert_eq!(look.track_motion.duration, MINIBOT_TRACK);
        let cx = open(look.clone(), false, cx);
        let lefts = sample_every_frame(&look, cx);
        let resting = rest(&look, true);
        assert!(
            lefts.iter().any(|left| *left > resting + 0.5),
            "the spring never overshot {resting}: {lefts:?}"
        );
    }

    #[gpui::test]
    fn reduced_motion_keeps_the_toggle_sliding_as_react_has_no_reduce_rule_for_it(
        cx: &mut TestAppContext,
    ) {
        let look = ToggleLook::minicode(&derive_theme(&DEFAULT_APPEARANCE));
        let cx = open(look.clone(), true, cx);
        sample_every_frame(&look, cx);
    }

    #[gpui::test]
    fn a_capture_lands_the_toggle_at_once_and_asks_for_no_frame(cx: &mut TestAppContext) {
        cx.update(minicode_ui::screenshot::enter_capture_mode);
        let look = ToggleLook::minicode(&derive_theme(&DEFAULT_APPEARANCE));
        let cx = open(look.clone(), false, cx);
        flip(cx);
        assert_eq!(painted(&look, cx).knob_left, rest(&look, true));
        assert_eq!(painted(&look, cx).track, look.track_on);
        assert_eq!(frames_asked(cx), 0);
    }

    fn probe(
        motion: Transition,
        reduce_motion: bool,
        cx: &mut TestAppContext,
    ) -> (gpui::Entity<Probe>, &mut VisualTestContext) {
        cx.update(|cx| cx.set_reduce_motion(reduce_motion));
        let (view, cx) = cx.add_window_view(move |_, _| Probe { target: 0., motion });
        cx.run_until_parked();
        view.update(cx, |probe, cx| {
            probe.target = 100.;
            cx.notify();
        });
        cx.run_until_parked();
        (view, cx)
    }

    fn width(cx: &mut VisualTestContext) -> f32 {
        f32::from(cx.debug_bounds("probe").expect("the probe").size.width)
    }

    fn assert_near(got: f32, want: f32) {
        assert!((got - want).abs() < 0.01, "{got} != {want}");
    }

    #[gpui::test]
    fn a_transition_still_under_reduced_motion_jumps_and_asks_for_no_frame(
        cx: &mut TestAppContext,
    ) {
        let (_, cx) = probe(transition::FEEDBACK, true, cx);
        assert_near(width(cx), 100.);
        assert_eq!(frames_asked(cx), 0);
    }

    #[gpui::test]
    fn a_retarget_midway_starts_from_where_the_value_is(cx: &mut TestAppContext) {
        let motion = Transition::new(Duration::from_millis(150), ease::LINEAR);
        let (view, cx) = probe(motion, false, cx);
        frame(cx, Duration::from_millis(75));
        assert_near(width(cx), 50.);
        view.update(cx, |probe, cx| {
            probe.target = 0.;
            cx.notify();
        });
        cx.run_until_parked();
        assert_near(width(cx), 50.);
        frame(cx, Duration::from_millis(75));
        assert_near(width(cx), 25.);
        frame(cx, Duration::from_millis(75));
        assert_near(width(cx), 0.);
        assert_eq!(frames_asked(cx), 0);
    }
}
