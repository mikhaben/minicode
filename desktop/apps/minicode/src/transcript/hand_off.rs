use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, Point, Window, point, px,
};
use minicode_ui::motion::{self, CubicBezier, Rate};

pub const HAND_OFF: Duration = Duration::from_millis(340);
const HAND_OFF_EASE: CubicBezier = CubicBezier::new(0.2, 0.8, 0.2, 1.);
const STILL_ON_SCREEN: Duration = Duration::from_millis(500);
const SMALLEST_MOVE: f32 = 2.;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OrbPlace {
    Live,
    After,
    End,
    Footer,
    Sending,
}

type PlaceKey = (String, OrbPlace);

struct Shown {
    origin: Point<Pixels>,
    at: Instant,
}

struct Flight {
    to: PlaceKey,
    from: Point<Pixels>,
    start: Instant,
}

#[derive(Default)]
struct Flights {
    shown: HashMap<PlaceKey, Shown>,
    flight: Option<Flight>,
}

impl Flights {
    fn offset(
        &mut self,
        to: &PlaceKey,
        origin: Point<Pixels>,
        now: Instant,
    ) -> Option<Point<Pixels>> {
        self.shown
            .retain(|_, shown| now.duration_since(shown.at) <= STILL_ON_SCREEN);
        if !self.shown.contains_key(to)
            && let Some(from) = self.shown.values().max_by_key(|shown| shown.at)
        {
            let offset = from.origin - origin;
            if offset.x.abs().as_f32() + offset.y.abs().as_f32() > SMALLEST_MOVE {
                self.flight = Some(Flight {
                    to: to.clone(),
                    from: from.origin,
                    start: now,
                });
            }
        }
        let flight = self.flight.as_ref().filter(|flight| &flight.to == to)?;
        let progress = now.duration_since(flight.start).as_secs_f32() / HAND_OFF.as_secs_f32();
        if progress >= 1. {
            self.flight = None;
            return None;
        }
        let left = 1. - HAND_OFF_EASE.at(progress);
        let offset = flight.from - origin;
        Some(point(offset.x * left, offset.y * left))
    }
}

#[derive(Clone, Default)]
pub struct HeadFlight(Rc<RefCell<Flights>>);

impl HeadFlight {
    pub fn carry(&self, turn_id: &str, place: OrbPlace, orb: impl IntoElement) -> Flown {
        Flown {
            flights: self.clone(),
            place: (turn_id.to_owned(), place),
            child: orb.into_any_element(),
        }
    }
}

pub struct Flown {
    flights: HeadFlight,
    place: PlaceKey,
    child: AnyElement,
}

impl IntoElement for Flown {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for Flown {
    type RequestLayoutState = ();
    type PrepaintState = ();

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
    ) {
        let now = cx.background_executor().now();
        let mut flights = self.flights.0.borrow_mut();
        let flying = if motion::still(cx).is_some() {
            flights.flight = None;
            None
        } else {
            flights.offset(&self.place, bounds.origin, now)
        };
        let offset = match flying {
            Some(offset) => {
                let _frame = motion::request(Rate::Smooth, window, cx);
                offset
            }
            None => point(px(0.), px(0.)),
        };
        flights.shown.insert(
            self.place.clone(),
            Shown {
                origin: bounds.origin + offset,
                at: now,
            },
        );
        drop(flights);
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

    #[test]
    fn a_landing_place_that_settles_a_frame_late_does_not_throw_the_orb_off_its_source() {
        let start = Instant::now();
        let mut flights = Flights::default();
        let source = point(px(40.), px(100.));
        flights.shown.insert(
            ("sent".to_owned(), OrbPlace::Sending),
            Shown {
                origin: source,
                at: start,
            },
        );
        let live = ("reply".to_owned(), OrbPlace::Live);
        let frame = Duration::from_millis(16);
        let unsettled = point(px(40.), px(400.));
        let first = flights
            .offset(&live, unsettled, start + frame)
            .expect("the orb starts flying");
        assert_eq!(
            unsettled + first,
            source,
            "it leaves from where it was seen"
        );
        flights.shown.insert(
            live.clone(),
            Shown {
                origin: unsettled + first,
                at: start + frame,
            },
        );
        let settled = point(px(40.), px(104.));
        let drawn = settled
            + flights
                .offset(&live, settled, start + frame * 2)
                .unwrap_or_default();
        assert!(
            (drawn.y - source.y).abs() < px(SMALLEST_MOVE * 2.),
            "once the line settles beside the source the orb stays near {source:?}, drawn at {drawn:?}"
        );
    }
}
