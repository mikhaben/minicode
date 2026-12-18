use std::time::{Duration, Instant};

use gpui::{
    App, Hsla, IntoElement, ParentElement, Pixels, RenderOnce, Styled, Window, div,
    linear_color_stop, linear_gradient, relative,
};

use crate::motion::{self, CubicBezier, Rate};
use crate::transition::mix;

pub const REVEAL_LIGHT: Duration = Duration::from_millis(2600);
const RISE: Duration = Duration::from_millis(180);
const HELD_UNTIL: Duration = Duration::from_millis(1200);
const SWEEP: Duration = Duration::from_millis(1100);
const SWEEP_FADES_FROM: f32 = 0.8;
const TINT: f32 = 0.08;
const BAND: f32 = 0.32;
const BAND_WIDTH: f32 = 0.45;
const EASE: CubicBezier = CubicBezier::new(0.22, 1., 0.36, 1.);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RevealPose {
    pub glow: f32,
    pub band: Option<Band>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub left: f32,
    pub opacity: f32,
}

fn share(elapsed: Duration, of: Duration) -> f32 {
    (elapsed.as_secs_f32() / of.as_secs_f32()).clamp(0., 1.)
}

pub fn reveal_pose(elapsed: Duration, moving: bool) -> RevealPose {
    if elapsed >= REVEAL_LIGHT {
        return RevealPose {
            glow: 0.,
            band: None,
        };
    }
    if !moving {
        return RevealPose {
            glow: 1.,
            band: None,
        };
    }
    let glow = if elapsed < RISE {
        share(elapsed, RISE)
    } else if elapsed < HELD_UNTIL {
        1.
    } else {
        1. - EASE.at(share(elapsed - HELD_UNTIL, REVEAL_LIGHT - HELD_UNTIL))
    };
    let band = (elapsed < SWEEP).then(|| {
        let progress = share(elapsed, SWEEP);
        Band {
            left: -BAND_WIDTH + EASE.at(progress) * (1. + BAND_WIDTH),
            opacity: if progress > SWEEP_FADES_FROM {
                1. - (progress - SWEEP_FADES_FROM) / (1. - SWEEP_FADES_FROM)
            } else {
                1.
            },
        }
    });
    RevealPose { glow, band }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RevealLit {
    pub since: Instant,
    pub accent: Hsla,
}

impl RevealLit {
    fn pose(self, cx: &App) -> RevealPose {
        let elapsed = cx
            .background_executor()
            .now()
            .saturating_duration_since(self.since);
        reveal_pose(elapsed, motion::still(cx).is_none())
    }

    pub fn ink(self, ink: Hsla, cx: &App) -> Hsla {
        mix(ink, self.accent, self.pose(cx).glow)
    }

    pub fn layer(self, radius: Pixels) -> RevealLight {
        RevealLight { lit: self, radius }
    }
}

#[derive(IntoElement)]
pub struct RevealLight {
    lit: RevealLit,
    radius: Pixels,
}

impl RenderOnce for RevealLight {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let elapsed = cx
            .background_executor()
            .now()
            .saturating_duration_since(self.lit.since);
        let moving = elapsed < REVEAL_LIGHT && motion::request(Rate::Smooth, window, cx).is_ok();
        let pose = reveal_pose(elapsed, moving);
        let accent = self.lit.accent;
        div()
            .absolute()
            .inset_0()
            .rounded(self.radius)
            .overflow_hidden()
            .bg(accent.opacity(TINT * pose.glow))
            .children(pose.band.map(|band| {
                let peak = accent.opacity(BAND * band.opacity);
                let clear = accent.opacity(0.);
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(relative(band.left))
                    .w(relative(BAND_WIDTH))
                    .flex()
                    .child(div().flex_1().bg(linear_gradient(
                        90.,
                        linear_color_stop(clear, 0.),
                        linear_color_stop(peak, 1.),
                    )))
                    .child(div().flex_1().bg(linear_gradient(
                        90.,
                        linear_color_stop(peak, 0.),
                        linear_color_stop(clear, 1.),
                    )))
            }))
    }
}
