use std::time::Duration;

use gpui::{
    AnyElement, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, div, px,
};

use crate::motion::{self, CubicBezier, Pose, Rate};

pub const DOT: f32 = 6.;
pub const RING: f32 = 1.5;
pub const PULSE_PERIOD: Duration = Duration::from_secs(2);
pub const PULSE_LOW: f32 = 0.5;
const PULSE_EASE: CubicBezier = CubicBezier::new(0.4, 0., 0.6, 1.);

pub fn pulse_opacity(phase: f32) -> f32 {
    let (from, to, progress) = if phase < 0.5 {
        (1., PULSE_LOW, phase * 2.)
    } else {
        (PULSE_LOW, 1., (phase - 0.5) * 2.)
    };
    from + (to - from) * PULSE_EASE.at(progress)
}

pub fn pose_opacity(pose: Pose) -> f32 {
    match pose {
        Pose::Moving(phase) => pulse_opacity(phase),
        Pose::Still(_) => 1.,
    }
}

pub fn status_dot(id: impl Into<SharedString>, ink: Hsla, ring: Hsla, pulsing: bool) -> AnyElement {
    let id = id.into();
    let selector = id.clone();
    let dot = move |opacity: f32| {
        div()
            .debug_selector(move || selector.to_string())
            .absolute()
            .bottom(px(-1. - RING))
            .right(px(-2. - RING))
            .size(px(DOT + 2. * RING))
            .rounded_full()
            .bg(ring)
            .flex()
            .items_center()
            .justify_center()
            .child(div().size(px(DOT)).rounded_full().bg(ink).opacity(opacity))
    };
    if pulsing {
        motion::looping(id, PULSE_PERIOD, Rate::Smooth, move |pose| {
            dot(pose_opacity(pose))
        })
        .into_any_element()
    } else {
        dot(1.).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pulse_dims_to_half_at_mid_period_and_comes_back() {
        assert_eq!(pulse_opacity(0.), 1.);
        assert_eq!(pulse_opacity(0.5), PULSE_LOW);
        assert!((pulse_opacity(0.999) - 1.).abs() < 0.01);
        assert!(pulse_opacity(0.25) < 1. && pulse_opacity(0.25) > PULSE_LOW);
        assert_eq!(pose_opacity(Pose::Still(motion::Still::Reduced)), 1.);
    }
}
