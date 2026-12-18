use std::time::{Duration, Instant};

use gpui::{App, ElementId, Hsla, Rgba, Window};
use minicode_theme::MOTION;

use crate::motion::{self, CubicBezier, Still};

pub mod ease {
    use super::CubicBezier;
    use minicode_theme::MOTION;

    pub const TAILWIND: CubicBezier = CubicBezier::new(0.4, 0., 0.2, 1.);
    pub const THEME: CubicBezier = CubicBezier::new(
        MOTION.ease[0],
        MOTION.ease[1],
        MOTION.ease[2],
        MOTION.ease[3],
    );
    pub const CSS: CubicBezier = CubicBezier::new(0.25, 0.1, 0.25, 1.);
    pub const LINEAR: CubicBezier = CubicBezier::new(0., 0., 1., 1.);

    pub const fn of(points: [f32; 4]) -> CubicBezier {
        CubicBezier::new(points[0], points[1], points[2], points[3])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reduced {
    Animates,
    Jumps,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transition {
    pub duration: Duration,
    pub ease: CubicBezier,
    pub reduced: Reduced,
}

impl Transition {
    pub const fn new(duration: Duration, ease: CubicBezier) -> Self {
        Self {
            duration,
            ease,
            reduced: Reduced::Animates,
        }
    }

    pub const fn still_when_reduced(self) -> Self {
        Self {
            reduced: Reduced::Jumps,
            ..self
        }
    }

    pub fn progress(self, elapsed: Duration) -> f32 {
        if self.duration.is_zero() {
            return 1.;
        }
        (elapsed.as_secs_f32() / self.duration.as_secs_f32()).min(1.)
    }

    fn moves(self, cx: &App) -> bool {
        match motion::still(cx) {
            None => true,
            Some(Still::Capture) => false,
            Some(Still::Reduced) => self.reduced == Reduced::Animates,
        }
    }
}

pub const TAILWIND: Transition = Transition::new(Duration::from_millis(150), ease::TAILWIND);

pub const FEEDBACK: Transition = Transition::new(MOTION.quick, ease::THEME).still_when_reduced();

pub const SORT: Transition = Transition::new(MOTION.quick, ease::THEME).still_when_reduced();

#[derive(Clone, Copy, Debug, PartialEq)]
struct Tween<T> {
    from: T,
    to: T,
    start: Instant,
}

trait Blend: Copy + PartialEq + 'static {
    fn blend(from: Self, to: Self, share: f32) -> Self;
}

impl Blend for f32 {
    fn blend(from: f32, to: f32, share: f32) -> f32 {
        from + (to - from) * share
    }
}

impl Blend for Hsla {
    fn blend(from: Hsla, to: Hsla, share: f32) -> Hsla {
        mix(from, to, share)
    }
}

impl<T: Blend> Tween<T> {
    fn at(self, now: Instant, transition: Transition) -> (T, bool) {
        let progress = transition.progress(now.saturating_duration_since(self.start));
        (
            T::blend(self.from, self.to, transition.ease.at(progress)),
            progress >= 1.,
        )
    }
}

pub fn mix(from: Hsla, to: Hsla, share: f32) -> Hsla {
    let (from, to) = (from.to_rgb(), to.to_rgb());
    let alpha = from.a + (to.a - from.a) * share;
    if alpha <= 0. {
        return Rgba {
            r: 0.,
            g: 0.,
            b: 0.,
            a: 0.,
        }
        .into();
    }
    let channel = |a: f32, b: f32| (a * from.a + (b * to.a - a * from.a) * share) / alpha;
    Rgba {
        r: channel(from.r, to.r),
        g: channel(from.g, to.g),
        b: channel(from.b, to.b),
        a: alpha,
    }
    .into()
}

fn tween<T: Blend>(
    id: ElementId,
    target: T,
    transition: Transition,
    window: &mut Window,
    cx: &mut App,
) -> T {
    let now = cx.background_executor().now();
    let state = window.use_keyed_state(id, cx, |_, _| Tween {
        from: target,
        to: target,
        start: now,
    });
    let mut tween = *state.read(cx);
    if tween.to != target {
        tween = Tween {
            from: tween.at(now, transition).0,
            to: target,
            start: now,
        };
        state.update(cx, |stored, _| *stored = tween);
    }
    let (at, done) = tween.at(now, transition);
    if done || !transition.moves(cx) {
        return target;
    }
    window.request_animation_frame();
    at
}

pub fn color(
    id: impl Into<ElementId>,
    target: Hsla,
    transition: Transition,
    window: &mut Window,
    cx: &mut App,
) -> Hsla {
    tween(id.into(), target, transition, window, cx)
}

pub fn value(
    id: impl Into<ElementId>,
    target: f32,
    transition: Transition,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    tween(id.into(), target, transition, window, cx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fade_from_transparent_keeps_the_target_hue_and_ramps_only_alpha() {
        let fill: Hsla = Rgba {
            r: 0.2,
            g: 0.4,
            b: 0.6,
            a: 0.5,
        }
        .into();
        let clear: Hsla = Rgba {
            r: 0.,
            g: 0.,
            b: 0.,
            a: 0.,
        }
        .into();
        let half = mix(clear, fill, 0.5).to_rgb();
        assert!((half.a - 0.25).abs() < 1e-4, "{half:?}");
        assert!(
            (half.r - 0.2).abs() < 1e-3 && (half.b - 0.6).abs() < 1e-3,
            "{half:?}"
        );
    }

    #[test]
    fn the_curves_match_an_independent_bisection_of_their_css_cubic_beziers() {
        let samples = [0.1, 0.25, 1. / 3., 0.5, 0.75, 0.9];
        let cases = [
            (
                ease::TAILWIND,
                [0.0259, 0.2366, 0.4573, 0.7756, 0.9594, 0.9944],
            ),
            (
                ease::THEME,
                [0.4011, 0.7649, 0.8667, 0.9614, 0.9969, 0.9998],
            ),
            (
                ease::of([0.34, 1.4, 0.64, 1.]),
                [0.3653, 0.7487, 0.8855, 1.0283, 1.0387, 1.0088],
            ),
        ];
        for (curve, expected) in cases {
            for (x, want) in samples.iter().zip(expected) {
                let got = curve.at(*x);
                assert!(
                    (got - want).abs() < 1e-3,
                    "{curve:?} at {x}: {got} != {want}"
                );
            }
        }
    }
}
