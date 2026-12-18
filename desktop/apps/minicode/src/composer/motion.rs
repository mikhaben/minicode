use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, Point, Window, point, px,
};
use minicode_ui::motion::{self, CubicBezier, Rate};

const DURATION: Duration = Duration::from_millis(480);
const LAUNCH_WINDOW: Duration = Duration::from_millis(1500);

struct Launch {
    from: Bounds<Pixels>,
    captured: Instant,
    animation: Option<(Instant, Point<Pixels>)>,
}

#[derive(Clone, Default)]
pub(crate) struct ComposerMotion(Rc<RefCell<Option<Launch>>>);

impl ComposerMotion {
    pub(crate) fn capture(&self, from: Option<Bounds<Pixels>>, now: Instant) {
        *self.0.borrow_mut() = from.map(|from| Launch {
            from,
            captured: now,
            animation: None,
        });
    }

    pub(crate) fn wrap(&self, child: impl IntoElement) -> impl IntoElement {
        Slide {
            motion: self.clone(),
            child: child.into_any_element(),
        }
    }

    fn offset(&self, to: Bounds<Pixels>, now: Instant, still: bool) -> (Point<Pixels>, bool) {
        let mut state = self.0.borrow_mut();
        let Some(launch) = state.as_mut() else {
            return (Point::default(), false);
        };
        if still
            || (launch.animation.is_none() && now.duration_since(launch.captured) > LAUNCH_WINDOW)
        {
            *state = None;
            return (Point::default(), false);
        }
        let (started, delta) = *launch.animation.get_or_insert_with(|| {
            (
                now,
                point(
                    launch.from.center().x - to.center().x,
                    launch.from.top() - to.top(),
                ),
            )
        });
        let elapsed = now.saturating_duration_since(started);
        if elapsed >= DURATION || (delta.x.abs() < px(1.) && delta.y.abs() < px(1.)) {
            *state = None;
            return (Point::default(), false);
        }
        let t = elapsed.as_secs_f32() / DURATION.as_secs_f32();
        let remaining = 1. - CubicBezier::new(0.22, 1., 0.36, 1.).at(t);
        (delta * remaining, true)
    }
}

struct Slide {
    motion: ComposerMotion,
    child: AnyElement,
}

impl IntoElement for Slide {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for Slide {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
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
    ) {
        let (offset, active) = self.motion.offset(
            bounds,
            cx.background_executor().now(),
            motion::still(cx).is_some(),
        );
        if active {
            let _ = motion::request(Rate::Smooth, window, cx);
        }
        window.with_element_offset(offset, |window| self.child.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Render, TestAppContext, div, prelude::*, size};

    struct Host {
        motion: ComposerMotion,
        clicked: usize,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().flex().items_end().justify_end().child(
                self.motion.wrap(
                    div()
                        .id("moving-composer")
                        .debug_selector(|| "moving-composer".to_owned())
                        .size(px(40.))
                        .on_click(cx.listener(|host, _, _, _| host.clicked += 1)),
                ),
            )
        }
    }

    #[gpui::test]
    fn docking_moves_the_real_hitbox_without_changing_its_settled_layout(cx: &mut TestAppContext) {
        let (host, cx) = cx.add_window_view(|_, _| Host {
            motion: ComposerMotion::default(),
            clicked: 0,
        });
        cx.run_until_parked();
        let docked = cx.debug_bounds("moving-composer").expect("docked composer");
        let from = Bounds::new(docked.origin + point(px(-30.), px(-100.)), docked.size);
        host.update(cx, |host, cx| {
            host.motion
                .capture(Some(from), cx.background_executor().now())
        });
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("moving-composer"), Some(from));
        cx.simulate_click(from.center(), gpui::Modifiers::none());
        assert_eq!(host.read_with(cx, |host, _| host.clicked), 1);
        cx.executor().advance_clock(DURATION);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("moving-composer"), Some(docked));
    }

    #[test]
    fn a_first_send_slides_from_its_centered_bounds_and_settles_after_reacts_duration() {
        let motion = ComposerMotion::default();
        let from = Bounds::new(point(px(100.), px(300.)), size(px(600.), px(150.)));
        let to = Bounds::new(point(px(50.), px(700.)), size(px(700.), px(100.)));
        let now = Instant::now();
        motion.capture(Some(from), now);
        assert_eq!(
            motion.offset(to, now, false),
            (point(px(0.), px(-400.)), true)
        );
        let (offset, active) = motion.offset(to, now + DURATION / 2, false);
        assert!(active && offset.y > px(-100.) && offset.y < px(0.));
        assert_eq!(
            motion.offset(to, now + DURATION, false),
            (Point::default(), false)
        );
    }

    #[test]
    fn history_stale_launches_reduced_motion_and_unchanged_bounds_do_not_slide() {
        let motion = ComposerMotion::default();
        let now = Instant::now();
        let from = Bounds::new(point(px(0.), px(300.)), size(px(600.), px(100.)));
        let to = Bounds::new(point(px(0.), px(700.)), from.size);
        assert!(!motion.offset(to, now, false).1);
        motion.capture(Some(from), now);
        assert!(!motion.offset(to, now, true).1);
        motion.capture(Some(from), now);
        assert!(
            !motion
                .offset(to, now + LAUNCH_WINDOW + Duration::from_millis(1), false)
                .1
        );
        motion.capture(Some(to), now);
        assert!(!motion.offset(to, now, false).1);
    }
}
