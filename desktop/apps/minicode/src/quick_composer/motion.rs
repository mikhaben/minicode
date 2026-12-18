use std::time::Instant;

use minicode_ui::motion::CubicBezier;

use super::Picker;

const RESIZE: f32 = 0.240;
const FADE: f32 = 0.180;
const FADE_DELAY: f32 = 0.040;

pub(super) struct Frame {
    pub height: f32,
    pub opacity: f32,
    pub active: bool,
}

#[derive(Default)]
pub(super) struct PickerMotion {
    picker: Option<Picker>,
    transition: Option<(Instant, f32)>,
    height: f32,
}

impl PickerMotion {
    pub fn sample(
        &mut self,
        picker: Option<Picker>,
        natural: Option<f32>,
        now: Instant,
        still: bool,
    ) -> Frame {
        if self.picker != picker {
            self.picker = picker;
            self.transition = (!still && self.height > 0.).then_some((now, self.height));
        }
        if still {
            self.transition = None;
        }
        let Some(((started, from), to)) = self.transition.zip(natural) else {
            self.transition = None;
            self.height = natural.unwrap_or(0.);
            return Frame {
                height: self.height,
                opacity: 1.,
                active: false,
            };
        };
        let elapsed = now.saturating_duration_since(started).as_secs_f32();
        if elapsed >= RESIZE {
            self.transition = None;
            self.height = to;
            return Frame {
                height: to,
                opacity: 1.,
                active: false,
            };
        }
        let grow = CubicBezier::new(0.22, 1., 0.36, 1.).at(elapsed / RESIZE);
        let opacity =
            CubicBezier::new(0., 0., 0.58, 1.).at(((elapsed - FADE_DELAY) / FADE).clamp(0., 1.));
        self.height = from + (to - from) * grow;
        Frame {
            height: self.height,
            opacity,
            active: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_picker_reveals_its_natural_layout_with_reacts_resize_and_delayed_fade() {
        let mut motion = PickerMotion::default();
        let now = Instant::now();
        let base = motion.sample(None, Some(150.), now, false);
        assert_eq!((base.height, base.opacity, base.active), (150., 1., false));
        let start = motion.sample(Some(Picker::Project), Some(400.), now, false);
        assert_eq!(
            (start.height, start.opacity, start.active),
            (150., 0., true)
        );
        let early = motion.sample(
            Some(Picker::Project),
            Some(400.),
            now + Duration::from_millis(40),
            false,
        );
        assert_eq!(early.opacity, 0.);
        assert!(early.height > 150. && early.height < 400.);
        let middle = motion.sample(
            Some(Picker::Project),
            Some(400.),
            now + Duration::from_millis(120),
            false,
        );
        assert!(middle.opacity > 0. && middle.opacity < 1.);
        assert!(middle.height > early.height && middle.height < 400.);
        let end = motion.sample(
            Some(Picker::Project),
            Some(400.),
            now + Duration::from_millis(240),
            false,
        );
        assert_eq!((end.height, end.opacity, end.active), (400., 1., false));
    }

    #[test]
    fn closing_a_picker_reverses_from_its_current_height_and_still_motion_settles_immediately() {
        let mut motion = PickerMotion::default();
        let now = Instant::now();
        motion.sample(None, Some(150.), now, false);
        motion.sample(Some(Picker::Model), Some(500.), now, false);
        let opening = motion.sample(
            Some(Picker::Model),
            Some(500.),
            now + Duration::from_millis(100),
            false,
        );
        let closing = motion.sample(None, Some(150.), now + Duration::from_millis(100), false);
        assert_eq!(closing.height, opening.height);
        let settled = motion.sample(None, Some(150.), now + Duration::from_millis(100), true);
        assert_eq!(
            (settled.height, settled.opacity, settled.active),
            (150., 1., false)
        );
        let reduced = motion.sample(Some(Picker::Permissions), Some(350.), now, true);
        assert_eq!(
            (reduced.height, reduced.opacity, reduced.active),
            (350., 1., false)
        );
    }
}
