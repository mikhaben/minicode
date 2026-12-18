use std::time::Duration;

use minicode_ui::motion::{CubicBezier, Pose};

pub const DOT_PERIOD: Duration = Duration::from_millis(1200);
pub const DOT_DELAYS: [Duration; 3] = [
    Duration::ZERO,
    Duration::from_millis(150),
    Duration::from_millis(300),
];
pub const LOOK_PERIOD: Duration = Duration::from_millis(1600);
pub const SHEEN_PERIOD: Duration = Duration::from_millis(1800);
const DOT_LOW: f32 = 0.25;
const DOT_RISE: f32 = 2.;
const LOOK_REACH: f32 = 2.2;
const FACE_VIEWBOX: f32 = 100.;
const CSS_EASE: CubicBezier = CubicBezier::new(0.25, 0.1, 0.25, 1.);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DotPose {
    pub opacity: f32,
    pub rise: f32,
}

pub const DOT_AT_REST: DotPose = DotPose {
    opacity: 1.,
    rise: 0.,
};

fn delayed(phase: f32, delay: Duration, period: Duration) -> f32 {
    (phase - delay.as_secs_f32() / period.as_secs_f32()).rem_euclid(1.)
}

pub fn dot(pose: Pose, index: usize) -> DotPose {
    let Pose::Moving(phase) = pose else {
        return DOT_AT_REST;
    };
    let t = delayed(phase, DOT_DELAYS[index], DOT_PERIOD);
    let height = if t < 0.4 {
        CSS_EASE.at(t / 0.4)
    } else if t < 0.8 {
        1. - CSS_EASE.at((t - 0.4) / 0.4)
    } else {
        0.
    };
    DotPose {
        opacity: DOT_LOW + (1. - DOT_LOW) * height,
        rise: DOT_RISE * height,
    }
}

pub fn look(pose: Pose, ease: [f32; 4], face: f32) -> f32 {
    let Pose::Moving(t) = pose else {
        return 0.;
    };
    let ease = CubicBezier::new(ease[0], ease[1], ease[2], ease[3]);
    let reach = if t < 0.3 {
        -LOOK_REACH * ease.at(t / 0.3)
    } else if t < 0.65 {
        -LOOK_REACH + 2. * LOOK_REACH * ease.at((t - 0.3) / 0.35)
    } else {
        LOOK_REACH - LOOK_REACH * ease.at((t - 0.65) / 0.35)
    };
    reach * face / FACE_VIEWBOX
}

pub fn wave_spread(label: &str) -> f32 {
    (label.encode_utf16().count() as u32
        * minicode_app_client::rules::held_ticker::WORK_WAVE_SPREAD) as f32
}

#[cfg(test)]
mod tests {
    use minicode_ui::motion::Still;

    use super::*;

    const MINI_EASE: [f32; 4] = [0.22, 1., 0.36, 1.];

    fn near(dot: DotPose, opacity: f32, rise: f32) -> bool {
        (dot.opacity - opacity).abs() < 1e-3 && (dot.rise - rise).abs() < 1e-3
    }

    #[test]
    fn a_dot_peaks_at_two_fifths_of_its_cycle_and_rests_low_past_four_fifths() {
        assert!(near(dot(Pose::Moving(0.), 0), 0.25, 0.));
        assert!(near(dot(Pose::Moving(0.4), 0), 1., 2.));
        assert!(near(dot(Pose::Moving(0.9), 0), 0.25, 0.));
    }

    #[test]
    fn each_later_dot_trails_by_its_css_delay() {
        let second_peak = 0.4 + 150. / 1200.;
        assert!(near(dot(Pose::Moving(second_peak), 1), 1., 2.));
        let trailing = dot(Pose::Moving(0.75), 0);
        assert!(near(
            dot(Pose::Moving(0.), 2),
            trailing.opacity,
            trailing.rise
        ));
    }

    #[test]
    fn still_dots_show_their_unanimated_style() {
        for still in [Still::Capture, Still::Reduced] {
            assert_eq!(dot(Pose::Still(still), 1), DOT_AT_REST);
        }
    }

    #[test]
    fn the_eyes_look_left_then_right_by_two_point_two_viewbox_units() {
        assert_eq!(look(Pose::Moving(0.), MINI_EASE, 26.), 0.);
        assert!((look(Pose::Moving(0.3), MINI_EASE, 100.) + 2.2).abs() < 1e-4);
        assert!((look(Pose::Moving(0.65), MINI_EASE, 100.) - 2.2).abs() < 1e-4);
        assert!((look(Pose::Moving(0.65), MINI_EASE, 26.) - 0.572).abs() < 1e-4);
        assert_eq!(look(Pose::Still(Still::Capture), MINI_EASE, 26.), 0.);
    }

    #[test]
    fn the_wave_spreads_two_points_per_utf16_unit_of_its_label() {
        assert_eq!(wave_spread("Working"), 14.);
        assert_eq!(wave_spread("漢字"), 4.);
        assert_eq!(wave_spread("🙂"), 4.);
    }
}
