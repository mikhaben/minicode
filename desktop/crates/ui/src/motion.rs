use std::collections::HashMap;
use std::time::Duration;

use gpui::{
    AnyElement, App, Element, ElementId, EntityId, Global, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, Window,
};

use crate::screenshot::capturing;

pub const TICK: Duration = Duration::from_millis(33);
pub const HIDDEN_TICK: Duration = Duration::from_millis(33 * 8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rate {
    Smooth,
    Half,
    Low,
}

impl Rate {
    fn stride(self) -> u64 {
        match self {
            Rate::Smooth => 1,
            Rate::Half => 2,
            Rate::Low => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Still {
    Capture,
    Reduced,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pose {
    Moving(f32),
    Still(Still),
}

struct Lease {
    rate: Rate,
    asked: Option<Rate>,
}

#[derive(Default)]
struct Clock {
    epoch: Option<std::time::Instant>,
    leases: HashMap<EntityId, Lease>,
    tick: u64,
    running: bool,
}

impl Global for Clock {}

pub fn still(cx: &App) -> Option<Still> {
    if capturing(cx) {
        Some(Still::Capture)
    } else if cx.reduce_motion() {
        Some(Still::Reduced)
    } else {
        None
    }
}

pub fn request(rate: Rate, window: &Window, cx: &mut App) -> Result<(), Still> {
    if let Some(still) = still(cx) {
        return Err(still);
    }
    lease(rate, window, cx);
    Ok(())
}

fn lease(rate: Rate, window: &Window, cx: &mut App) {
    lease_for(window.current_view(), rate, cx);
}

pub(crate) fn lease_for(view: EntityId, rate: Rate, cx: &mut App) {
    let clock = cx.default_global::<Clock>();
    clock
        .leases
        .entry(view)
        .and_modify(|lease| {
            if lease.rate.stride() > rate.stride() {
                lease.rate = rate;
            }
            lease.asked = Some(match lease.asked {
                Some(asked) if asked.stride() <= rate.stride() => asked,
                _ => rate,
            });
        })
        .or_insert(Lease {
            rate,
            asked: Some(rate),
        });
    if !clock.running {
        clock.running = true;
        cx.spawn(async move |cx| {
            let mut wait = TICK;
            loop {
                cx.background_executor().timer(wait).await;
                match cx.update(tick) {
                    Some(next) => wait = next,
                    None => break,
                }
            }
        })
        .detach();
    }
}

pub fn phase(period: Duration, cx: &mut App) -> f32 {
    if period.is_zero() {
        return 0.;
    }
    let now = cx.background_executor().now();
    let clock = cx.default_global::<Clock>();
    let into = (now - *clock.epoch.get_or_insert(now)).as_nanos() % period.as_nanos();
    into as f32 / period.as_nanos() as f32
}

pub fn pose(period: Duration, rate: Rate, window: &Window, cx: &mut App) -> Pose {
    match request(rate, window, cx) {
        Ok(()) => Pose::Moving(phase(period, cx)),
        Err(still) => Pose::Still(still),
    }
}

pub fn running(cx: &App) -> bool {
    cx.try_global::<Clock>().is_some_and(|clock| clock.running)
}

fn tick(cx: &mut App) -> Option<Duration> {
    if !any_window_visible(cx) {
        return Some(HIDDEN_TICK);
    }
    let clock = cx.global_mut::<Clock>();
    clock.tick = clock.tick.wrapping_add(1);
    let tick = clock.tick;
    let mut due = Vec::new();
    clock.leases.retain(|view, lease| {
        if !tick.is_multiple_of(lease.rate.stride()) {
            return true;
        }
        let Some(asked) = lease.asked.take() else {
            return false;
        };
        lease.rate = asked;
        due.push(*view);
        true
    });
    if clock.leases.is_empty() {
        clock.running = false;
        return None;
    }
    for view in due {
        cx.notify_paint(view);
    }
    Some(TICK)
}

fn any_window_visible(cx: &mut App) -> bool {
    cx.windows().into_iter().any(|window| {
        window
            .update(cx, |_, window, _| window.is_visible())
            .unwrap_or(false)
    })
}

type Build = Box<dyn FnOnce(Pose) -> AnyElement>;

pub fn looping<E: IntoElement>(
    id: impl Into<ElementId>,
    period: Duration,
    rate: Rate,
    build: impl FnOnce(Pose) -> E + 'static,
) -> Looping {
    Looping {
        id: id.into(),
        period,
        rate,
        busy: false,
        build: Some(Box::new(move |pose| build(pose).into_any_element())),
    }
}

pub struct Looping {
    id: ElementId,
    period: Duration,
    rate: Rate,
    busy: bool,
    build: Option<Build>,
}

impl Looping {
    pub fn busy(mut self) -> Self {
        self.busy = true;
        self
    }

    fn still(&self, cx: &App) -> Option<Still> {
        if self.busy {
            capturing(cx).then_some(Still::Capture)
        } else {
            still(cx)
        }
    }
}

impl IntoElement for Looping {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Looping {
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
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
    ) -> (LayoutId, AnyElement) {
        let pose = match self.still(cx) {
            Some(still) => Pose::Still(still),
            None => Pose::Moving(phase(self.period, cx)),
        };
        let build = self.build.take().expect("a loop lays out once per frame");
        let mut element = build(pose);
        (element.request_layout(window, cx), element)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: gpui::Bounds<Pixels>,
        element: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.still(cx).is_none() {
            lease(self.rate, window, cx);
        }
        element.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: gpui::Bounds<Pixels>,
        element: &mut AnyElement,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        element.paint(window, cx);
    }
}

const NEWTON_STEPS: usize = 8;
const BISECTION_STEPS: usize = 24;
const SOLVE_EPSILON: f32 = 1e-5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CubicBezier {
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
}

impl CubicBezier {
    pub const fn new(x1: f32, y1: f32, x2: f32, y2: f32) -> Self {
        Self { x1, y1, x2, y2 }
    }

    pub fn at(self, progress: f32) -> f32 {
        let x = progress.clamp(0., 1.);
        if x == 0. || x == 1. {
            return x;
        }
        let t = self.solve_t(x);
        curve(self.y1, self.y2, t)
    }

    fn solve_t(self, x: f32) -> f32 {
        let mut t = x;
        for _ in 0..NEWTON_STEPS {
            let error = curve(self.x1, self.x2, t) - x;
            if error.abs() < SOLVE_EPSILON {
                return t;
            }
            let slope = slope(self.x1, self.x2, t);
            if slope.abs() < SOLVE_EPSILON {
                break;
            }
            t -= error / slope;
        }
        let (mut low, mut high) = (0., 1.);
        t = x;
        for _ in 0..BISECTION_STEPS {
            let value = curve(self.x1, self.x2, t);
            if (value - x).abs() < SOLVE_EPSILON {
                break;
            }
            if value < x {
                low = t;
            } else {
                high = t;
            }
            t = (low + high) / 2.;
        }
        t
    }
}

fn curve(p1: f32, p2: f32, t: f32) -> f32 {
    let inverse = 1. - t;
    3. * inverse * inverse * t * p1 + 3. * inverse * t * t * p2 + t * t * t
}

fn slope(p1: f32, p2: f32, t: f32) -> f32 {
    let inverse = 1. - t;
    3. * inverse * inverse * p1 + 6. * inverse * t * (p2 - p1) + 3. * t * t * (1. - p2)
}

#[cfg(test)]
mod tests {
    use super::CubicBezier;

    #[test]
    fn the_linear_curve_returns_its_input() {
        let linear = CubicBezier::new(0., 0., 1., 1.);
        for step in 0..=10 {
            let x = step as f32 / 10.;
            assert!((linear.at(x) - x).abs() < 1e-4, "{x}");
        }
    }

    #[test]
    fn css_ease_matches_the_browser_at_its_midpoint() {
        let ease = CubicBezier::new(0.25, 0.1, 0.25, 1.);
        assert!((ease.at(0.5) - 0.8024).abs() < 1e-3, "{}", ease.at(0.5));
    }
}
