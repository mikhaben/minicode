use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, Window, point, px,
};
use minicode_theme::MOTION;

use crate::motion::{self, CubicBezier, Rate};

pub const APPEAR: Duration = MOTION.base;
pub const APPEAR_LIFT: Pixels = px(10.);
const FADE: CubicBezier = CubicBezier::new(0., 0., 0.58, 1.);
const RISE: CubicBezier = CubicBezier::new(
    MOTION.ease[0],
    MOTION.ease[1],
    MOTION.ease[2],
    MOTION.ease[3],
);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AppearFrame {
    pub opacity: f32,
    pub lift: Pixels,
}

pub fn appear_frame(elapsed: Duration) -> Option<AppearFrame> {
    if elapsed >= APPEAR {
        return None;
    }
    let progress = elapsed.as_secs_f32() / APPEAR.as_secs_f32();
    Some(AppearFrame {
        opacity: FADE.at(progress),
        lift: APPEAR_LIFT * (1. - RISE.at(progress)),
    })
}

pub fn appear(started: Instant, child: impl IntoElement) -> Appear {
    Appear {
        started,
        child: child.into_any_element(),
    }
}

pub struct Appear {
    started: Instant,
    child: AnyElement,
}

impl IntoElement for Appear {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Appear {
    type RequestLayoutState = ();
    type PrepaintState = Option<f32>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<f32> {
        let elapsed = cx
            .background_executor()
            .now()
            .saturating_duration_since(self.started);
        let frame = motion::still(cx)
            .is_none()
            .then(|| appear_frame(elapsed))
            .flatten();
        let Some(frame) = frame else {
            self.child.prepaint(window, cx);
            return None;
        };
        if bounds.intersects(&window.content_mask().bounds) {
            #[cfg(any(test, feature = "testing"))]
            {
                gpui::frame_stats::count("visible appear");
                gpui::frame_stats::add("visible appear opacity permille", {
                    (frame.opacity * 1000.).round() as u32
                });
            }
            let _ = motion::request(Rate::Smooth, window, cx);
        }
        let scale = window.scale_factor();
        let lift = (f32::from(frame.lift) * scale).round() / scale;
        window.with_element_offset(point(px(0.), px(lift)), |window| {
            self.child.prepaint(window, cx);
        });
        Some(frame.opacity)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        opacity: &mut Option<f32>,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_element_opacity(*opacity, |window| self.child.paint(window, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_appearance_fades_and_rises_with_visible_frames_between_its_ends() {
        let first = appear_frame(Duration::ZERO).expect("starting frame");
        assert_eq!(first.opacity, 0.);
        assert_eq!(first.lift, APPEAR_LIFT);
        let tick = appear_frame(motion::TICK).expect("one motion tick in");
        assert!(
            tick.opacity < 0.5,
            "the first tick still shows the fade, got {}",
            tick.opacity
        );
        let samples: Vec<_> = (0..)
            .map(|step| motion::TICK * step)
            .map_while(appear_frame)
            .collect();
        let between = samples
            .iter()
            .filter(|frame| frame.opacity > 0.05 && frame.opacity < 0.95)
            .count();
        assert!(
            between >= 4,
            "at the motion clock's rate {between} frames of {samples:?} are mid-fade"
        );
        assert!(
            samples
                .windows(2)
                .all(|pair| { pair[1].opacity >= pair[0].opacity && pair[1].lift <= pair[0].lift })
        );
        assert_eq!(appear_frame(APPEAR), None);
    }
}
